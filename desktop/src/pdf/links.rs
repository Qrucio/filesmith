//! Read only local page destinations and explicitly supported URI actions.
use super::*;
use crate::pdf_annot::pdf_io::page_box;
use crate::pdf_text::PdfRect;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Page(u32),
    Url(String),
}

#[derive(Clone, Debug)]
pub struct Link {
    pub rect: PdfRect,
    pub target: Target,
}

fn uri(raw: String) -> Option<Target> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let parsed = url::Url::parse(&raw).ok()?;
    let (_, rest) = raw.split_once(':')?;
    match parsed.scheme() {
        "http" | "https" if rest.starts_with("//") && parsed.has_host() => {}
        "mailto" if !rest.is_empty() => {}
        _ => return None,
    }
    Some(Target::Url(parsed.into()))
}

fn read_link(
    doc: &Document,
    obj: &Object,
    page_map: &BTreeMap<ObjectId, u32>,
    bounds: crate::pdf_annot::PageBox,
) -> Option<Link> {
    let dict = deref_obj(doc, obj)?.as_dict().ok()?;
    if dict.get(b"Subtype").ok()?.as_name().ok()? != b"Link"
        || dict.get(b"F").and_then(Object::as_i64).unwrap_or(0) & (1 | 2 | 32) != 0
    {
        return None;
    }
    let raw = deref_obj(doc, dict.get(b"Rect").ok()?)?.as_array().ok()?;
    let [x0, y0, x1, y1] = raw.as_slice() else {
        return None;
    };
    let n = |o| deref_obj(doc, o)?.as_float().ok().map(f64::from);
    let a = bounds.pdf_to_norm(n(x0)?, n(y0)?);
    let b = bounds.pdf_to_norm(n(x1)?, n(y1)?);
    let rect = PdfRect::clamped(a.x, a.y, b.x, b.y);
    if !(rect.w > 0. && rect.h > 0.) {
        return None;
    }
    let page = |dest| {
        resolve_dest_page(doc, dest, page_map)
            .filter(|&p| (1..=page_map.len() as u32).contains(&p))
            .map(Target::Page)
    };
    let target = if let Ok(dest) = dict.get(b"Dest") {
        page(dest)?
    } else {
        let action = deref_obj(doc, dict.get(b"A").ok()?)?.as_dict().ok()?;
        match action.get(b"S").ok()?.as_name().ok()? {
            b"URI" => uri(decode_pdf_string(deref_obj(doc, action.get(b"URI").ok()?)?))?,
            b"GoTo" => page(action.get(b"D").ok()?)?,
            _ => return None,
        }
    };
    Some(Link { rect, target })
}

pub fn read(doc: &Document, pages: &BTreeMap<u32, ObjectId>) -> BTreeMap<u32, Vec<Link>> {
    let mut links = BTreeMap::new();
    let page_map = std::cell::OnceCell::new();
    for (&num, &id) in pages {
        let Some(items) = doc
            .get_dictionary(id)
            .and_then(|p| p.get(b"Annots"))
            .ok()
            .and_then(|o| deref_obj(doc, o))
            .and_then(|o| o.as_array().ok())
        else {
            continue;
        };
        let bounds = page_box(doc, id);
        let map = page_map.get_or_init(|| pages.iter().map(|(&n, &id)| (id, n)).collect());
        let found: Vec<_> = items
            .iter()
            .filter_map(|o| read_link(doc, o, map, bounds))
            .collect();
        if !found.is_empty() {
            links.insert(num, found);
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn link_targets_obey_crop_rotation_and_allowlist() {
        let mut doc = Document::new();
        let dest = doc.add_object(dictionary! {"Type"=>"Page"});
        let catalog = doc.add_object(dictionary! {"Dests"=> dictionary! {"chapter"=>vec![dest.into(),Object::Name(b"Fit".to_vec())]}});
        doc.trailer.set("Root", catalog);
        let map = BTreeMap::from([(dest, 1)]);
        let bounds = crate::pdf_annot::PageBox::new(10., 20., 110., 220., 90);
        let parse = |action: Object| {
            let mut d = dictionary! {"Subtype"=>"Link","Rect"=>vec![10.into(),20.into(),60.into(),70.into()]};
            if action.as_dict().is_ok() {
                d.set("A", action);
            } else {
                d.set("Dest", action);
            }
            read_link(&doc, &d.into(), &map, bounds)
        };
        let direct = parse(Object::Name(b"chapter".to_vec())).unwrap();
        assert_eq!(direct.rect, PdfRect::clamped(0., 0., 0.25, 0.5));
        assert_eq!(direct.target, Target::Page(1));
        assert_eq!(
            parse(dictionary! {"S"=>"GoTo","D"=>Object::string_literal("chapter")}.into())
                .unwrap()
                .target,
            Target::Page(1)
        );
        assert!(
            parse(dictionary! {"S"=>"Launch","F"=>Object::string_literal("bad")}.into()).is_none()
        );
        for (raw, allowed) in [
            ("https://example.org/", true),
            ("http://example.org/", true),
            ("mailto:a@example.org", true),
            ("javascript:alert(1)", false),
            ("file:///etc", false),
            ("https:bad", false),
        ] {
            assert_eq!(
                parse(dictionary! {"S"=>"URI","URI"=>Object::string_literal(raw)}.into()).is_some(),
                allowed
            );
        }
    }
}

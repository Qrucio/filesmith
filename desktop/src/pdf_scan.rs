//! A PDF consisting of one opaque full-page JPEG can use one texture at every
//! zoom level. Any ambiguity about what the PDF draws goes back to Poppler.
use crate::pdf;
use flate2::read::ZlibDecoder;
use lopdf::{Document, Object, Stream};
use std::{borrow::Cow, io::Read, path::Path};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

const FILE_LIMIT: u64 = 12 * 1024 * 1024;
const MAX_PIXELS: usize = 12_000_000;

fn bytes(stream: &Stream, jpeg: bool, limit: u64) -> Option<Cow<'_, [u8]>> {
    let mut filters = if stream.dict.has(b"Filter") {
        stream.filters().ok()?
    } else {
        vec![]
    };
    if jpeg && filters.pop()? != b"DCTDecode" {
        return None;
    }
    if let Ok(params) = stream.dict.get(b"DecodeParms") {
        let params = params
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(params));
        for param in params {
            if !matches!(param, Object::Null)
                && param.as_dict().ok()?.iter().any(|(k, _)| k != b"Quality")
            {
                return None;
            }
        }
    }
    if filters.is_empty() {
        return (stream.content.len() as u64 <= limit).then_some(Cow::Borrowed(&stream.content));
    }
    if filters != [b"FlateDecode".as_slice()] {
        return None;
    }
    let mut out = Vec::new();
    ZlibDecoder::new(stream.content.as_slice())
        .take(limit + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() as u64 <= limit).then_some(Cow::Owned(out))
}

fn srgb(doc: &Document, space: &Object) -> Option<()> {
    if matches!(space, Object::Name(n) if n == b"DeviceRGB") {
        return Some(());
    }
    let [kind, profile] = space.as_array().ok()?.as_slice() else {
        return None;
    };
    if kind.as_name().ok()? != b"ICCBased" {
        return None;
    }
    let icc = doc.dereference(profile).ok()?.1.as_stream().ok()?;
    let data = bytes(icc, false, 65536)?;
    let desc = b"sRGB IEC61966-2.1";
    (data.get(16..20)? == b"RGB " && data.windows(desc.len()).any(|v| v == desc)).then_some(())
}

// Match the complete program. Never bypass annotations, overlays, clipping
// to a subregion, or text (including invisible OCR layers).
fn image_name(program: &[u8], w: f32, h: f32) -> Option<&[u8]> {
    let tokens: Vec<_> = std::str::from_utf8(program)
        .ok()?
        .split_ascii_whitespace()
        .collect();
    let mut content = tokens.as_slice();
    while let ["q", "Q", rest @ ..] = content {
        content = rest;
    }
    let mut depth = 0;
    while let ["q", rest @ ..] = content {
        content = rest;
        depth += 1;
    }
    if let ["0", "0", cw, ch, "re", "W", "n", rest @ ..] = content {
        if cw.parse::<f32>().ok()? != w || ch.parse::<f32>().ok()? != h {
            return None;
        }
        content = rest;
    }
    if let ["/Perceptual", "ri", rest @ ..] = content {
        content = rest;
    }
    while let ["q", rest @ ..] = content {
        content = rest;
        depth += 1;
    }
    let [sx, "0", "0", sy, "0", "0", "cm", name, "Do", tail @ ..] = content else {
        return None;
    };
    if tail.len() != depth
        || tail.iter().any(|x| *x != "Q")
        || sx.parse::<f32>().ok()? != w
        || sy.parse::<f32>().ok()? != h
    {
        return None;
    }
    Some(name.strip_prefix('/')?.as_bytes())
}

fn decode(doc: &Document, page_size: (f32, f32)) -> Option<image::RgbaImage> {
    let mut pages = doc.page_iter();
    let id = pages.next()?;
    if pages.next().is_some() {
        return None;
    }
    let page = doc.get_dictionary(id).ok()?;
    let (w, h) = page_size;
    if page.has(b"Annots")
        || page.has(b"Group")
        || page.has(b"UserUnit")
        || pdf::inherited(doc, id, b"CropBox").is_some()
        || pdf::inherited(doc, id, b"Rotate").is_some_and(|r| r.as_i64().ok() != Some(0))
    {
        return None;
    }
    let media = pdf::inherited(doc, id, b"MediaBox")?;
    let [x, y, mw, mh] = media.as_array().ok()?.as_slice() else {
        return None;
    };
    if [x, y, mw, mh].map(|v| v.as_float().ok()) != [Some(0.), Some(0.), Some(w), Some(h)] {
        return None;
    }
    let contents = page.get_deref(b"Contents", doc).ok()?.as_stream().ok()?;
    let program = bytes(contents, false, 4096)?;
    let name = image_name(&program, w, h)?;
    let resources = page.get_deref(b"Resources", doc).ok()?.as_dict().ok()?;
    if resources.has(b"ColorSpace") {
        return None;
    }
    let images = resources.get_deref(b"XObject", doc).ok()?.as_dict().ok()?;
    let scan = images.get_deref(name, doc).ok()?.as_stream().ok()?;
    let d = &scan.dict;
    if d.get(b"Subtype").ok()?.as_name().ok()? != b"Image"
        || d.get(b"BitsPerComponent").ok()?.as_i64().ok()? != 8
        || [
            "Mask",
            "SMask",
            "ImageMask",
            "Decode",
            "OC",
            "Alternates",
            "F",
        ]
        .iter()
        .any(|k| d.has(k.as_bytes()))
    {
        return None;
    }
    srgb(doc, d.get_deref(b"ColorSpace", doc).ok()?)?;
    let width = usize::try_from(d.get(b"Width").ok()?.as_i64().ok()?).ok()?;
    let height = usize::try_from(d.get(b"Height").ok()?.as_i64().ok()?).ok()?;
    if width == 0
        || height == 0
        || width.checked_mul(height)? > MAX_PIXELS
        || width.max(height) > 4096
        || (width as f32 / height as f32 - w / h).abs() > 0.001
    {
        return None;
    }
    let jpeg = bytes(scan, true, FILE_LIMIT)?;
    let opts = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(4096)
        .set_max_height(4096);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg.as_ref()), opts);
    decoder.decode_headers().ok()?;
    if decoder.output_dimensions()? != (width, height)
        || !matches!(
            decoder.input_colorspace()?,
            ColorSpace::RGB | ColorSpace::YCbCr
        )
    {
        return None;
    }
    image::RgbaImage::from_raw(width as u32, height as u32, decoder.decode().ok()?)
}

pub fn load(path: &Path, sizes: &[(f32, f32)]) -> Option<image::RgbaImage> {
    let &[size] = sizes else { return None };
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > FILE_LIMIT {
        return None;
    }
    let mut data = Vec::new();
    file.take(FILE_LIMIT + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > FILE_LIMIT || !data.windows(10).any(|v| v == b"/DCTDecode") {
        return None;
    }
    let doc = Document::load_mem(&data).ok()?;
    if doc.is_encrypted() {
        return None;
    }
    decode(&doc, size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;
    use std::io::Write;

    #[test]
    fn rejects_overlays_and_crops() {
        for program in [
            "q 8 0 0 4 0 0 cm /Im Do Q 0 0 2 2 re f",
            "q 0 0 1 1 re W n 8 0 0 4 0 0 cm /Im Do Q",
            "q 8 0 0 4 0 0 cm /Im Do Q BT (OCR) Tj ET",
            "q 8 0 0 -4 0 4 cm /Im Do Q",
        ] {
            assert_eq!(image_name(program.as_bytes(), 8., 4.), None);
        }
    }

    #[test]
    fn compressed_full_page_scan_and_fallbacks() {
        let mut jpg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpg)
            .encode(&[100; 96], 8, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut deflate = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        deflate.write_all(&jpg).unwrap();
        let mut doc = Document::with_version("1.3");
        let root = doc.new_object_id();
        let im=doc.add_object(Stream::new(dictionary!{
            "Type"=>"XObject","Subtype"=>"Image","Width"=>8,"Height"=>4,"BitsPerComponent"=>8,
            "ColorSpace"=>"DeviceRGB","Filter"=>vec![Object::from("FlateDecode"),Object::from("DCTDecode")],
            "DecodeParms"=>vec![Object::Null,Object::Dictionary(dictionary!{"Quality"=>60})]
        },deflate.finish().unwrap()));
        let contents = doc.add_object(Stream::new(
            dictionary! {},
            b"q Q q 0 0 8 4 re W n /Perceptual ri q 8 0 0 4 0 0 cm /X0 Do Q Q".to_vec(),
        ));
        let page = doc.add_object(dictionary! {
            "Type"=>"Page","Parent"=>root,"Contents"=>contents,
            "Resources"=>dictionary!{"XObject"=>dictionary!{"X0"=>im}},
            "MediaBox"=>vec![0.into(),0.into(),8.into(),4.into()]
        });
        doc.objects.insert(
            root,
            dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}.into(),
        );
        let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>root});
        doc.trailer.set("Root", catalog);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scan.pdf");
        doc.save(&path).unwrap();
        let img = load(&path, &[(8., 4.)]).unwrap();
        assert_eq!(img.dimensions(), (8, 4));
        assert_eq!(img.get_pixel(0, 0)[3], 255);
        assert!(load(&path, &[(8., 4.); 2]).is_none());
        for key in ["Annots", "CropBox", "Rotate"] {
            doc.get_dictionary_mut(page).unwrap().set(key, 90);
            assert!(decode(&doc, (8., 4.)).is_none());
            doc.get_dictionary_mut(page).unwrap().remove(key.as_bytes());
        }
        doc.get_object_mut(im)
            .unwrap()
            .as_stream_mut()
            .unwrap()
            .dict
            .set("Mask", im);
        assert!(decode(&doc, (8., 4.)).is_none());
    }
}

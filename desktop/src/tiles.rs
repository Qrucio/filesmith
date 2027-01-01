//! At high zoom a whole page exceeds the raster budget. Keep its smaller
//! preview underneath and refine only the viewport at the display's scale.
use super::*;
const EDGE: u32 = 768;
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tile {
    pub page: u32,
    pub width: u32,
    pub height: u32,
    x: u32,
    y: u32,
}
impl Tile {
    pub fn bounds(self) -> [u32; 4] {
        [
            self.x,
            self.y,
            EDGE.min(self.width - self.x),
            EDGE.min(self.height - self.y),
        ]
    }
}
#[derive(Default)]
pub struct Cache {
    wanted: Vec<Tile>,
    active: HashSet<Tile>,
    ready: HashMap<Tile, Pixels>,
    disabled: bool,
}
impl Cache {
    /// Drop cached/queued tiles only for the given 1-based page numbers, leaving
    /// unchanged pages resident at full crispness.
    pub fn invalidate_pages(&mut self, pages: &HashSet<u32>) {
        if pages.is_empty() {
            return;
        }
        self.ready.retain(|k, _| !pages.contains(&k.page));
        self.wanted.retain(|k| !pages.contains(&k.page));
        self.active.retain(|k| !pages.contains(&k.page));
    }

    pub fn draw(&self, mut sheet: El, page: u32, w: f32, h: f32, scale: f32) -> El {
        let scale = scale.clamp(1., 2.);
        for (key, px) in &self.ready {
            if key.page != page
                || key.width != (w * scale).round() as u32
                || key.height != (h * scale).round() as u32
            {
                continue;
            }
            let [x, y, tw, th] = key.bounds();
            sheet = sheet.child(
                el().size(tw as f32 / scale, th as f32 / scale)
                    .pixels(px)
                    .absolute(x as f32 / scale, y as f32 / scale),
            );
        }
        sheet
    }
}
pub fn request(s: &mut State) {
    let Some(d) = s.doc_mut() else { return };
    if d.pdf_scan.is_some()
        || d.tiles.disabled
        || d.data.pages.is_empty()
        || d.pdf_mode != PdfViewMode::Read
    {
        return;
    }
    let (vw, vh) = (d.pdf_last_stage_w, d.pdf_height);
    if pdf_view::grid_columns(d) >= 2 {
        d.tiles.wanted.clear();
        d.tiles.ready.clear();
        return;
    }
    let offsets = pdf_view::page_top_offsets(d, vw, vh);
    let [sx, sy] = d.pdf_scroll;
    let first = offsets.partition_point(|&(top, h)| top + h < sy);
    let scale = d.pdf_scale.clamp(1., 2.);
    let mut wanted = Vec::new();
    for (idx, &(top, h)) in offsets.iter().enumerate().skip(first) {
        if top > sy + vh {
            break;
        }
        let (page, r) = d.data.pages[idx];
        if r != 0 {
            continue;
        }
        let w = pdf_view::page_dimensions(d, page, r, vw, vh).0;
        let width = (w * scale).round() as u32;
        let height = (h * scale).round() as u32;
        if width <= pdf::target_render_width(w / h, w, scale) + 32 {
            continue;
        }
        let left = (pdf_view::stack_width(d) - w) * 0.5;
        let axis = |start: f32, span: f32, total: u32| {
            let from = (((start - 128.) * scale) as u32 / EDGE) * EDGE;
            let to = total.min(((start + span + 128.) * scale).ceil() as u32);
            (from..to).step_by(EDGE as usize)
        };
        for y in axis(sy - top, vh, height) {
            for x in axis(sx - left, vw, width) {
                wanted.push(Tile {
                    page,
                    width,
                    height,
                    x,
                    y,
                });
            }
        }
    }
    if wanted == d.tiles.wanted {
        return;
    }
    d.tiles.ready.retain(|k, _| wanted.contains(k));
    d.tiles.wanted = wanted;
    dispatch(s);
}
fn dispatch(s: &mut State) {
    let Some(handle) = s.handle.clone() else {
        return;
    };
    let Some(d) = s.doc_mut() else { return };
    while d.tiles.active.len() < 2 && !d.tiles.disabled {
        let Some(&tile) = d
            .tiles
            .wanted
            .iter()
            .find(|k| !d.tiles.active.contains(k) && !d.tiles.ready.contains_key(k))
        else {
            break;
        };
        let renderers = d.pdf_renderers.clone();
        let Some(path) = pdf_annot::ui::render_path(d) else { return };
        let id = d.id;
        let render_gen = d.pdf_render_gen;
        let handle = handle.clone();
        if rune::task::spawn("PDF detail", move || {
            let result = renderers.tile(&path, tile).map(px_from_rgba);
            handle.update(move |s: &mut State, tx: &mut Tx| {
                let Some(d) = s.doc_mut().filter(|d| d.id == id) else {
                    tx.live_only();
                    return;
                };
                d.tiles.active.remove(&tile);
                if d.pdf_render_gen != render_gen {
                    tx.live_only();
                    dispatch(s);
                    return;
                }
                if let Some((px, ..)) = result {
                    if d.tiles.wanted.contains(&tile) {
                        d.tiles.ready.insert(tile, px);
                    } else {
                        tx.live_only();
                    }
                } else {
                    d.tiles.disabled = true;
                }
                dispatch(s);
            });
        })
        .is_err()
        {
            break;
        }
        d.tiles.active.insert(tile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tile_origin_and_clipped_edges_match_page_render() {
        let path = engine::resolve_sample("scan-pack.pdf").unwrap();
        let renderer = pdf_raster::Renderers::default();
        let Some(layout) = renderer.layout(&path, None) else {
            return;
        };
        assert_eq!(layout.len(), 9);
        let page = renderer
            .render(&path, (1, 0), 1224, false, 8.5 / 11.)
            .unwrap();
        let tile = Tile {
            page: 1,
            width: 1224,
            height: 1584,
            x: 768,
            y: 768,
        };
        let detail = renderer.tile(&path, tile).unwrap();
        assert_eq!(detail.dimensions(), (456, 768));
        let expected = image::imageops::crop_imm(&page, 768, 768, 456, 768);
        let difference = expected
            .to_image()
            .as_raw()
            .iter()
            .zip(detail.as_raw())
            .filter(|(a, b)| a.abs_diff(**b) > 4)
            .count();
        assert!(difference < 1000, "{difference} channels differ");
    }
}

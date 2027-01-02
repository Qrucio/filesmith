//! Shared native SVG rasterizer, dimension parser, and pan/zoom preview state built on Rune's SVG engine.
use crate::ui::{Theme, color};
use rune::{
    Color, Cursor, El, ImageFilter, Pixels, PixelsWrap, SurfaceFit, SvgRasterOptions, el, row,
    svg_rgba_with_options,
};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

pub const MAX_SVG_BYTES: u64 = 4 * 1024 * 1024;
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 16.0;
const BASE_RASTER_SIDE: u32 = 1024;
const HIGH_RASTER_SIDE: u32 = 1600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SvgBackdrop {
    #[default]
    Checker,
    Dark,
    Light,
}

impl SvgBackdrop {
    pub fn next(self) -> Self {
        match self {
            Self::Checker => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::Checker,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Checker => "Grid",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub fn bg(self) -> Color {
        match self {
            Self::Checker => Color::TRANSPARENT,
            Self::Dark => color("#0d0f16"),
            Self::Light => color("#ffffff"),
        }
    }
}

/// Geometry helper for anchored zoom and clamped panning, mirroring FileSmith's image viewer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvgViewport {
    pub w: f32,
    pub h: f32,
    pub rw: u32,
    pub rh: u32,
    pub pad: f32,
}

impl SvgViewport {
    pub fn base_size(self) -> [f32; 2] {
        let max_w = (self.w - self.pad * 2.).max(40.);
        let max_h = (self.h - self.pad * 2.).max(40.);
        let aspect = if self.rh > 0 {
            self.rw as f32 / self.rh as f32
        } else {
            1.
        };
        if max_w / max_h > aspect {
            [max_h * aspect, max_h]
        } else {
            [max_w, max_w / aspect]
        }
    }

    pub fn drawn_size(self, zoom: f32) -> [f32; 2] {
        let [bw, bh] = self.base_size();
        [bw * zoom, bh * zoom]
    }

    pub fn clamp_pan(self, pan: [f32; 2], zoom: f32) -> [f32; 2] {
        let [dw, dh] = self.drawn_size(zoom);
        let mx = ((dw - self.w) * 0.5).max(0.);
        let my = ((dh - self.h) * 0.5).max(0.);
        [pan[0].clamp(-mx, mx), pan[1].clamp(-my, my)]
    }

    pub fn zoom_at(self, zoom: &mut f32, pan: &mut [f32; 2], target_zoom: f32, x: f32, y: f32) {
        let old = *zoom;
        let next = target_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if (next - old).abs() < 1e-4 {
            return;
        }
        let [ow, oh] = self.drawn_size(old);
        let [nw, nh] = self.drawn_size(next);
        let [px, py] = self.clamp_pan(*pan, old);
        let anchor = |point: f32, offset: f32, span: f32, from: f32, to: f32| {
            if (point - span * 0.5).abs() < 0.5 && offset == 0. {
                return 0.;
            }
            let origin = (span - from) * 0.5 + offset;
            point - (point - origin) / from * to - (span - to) * 0.5
        };
        let next_pan = [
            anchor(x, px, self.w, ow, nw),
            anchor(y, py, self.h, oh, nh),
        ];
        *zoom = next;
        *pan = self.clamp_pan(next_pan, next);
    }

    pub fn pan_by(self, zoom: f32, pan: &mut [f32; 2], dx: f32, dy: f32) {
        let [px, py] = self.clamp_pan(*pan, zoom);
        *pan = self.clamp_pan([px + dx, py + dy], zoom);
    }

    pub fn inspect_at(self, zoom: &mut f32, pan: &mut [f32; 2], x: f32, y: f32) {
        if (*zoom - 1.0).abs() < 0.05 && pan[0].abs() < 0.5 && pan[1].abs() < 0.5 {
            self.zoom_at(zoom, pan, 2.0, x, y);
        } else {
            *zoom = 1.0;
            *pan = [0., 0.];
        }
    }

    pub fn can_pan(self, zoom: f32) -> bool {
        let [dw, dh] = self.drawn_size(zoom);
        dw > self.w + 0.5 || dh > self.h + 0.5
    }
}

/// Rasterize raw SVG bytes to RGBA using Rune's native vector renderer.
pub fn rasterize_rgba(bytes: &[u8], max_side: u32) -> Result<(image::RgbaImage, u32, u32), String> {
    if bytes.is_empty() {
        return Err("Empty SVG file".into());
    }
    if bytes.len() as u64 > MAX_SVG_BYTES {
        return Err("SVG exceeds 4 MB preview limit".into());
    }
    let side = max_side.clamp(64, HIGH_RASTER_SIDE);
    let opts = SvgRasterOptions::new(side);
    let (w, h, rgba) = svg_rgba_with_options(bytes, &opts).map_err(|e| format!("{e}"))?;
    let im = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "Invalid raster dimensions".to_owned())?;
    Ok((im, w, h))
}

/// Rasterize directly into Rune `Pixels`.
pub fn rasterize_pixels(bytes: &[u8], max_side: u32) -> Result<(Pixels, u32, u32), String> {
    let (im, w, h) = rasterize_rgba(bytes, max_side)?;
    let px = Pixels::new();
    px.set(w, h, im.into_raw());
    Ok((px, w, h))
}

/// Extract a clean human-readable dimension label from `<svg width=... height=...>` or `viewBox=...`.
pub fn parse_svg_dims(xml: &str) -> Option<String> {
    let open_start = xml.find("<svg")?;
    let tag_end = xml[open_start..].find('>')?;
    let tag = &xml[open_start..open_start + tag_end];

    let attr = |name: &str| -> Option<String> {
        let needle_eq = format!("{name}=");
        let mut search = tag;
        while let Some(pos) = search.find(&needle_eq) {
            let valid_boundary = pos == 0 || search.as_bytes()[pos - 1].is_ascii_whitespace();
            let rest = &search[pos + needle_eq.len()..];
            if valid_boundary {
                let rest = rest.trim_start();
                let quote = rest.chars().next()?;
                if quote == '"' || quote == '\'' {
                    let inner = &rest[1..];
                    let end = inner.find(quote)?;
                    return Some(inner[..end].trim().to_owned());
                }
            }
            search = rest;
        }
        None
    };

    let clean_num = |s: &str| -> Option<String> {
        let trimmed = s.trim().strip_suffix("px").unwrap_or(s.trim()).trim();
        let val: f32 = trimmed.parse().ok()?;
        if !val.is_finite() || val <= 0. {
            return None;
        }
        if (val.round() - val).abs() < 0.05 {
            Some(format!("{}", val.round() as i64))
        } else {
            Some(format!("{val:.1}"))
        }
    };

    if let (Some(w), Some(h)) = (attr("width"), attr("height"))
        && let (Some(wn), Some(hn)) = (clean_num(&w), clean_num(&h))
    {
        return Some(format!("{wn} × {hn}"));
    }

    if let Some(vb) = attr("viewBox") {
        let parts: Vec<&str> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() == 4
            && let (Some(wn), Some(hn)) = (clean_num(parts[2]), clean_num(parts[3]))
        {
            return Some(format!("{wn} × {hn}"));
        }
    }
    None
}

fn text_hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Tiny 2×2 repeating checkerboard tile matching FileSmith's light/dark palette.
fn checker_tile(light: bool) -> Pixels {
    fn tile(a: [u8; 4], b: [u8; 4]) -> Pixels {
        let px = Pixels::new();
        px.set(2, 2, [a, b, b, a].concat());
        px
    }
    thread_local! {
        static DARK: Pixels = tile([24, 27, 36, 255], [18, 20, 28, 255]);
        static LIGHT: Pixels = tile([245, 246, 248, 255], [231, 233, 238, 255]);
    }
    if light {
        LIGHT.with(Clone::clone)
    } else {
        DARK.with(Clone::clone)
    }
}

fn desired_side(zoom: f32) -> u32 {
    if zoom > 1.25 {
        HIGH_RASTER_SIDE
    } else {
        BASE_RASTER_SIDE
    }
}

#[derive(Clone, Debug)]
pub struct SvgState {
    pub backdrop: SvgBackdrop,
    pub zoom: f32,
    pub pan: [f32; 2],
    pub px: Option<(Pixels, u32, u32)>,
    pub dims: Option<String>,
    pub error: Option<String>,
    last_hash: u64,
    last_max_side: u32,
}

impl SvgState {
    pub fn new(source: &str) -> Self {
        let mut st = Self {
            backdrop: SvgBackdrop::Checker,
            zoom: 1.0,
            pan: [0., 0.],
            px: None,
            dims: None,
            error: None,
            last_hash: 0,
            last_max_side: BASE_RASTER_SIDE,
        };
        st.refresh(source);
        st
    }

    pub fn refresh(&mut self, source: &str) {
        let h = text_hash(source);
        let side = desired_side(self.zoom).max(if self.last_hash == h {
            self.last_max_side
        } else {
            BASE_RASTER_SIDE
        });
        if self.px.is_some() && self.last_hash == h && self.last_max_side >= side {
            return;
        }
        self.last_hash = h;
        self.last_max_side = side;
        self.dims = parse_svg_dims(source);
        match rasterize_pixels(source.as_bytes(), side) {
            Ok((px, w, h)) => {
                self.px = Some((px, w, h));
                self.error = None;
            }
            Err(e) => {
                // Keep the previous valid preview visible while editing invalid markup.
                self.error = Some(e);
            }
        }
    }

    /// Upgrade the cached raster once when zooming in past base resolution; never downgrades.
    pub fn ensure_resolution(&mut self, source: &str) {
        let target = desired_side(self.zoom);
        if target > self.last_max_side {
            self.last_max_side = target;
            if let Ok((px, w, h)) = rasterize_pixels(source.as_bytes(), target) {
                self.px = Some((px, w, h));
                self.error = None;
            }
        }
    }

    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan = [0., 0.];
    }
}

/// Renders an SVG preview canvas with backdrop (checker/dark/light), pan offset, and crisp zoom.
pub fn preview_surface(
    key: impl Into<String>,
    px: Option<&(Pixels, u32, u32)>,
    backdrop: SvgBackdrop,
    t: &Theme,
    width: f32,
    height: f32,
    zoom: f32,
    pan: [f32; 2],
    pad: f32,
) -> El {
    let mut canvas = el()
        .key(key.into())
        .size(width, height)
        .clip_rounded(0.);
    if backdrop == SvgBackdrop::Checker {
        let tile = checker_tile(t.light);
        canvas = canvas.child(
            el().absolute(0., 0.)
                .size(width, height)
                .pixels_wrap(&tile, [0., 0., 16., 16.], PixelsWrap::Repeat)
                .image_filter(ImageFilter::Nearest),
        );
    } else {
        canvas = canvas.fill(backdrop.bg());
    }

    if let Some((pixels, rw, rh)) = px {
        let vp = SvgViewport {
            w: width,
            h: height,
            rw: *rw,
            rh: *rh,
            pad,
        };
        let [dw, dh] = vp.drawn_size(zoom);
        let [ox, oy] = vp.clamp_pan(pan, zoom);
        canvas = canvas
            .cursor(if vp.can_pan(zoom) {
                Cursor::Grab
            } else {
                Cursor::ZoomIn
            })
            .child(
                el().absolute((width - dw) * 0.5 + ox, (height - dh) * 0.5 + oy)
                    .size(dw, dh)
                    .pixels_fit(pixels, SurfaceFit::Fit),
            );
    } else {
        canvas = canvas.center().child(t.label("Unable to render SVG", 13., 400., t.soft));
    }
    canvas
}

/// Compact segmented button helper matching FileSmith's native toolbar aesthetic.
pub fn mode_btn(key: &'static str, label: &'static str, active: bool, t: &Theme) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(label)
        .cursor(Cursor::Pointer)
        .h(24.)
        .px(9.)
        .center()
        .radius(5.)
        .fill(if active { t.active_bg } else { Color::TRANSPARENT })
        .hover(if active { t.active_bg } else { t.hover })
        .child(t.label(
            label,
            12.,
            if active { 600. } else { 400. },
            if active { t.ink } else { t.muted },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dimensions_and_viewbox() {
        assert_eq!(
            parse_svg_dims(r#"<svg width="24" height="24" viewBox="0 0 24 24"></svg>"#),
            Some("24 × 24".into())
        );
        assert_eq!(
            parse_svg_dims(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 630"></svg>"#),
            Some("1200 × 630".into())
        );
        assert_eq!(
            parse_svg_dims(r#"<svg width="48px" height="32.5px"></svg>"#),
            Some("48 × 32.5".into())
        );
        assert_eq!(parse_svg_dims("<not-svg/>"), None);
    }

    #[test]
    fn rasterizes_simple_svg_and_handles_invalid_markup() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><circle cx="32" cy="32" r="24" fill="#ff8f2b"/></svg>"##;
        let (im, w, h) = rasterize_rgba(svg, 128).unwrap();
        assert!(w > 0 && h > 0);
        assert_eq!(im.dimensions(), (w, h));
        let center = im.get_pixel(w / 2, h / 2);
        assert!(center[0] > 200 && center[3] == 255);

        assert!(rasterize_rgba(b"<svg><broken", 128).is_err());
        assert!(rasterize_rgba(b"", 128).is_err());
    }

    #[test]
    fn viewport_zoom_anchors_pointer_and_clamps_pan() {
        let vp = SvgViewport {
            w: 400.,
            h: 300.,
            rw: 200,
            rh: 200,
            pad: 24.,
        };
        let mut zoom = 1.0;
        let mut pan = [0., 0.];
        // Double-click zoom near right edge should keep that side anchored.
        vp.zoom_at(&mut zoom, &mut pan, 2.0, 320., 150.);
        assert!((zoom - 2.0).abs() < 1e-4);
        assert!(pan[0] < 0., "pan x should shift left when zooming into right side");
        assert!(pan[1].abs() < 1e-3);

        // Extreme pan clamps strictly within image bounds.
        vp.pan_by(zoom, &mut pan, 9999., -9999.);
        let [dw, dh] = vp.drawn_size(zoom);
        let mx = ((dw - vp.w) * 0.5).max(0.);
        let my = ((dh - vp.h) * 0.5).max(0.);
        assert!((pan[0] - mx).abs() < 1e-3);
        assert!((pan[1] + my).abs() < 1e-3);

        // Second inspect resets back to fit.
        vp.inspect_at(&mut zoom, &mut pan, 200., 150.);
        assert!((zoom - 1.0).abs() < 1e-4);
        assert_eq!(pan, [0., 0.]);
    }
}

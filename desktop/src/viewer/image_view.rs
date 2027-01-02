use super::*;

const MAX_ZOOM: f32 = 16.;

/// Store magnification and offset in device pixels so changing display
/// scale keeps the original image detail centered. Zero zoom is live Fit.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct ImagePreferences {
    zoom: f32,
    pan: [f32; 2],
    rotation: u8,
}

impl ImagePreferences {
    pub(crate) fn capture(d: &Doc) -> Self {
        Self {
            zoom: d.view_zoom,
            pan: d.view_pan,
            rotation: d.image_orientation(),
        }
    }

    pub(crate) fn apply(&self, d: &mut Doc) {
        d.view_rotation = i32::from(self.rotation % 4);
        if self.zoom.is_finite() && self.zoom > 0. {
            d.view_zoom = self.zoom.min(MAX_ZOOM);
            d.view_pan = self.pan.map(|v| if v.is_finite() { v } else { 0. });
        } else {
            d.view_zoom = 0.;
            d.view_pan = [0.; 2];
        }
    }
}

enum Zoom {
    Fit,
    Actual,
    Inspect,
    In,
    Out,
    By(f32),
    Pan(f32, f32),
    Rotate,
    RotateCCW,
}

// Layout and gestures use window points. Only stored pan and zoom use physical pixels.
#[derive(Clone, Copy)]
struct Viewport {
    w: f32,
    h: f32,
    dpi: f32,
    iw: f32,
    ih: f32,
}

impl Viewport {
    fn oriented(mut self, rotation: u8) -> Self {
        if rotation % 2 == 1 {
            std::mem::swap(&mut self.iw, &mut self.ih);
        }
        self
    }

    fn pan(self, d: &Doc, scale: f32) -> [f32; 2] {
        self.bounded_pan(d.view_pan.map(|v| v / self.dpi), scale)
    }

    fn store_pan(self, d: &mut Doc, pan: [f32; 2], scale: f32) {
        d.view_pan = self.bounded_pan(pan, scale).map(|v| v * self.dpi);
    }

    fn fit(self) -> f32 {
        ((self.w / self.iw).min(self.h / self.ih) * self.dpi).min(1.)
    }

    fn min_zoom(self) -> f32 {
        self.fit().min(0.01)
    }

    // Use repeatable photographic magnifications for the buttons and keyboard.
    // Keep analog wheel, scrub and pinch motion continuous between these stops.
    fn step(self, old: f32, up: bool) -> f32 {
        const STOPS: &[f32] = &[
            0.01,
            0.02,
            0.03,
            0.05,
            0.075,
            0.1,
            0.125,
            0.16,
            0.2,
            0.25,
            1. / 3.,
            0.5,
            2. / 3.,
            0.75,
            1.,
            1.25,
            1.5,
            2.,
            3.,
            4.,
            6.,
            8.,
            12.,
            MAX_ZOOM,
        ];
        if up {
            STOPS.iter().copied().find(|&v| v > old).unwrap_or(MAX_ZOOM)
        } else {
            STOPS
                .iter()
                .rev()
                .copied()
                .find(|&v| v < old)
                .unwrap_or(self.min_zoom())
        }
    }

    fn scale(self, d: &Doc) -> f32 {
        if d.view_zoom == 0. {
            self.fit()
        } else {
            d.view_zoom.max(self.min_zoom())
        }
    }

    fn snap(self, x: f32) -> f32 {
        (x * self.dpi).round() / self.dpi
    }

    fn size(self, scale: f32) -> [f32; 2] {
        [self.iw, self.ih].map(|v| (v * scale).round().max(1.) / self.dpi)
    }

    fn bounded_pan(self, [x, y]: [f32; 2], scale: f32) -> [f32; 2] {
        let [dw, dh] = self.size(scale);
        let mx = ((dw - self.w) / 2.).max(0.);
        let my = ((dh - self.h) / 2.).max(0.);
        [x.clamp(-mx, mx), y.clamp(-my, my)]
    }

    fn change(self, d: &mut Doc, action: Zoom, x: f32, y: f32) {
        // Several wheel or pinch events can arrive between two paints.
        let old = self.scale(d);
        let [px, py] = self.pan(d, old);
        let next = match action {
            Zoom::Inspect if old < 1. => 1.,
            Zoom::Inspect if old == 1. && self.fit() == 1. => 2.,
            Zoom::Fit | Zoom::Inspect => {
                d.view_pan = [0.; 2];
                d.view_zoom = 0.;
                return;
            }
            Zoom::Pan(dx, dy) => {
                self.store_pan(d, [px + dx, py + dy], old);
                return;
            }
            Zoom::Rotate => {
                d.view_rotation += 1;
                // Keep the same point in the middle. Clamp for display only:
                // four turns should restore the exact crop even at an edge.
                let [x, y] = d.view_pan;
                d.view_pan = [-y, x];
                return;
            }
            Zoom::RotateCCW => {
                d.view_rotation -= 1;
                let [x, y] = d.view_pan;
                d.view_pan = [y, -x];
                return;
            }
            Zoom::Actual => 1.,
            Zoom::In => self.step(old, true),
            Zoom::Out => self.step(old, false),
            Zoom::By(f) => {
                let next = (old * f).clamp(self.min_zoom(), MAX_ZOOM);
                if next == old {
                    return;
                }
                next
            }
        };
        // A fitted image can have an odd pixel count. Anchor the first zoom to the
        // actual drawn edge, then keep subpixel pan between consecutive gestures.
        let [ow, oh] = self.size(old);
        let [nw, nh] = self.size(next);
        let anchor = |point: f32, offset: f32, span: f32, from: f32, to: f32| {
            // Keyboard and toolbar zoom should keep a centered image centered.
            if point == span * 0.5 && offset == 0. {
                return 0.;
            }
            let origin = (span - from) * 0.5 + offset;
            let origin = if d.view_zoom == 0. {
                self.snap(origin)
            } else {
                origin
            };
            point - (point - origin) / from * to - (span - to) * 0.5
        };
        let pan = [anchor(x, px, self.w, ow, nw), anchor(y, py, self.h, oh, nh)];
        self.store_pan(d, pan, next);
        d.view_zoom = next;
    }
}

fn percent(scale: f32) -> String {
    let tenths = (scale * 1000.).round();
    if tenths < 1000. && tenths % 10. != 0. {
        format!("{:.1}%", tenths / 10.)
    } else {
        format!("{:.0}%", (scale * 100.).round())
    }
}

fn zoom(tx: &mut Tx, action: Zoom, animated: bool) {
    // Rune provides the window scale on the input event, before the layout callback.
    let dpi = tx.scale();
    tx.read_layout("image-viewer", move |s: &mut State, rect, tx| {
        let Some([_, _, w, h]) = rect else { return };
        let Some(d) = s.doc_mut().filter(|d| d.kind() == Kind::Image) else {
            return;
        };
        let Some(&(_, iw, ih, _)) = d.preview.as_ref() else {
            return;
        };
        let viewport = Viewport { w, h, dpi, iw, ih }.oriented(d.image_orientation());
        viewport.change(d, action, w / 2., h / 2.);
        if animated {
            tx.animated();
        } else {
            tx.instant();
        }
    });
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) enum Backdrop {
    #[default]
    Dark,
    Light,
    White,
    Black,
}

impl Backdrop {
    fn next(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::White,
            Self::White => Self::Black,
            Self::Black => Self::Dark,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark checker",
            Self::Light => "Light checker",
            Self::White => "White",
            Self::Black => "Black",
        }
    }

    fn checker_pixels(self) -> Pixels {
        fn tile(a: [u8; 4], b: [u8; 4]) -> Pixels {
            let px = Pixels::new();
            px.set(2, 2, [a, b, b, a].concat());
            px
        }
        thread_local! {
            static DARK: Pixels = tile([0x28,0x2a,0x31,255],[0x36,0x39,0x42,255]);
            static LIGHT: Pixels = tile([0xe4,0xe5,0xe8,255],[0xfa,0xfa,0xfa,255]);
        }
        match self {
            Self::Dark => DARK.with(Clone::clone),
            Self::Light => LIGHT.with(Clone::clone),
            Self::White | Self::Black => unreachable!("solid backdrop has no checker tile"),
        }
    }

    fn layer(self) -> El {
        let layer = el().w_full().h_full().absolute(0., 0.);
        match self {
            Self::Dark | Self::Light => layer
                .pixels_wrap(
                    &self.checker_pixels(),
                    [0., 0., 16., 16.],
                    rune::PixelsWrap::Repeat,
                )
                .image_filter(rune::ImageFilter::Nearest),
            Self::White => layer.fill(color("#ffffff")),
            Self::Black => layer.fill(color("#000000")),
        }
    }

    fn swatch(self) -> El {
        let box_el = el()
            .size(16., 16.)
            .radius(4.)
            .clip_rounded(4.)
            .border(1., color("#ffffff38"));
        match self {
            Self::Dark | Self::Light => box_el
                .pixels_wrap(
                    &self.checker_pixels(),
                    [0., 0., 8., 8.],
                    rune::PixelsWrap::Repeat,
                )
                .image_filter(rune::ImageFilter::Nearest),
            Self::White => box_el.fill(color("#ffffff")),
            Self::Black => box_el.fill(color("#000000")),
        }
    }
}

struct SiblingCache {
    dir: PathBuf,
    modified: Option<std::time::SystemTime>,
    items: Vec<PathBuf>,
}

thread_local! {
    static SIBLING_CACHE: std::cell::RefCell<Option<SiblingCache>> =
        const { std::cell::RefCell::new(None) };
}

fn is_hidden(path: &std::path::Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

fn compare_sibling_paths(a: &std::path::Path, b: &std::path::Path) -> std::cmp::Ordering {
    let an = a
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let bn = b
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    crate::music::natural(&an, &bn).then_with(|| a.cmp(b))
}

fn scan_siblings(dir: &std::path::Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            if name.as_encoded_bytes().starts_with(b".") {
                return None;
            }
            let path = entry.path();
            if Kind::of(&path).ok() != Some(Kind::Image)
                || !std::fs::metadata(&path).is_ok_and(|m| m.is_file())
            {
                return None;
            }
            Some((name.to_string_lossy().to_lowercase(), path))
        })
        .collect();
    items.sort_by(|(an, ap), (bn, bp)| crate::music::natural(an, bn).then_with(|| ap.cmp(bp)));
    items.into_iter().map(|(_, p)| p).collect()
}

fn with_siblings<R>(
    current_path: &std::path::Path,
    f: impl FnOnce(&[PathBuf], usize) -> R,
) -> Option<R> {
    let dir = current_path.parent()?;
    let modified = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    let hidden_current = is_hidden(current_path);
    SIBLING_CACHE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let fresh = slot.as_ref().is_some_and(|cache| {
            cache.dir == dir && modified.is_some() && cache.modified == modified
        });
        if !fresh {
            *slot = Some(SiblingCache {
                dir: dir.to_path_buf(),
                modified,
                items: scan_siblings(dir),
            });
        }
        let items = &slot.as_ref()?.items;
        if hidden_current {
            let mut with_current = items.clone();
            if !with_current.iter().any(|p| p == current_path) {
                let pos = with_current
                    .binary_search_by(|p| compare_sibling_paths(p, current_path))
                    .unwrap_or_else(|i| i);
                with_current.insert(pos, current_path.to_path_buf());
            }
            let idx = with_current.iter().position(|p| p == current_path)?;
            Some(f(&with_current, idx))
        } else {
            let idx = items.iter().position(|p| p == current_path)?;
            Some(f(items, idx))
        }
    })
}

fn sibling_position(current_path: &std::path::Path) -> Option<(usize, usize)> {
    with_siblings(current_path, |items, idx| {
        (items.len() > 1).then_some((idx + 1, items.len()))
    })
    .flatten()
}

fn metadata_label(dims: &str, file_size: u64, sibling_pos: Option<(usize, usize)>) -> String {
    let mut meta = dims.to_owned();
    if file_size > 0 {
        meta.push_str(" · ");
        meta.push_str(&engine::format_bytes(file_size));
    }
    if let Some((idx, total)) = sibling_pos {
        meta.push_str(&format!(" · {idx} / {total}"));
    }
    meta
}

fn step_sibling(s: &mut State, delta: isize, tx: &mut Tx) -> bool {
    let Some(slot) = s.active else { return false };
    let Some(current_path) = s.docs.get(slot).and_then(|d| d.path.clone()) else {
        return false;
    };
    let Some(next_path) = with_siblings(&current_path, |siblings, idx| {
        if siblings.len() < 2 {
            return None;
        }
        let next_idx = (idx as isize + delta).rem_euclid(siblings.len() as isize) as usize;
        Some(siblings[next_idx].clone())
    })
    .flatten() else {
        return false;
    };
    if let Some(existing) = s
        .docs
        .iter()
        .position(|d| d.path.as_ref() == Some(&next_path))
    {
        s.select_tab(existing);
        s.reveal(tx);
        return true;
    }
    if let Some(tab) = session::Tab::capture(&s.docs[slot]) {
        s.remembered.remember(&tab);
    }
    s.leave_tab();
    let mut doc = State::make_doc(
        s.next_id,
        Some(next_path.clone()),
        file_stem_of(&next_path),
        Kind::Image,
    );
    s.next_id += 1;
    s.remembered.apply(&mut doc);
    s.docs[slot] = doc;
    s.tab_labels.take();
    s.activate();
    s.reveal(tx);
    true
}

pub(super) fn key(s: &mut State, key: &Key, tx: &mut Tx) -> bool {
    let at_fit = s.doc().is_some_and(|d| d.view_zoom == 0.);
    match key {
        Key::Text(c)
            if c.eq_ignore_ascii_case("b") && s.doc().is_some_and(|d| d.data.info.has_alpha) =>
        {
            s.player.backdrop = s.player.backdrop.next();
            s.player.flash(Readout::Backdrop, tx);
            return true;
        }
        Key::PageUp => return step_sibling(s, -1, tx),
        Key::PageDown => return step_sibling(s, 1, tx),
        Key::Left if at_fit => return step_sibling(s, -1, tx),
        Key::Right if at_fit => return step_sibling(s, 1, tx),
        _ => {}
    }
    let pan = 48.;
    let (action, animated) = match key {
        Key::Left => (Zoom::Pan(pan, 0.), false),
        Key::Right => (Zoom::Pan(-pan, 0.), false),
        Key::Up => (Zoom::Pan(0., pan), false),
        Key::Down => (Zoom::Pan(0., -pan), false),
        Key::Command('+' | '=') => (Zoom::In, true),
        Key::Command('-') => (Zoom::Out, true),
        Key::Command('0') => (Zoom::Fit, true),
        Key::Text(c) => match c.as_str() {
            "+" | "=" => (Zoom::In, true),
            "-" => (Zoom::Out, true),
            "0" => (Zoom::Fit, true),
            "1" => (Zoom::Actual, true),
            "r" => (Zoom::Rotate, true),
            "R" => (Zoom::RotateCCW, true),
            _ => return false,
        },
        _ => return false,
    };
    s.player.show_controls(tx);
    zoom(tx, action, animated);
    true
}

pub(super) fn view(
    s: &State,
    d: &Doc,
    t: &Theme,
    [w, h]: [f32; 2],
    dpi: f32,
    show: bool,
    fullscreen: bool,
) -> El {
    let Some((px, iw, ih, dims)) = &d.preview else {
        return el().size(w, h);
    };
    let v = Viewport {
        w,
        h,
        dpi,
        iw: *iw,
        ih: *ih,
    }
    .oriented(d.image_orientation());
    let scale = v.scale(d);
    let [dw, dh] = v.size(scale);
    let [x, y] = v.pan(d, scale);
    // Rotate the texture at its center without re-decoding or copying pixels.
    let (tw, th) = if d.view_rotation % 2 == 0 {
        (dw, dh)
    } else {
        (dh, dw)
    };
    let mut frame = el()
        .key(format!("image-frame-{}", d.id))
        .size(tw, th)
        .rotate(d.view_rotation as f32 * std::f32::consts::FRAC_PI_2)
        .absolute(
            v.snap((w - dw) * 0.5 + x) + (dw - tw) * 0.5,
            v.snap((h - dh) * 0.5 + y) + (dh - th) * 0.5,
        )
        .animated_changes()
        .frame_motion(ease(0.16))
        .offset_motion(ease(0.16))
        .rotate_motion(ease(0.18));
    if d.data.info.has_alpha {
        frame = frame.child(s.player.backdrop.layer());
    }
    frame = frame.child(
        el().w_full()
            .h_full()
            .absolute(0., 0.)
            .pixels(px)
            .image_filter(if scale >= 4. {
                rune::ImageFilter::Nearest
            } else {
                rune::ImageFilter::Linear
            }),
    );
    let mut canvas = el()
        .key("image-viewer")
        .size(w, h)
        .clip_rounded(0.)
        .child(frame)
        .cursor(if dw > w || dh > h {
            Cursor::Grab
        } else if scale > 1. {
            Cursor::ZoomOut
        } else {
            Cursor::ZoomIn
        })
        .on_drag(move |s: &mut State, drag: &mut Drag, tx| {
            if drag.phase == Phase::Up || drag.cancelled() {
                tx.set_cursor(None);
            }
            let Some(d) = s.doc_mut() else { return };
            if drag.phase == Phase::Down {
                if drag.clicks == 2 {
                    v.change(d, Zoom::Inspect, drag.x, drag.y);
                }
                drag.data_xy = d.view_pan;
                let [dw, dh] = v.size(v.scale(d));
                if dw > w || dh > h {
                    tx.set_cursor(Some(Cursor::Grabbing));
                }
                s.player.show_controls(tx);
            } else if drag.cancelled() {
                d.view_pan = drag.data_xy;
            } else {
                // Consume incremental travel so reversing at an edge responds immediately.
                let [dx, dy, ..] = drag.data_rect;
                let speed = if drag.press_mods().shift { 0.25 } else { 1. };
                v.change(
                    d,
                    Zoom::Pan((drag.dx - dx) * speed, (drag.dy - dy) * speed),
                    0.,
                    0.,
                );
                drag.data_rect = [drag.dx, drag.dy, 0., 0.];
            }
            tx.instant();
        })
        .on_smart_magnify(move |s: &mut State, x, y, tx| {
            if let Some(d) = s.doc_mut() {
                v.change(d, Zoom::Inspect, x, y);
            }
            s.player.show_controls(tx);
            tx.instant();
            true
        })
        .on_wheel(move |s: &mut State, e: rune::WheelEvent, tx| {
            if let Some(d) = s.doc_mut() {
                let action = if (e.precise || e.touch) && !e.notch && !e.mods.cmd {
                    Zoom::Pan(e.dx, e.dy)
                } else {
                    // A notch should feel the same regardless of OS scroll-line settings.
                    let delta = e.ticks.map_or(e.dy / 220., |ticks| ticks * 1.25_f32.ln());
                    Zoom::By(delta.clamp(-0.7, 0.7).exp())
                };
                v.change(d, action, e.x, e.y);
            }
            s.player.show_controls(tx);
            tx.instant();
            true
        })
        .on_magnify(move |s: &mut State, e: rune::MagnifyEvent, tx| {
            if let Some(d) = s.doc_mut() {
                v.change(d, Zoom::By(1. + e.delta), e.x, e.y);
            }
            s.player.show_controls(tx);
            tx.instant();
            true
        });
    if show {
        let ic = &s.icons;
        let fit = d.view_zoom == 0.;
        let actual = !fit && (scale - 1.).abs() < 1e-4;
        let rotated = d.image_orientation() != 0;
        let rotation_deg = u32::from(d.image_orientation()) * 90;
        let has_alpha = d.data.info.has_alpha;
        let percent = percent(scale);
        let at_min = scale <= v.min_zoom();
        let at_max = scale >= MAX_ZOOM;
        const HIT: f32 = 40.;
        const READOUT: f32 = 62.;
        const FIT: f32 = 48.;
        const INSET: f32 = 4.;
        const DIVIDER: f32 = 13.;
        let separator = || {
            row()
                .w(DIVIDER)
                .center()
                .child(el().size(1., 18.).fill(t.key_border))
        };
        let target = |el: El| el.size(HIT, HIT).radius(8.);
        let button = |id: &str, label: &str| target(super::button(id, label));
        let dims = if d.image_orientation() % 2 == 1 {
            format!("{} × {} px", v.iw.round() as u32, v.ih.round() as u32)
        } else {
            dims.clone()
        };
        let sibling_pos = d.path.as_deref().and_then(sibling_position);
        let dims = metadata_label(&dims, d.data.info.file_size, sibling_pos);
        let right_buttons = 2 + usize::from(has_alpha);
        let controls_only_w = DIVIDER + (2 + right_buttons) as f32 * HIT + READOUT + FIT + 2. * INSET;
        let show_meta = w >= controls_only_w + DIVIDER + 110.;
        let fixed_w = controls_only_w + if show_meta { DIVIDER } else { 0. };
        let max_dims_w = (w - fixed_w - 24.).max(84.).min(320.);
        let dims_w = (dims.chars().count() as f32 * 6.8 + 18.)
            .round()
            .clamp(84., max_dims_w);
        let mut line = row().center_y().px(INSET);
        if show_meta {
            line = line
                .child(
                    row()
                        .w(dims_w)
                        .center()
                        .help(dims.clone())
                        .help_delay(0.5)
                        .child(
                            rune::text(dims)
                                .font(ui::sans(12., 400.).features("'tnum' 1"))
                                .color(t.muted)
                                .max_w((dims_w - 14.).max(0.))
                                .truncate_fade(),
                        ),
                )
                .child(separator());
        }
        line = line
            .child(
                button("viewer-minus", "Zoom out (−)")
                    .disabled(at_min)
                    .cursor(if at_min {
                        Cursor::Default
                    } else {
                        Cursor::Pointer
                    })
                    .on_press(|_: &mut State, tx: &mut Tx| zoom(tx, Zoom::Out, true))
                    .child(t.icon(&ic.minus, 18., if at_min { t.soft } else { t.ink })),
            )
            .child(
                button("viewer-actual", "Click for 1:1 (1) · Drag to zoom")
                    .label(format!("Zoom {percent}, actual size (1)"))
                    .w(READOUT)
                    .cursor(Cursor::ResizeEw)
                    .click_slop(4.)
                    .on_drag(move |s: &mut State, drag: &mut Drag, tx| {
                        let Some(d) = s.doc_mut() else { return };
                        if drag.phase == Phase::Down {
                            drag.data = d.view_zoom;
                            drag.data_xy = d.view_pan;
                        } else {
                            // Start from the saved crop each time. Reversing the scrub
                            // restores the same subject even after zooming out past Fit.
                            d.view_zoom = drag.data;
                            d.view_pan = drag.data_xy;
                            if !drag.cancelled() && drag.dx.abs() > 4. {
                                let stops = (drag.dx - drag.dx.signum() * 4.) / 96.;
                                v.change(d, Zoom::By(stops.exp2()), w * 0.5, h * 0.5);
                            }
                        }
                        s.player.show_controls(tx);
                        tx.instant();
                    })
                    .checked(actual)
                    .fill(if actual {
                        t.active_bg
                    } else {
                        Color::TRANSPARENT
                    })
                    .on_press(|_: &mut State, tx: &mut Tx| zoom(tx, Zoom::Actual, true))
                    .child(t.number(percent, if actual { t.active_ink } else { t.ink })),
            )
            .child(
                button("viewer-plus", "Zoom in (+)")
                    .disabled(at_max)
                    .cursor(if at_max {
                        Cursor::Default
                    } else {
                        Cursor::Pointer
                    })
                    .on_press(|_: &mut State, tx: &mut Tx| zoom(tx, Zoom::In, true))
                    .child(t.icon(&ic.plus, 18., if at_max { t.soft } else { t.ink })),
            )
            .child(
                button("viewer-fit", "Fit to window (0)")
                    .w(FIT)
                    .checked(fit)
                    .fill(if fit { t.active_bg } else { Color::TRANSPARENT })
                    .on_press(|_: &mut State, tx: &mut Tx| zoom(tx, Zoom::Fit, true))
                    .child(t.label("Fit", 13., 500., if fit { t.active_ink } else { t.muted })),
            )
            .child(separator());
        if has_alpha {
            let backdrop = s.player.backdrop;
            line = line.child(
                button(
                    "viewer-backdrop",
                    &format!("Backdrop: {} (B)", backdrop.label()),
                )
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.player.backdrop = s.player.backdrop.next();
                    s.player.flash(Readout::Backdrop, tx);
                    s.player.show_controls(tx);
                })
                .child(backdrop.swatch()),
            );
        }
        line = line
            .child(
                button(
                    "viewer-rotate",
                    &if rotated {
                        format!(
                            "Rotated {rotation_deg}° · Rotate (R clockwise · Shift+R counter-clockwise)"
                        )
                    } else {
                        "Rotate (R clockwise · Shift+R counter-clockwise)".into()
                    },
                )
                .checked(rotated)
                .fill(if rotated {
                    t.active_bg
                } else {
                    Color::TRANSPARENT
                })
                .on_press(|_: &mut State, tx: &mut Tx| zoom(tx, Zoom::Rotate, true))
                .on_press_with(rune::Mods::SHIFT, |_: &mut State, tx: &mut Tx| {
                    zoom(tx, Zoom::RotateCCW, true)
                })
                .child(t.icon(
                    &ic.rotate_cw,
                    17.,
                    if rotated { t.active_ink } else { t.ink },
                )),
            )
            .child(target(focus_button(s, t, fullscreen)));
        let width = if show_meta { dims_w } else { 0. } + fixed_w;
        canvas = canvas.child(
            overlay(width, HIT + 2. * INSET, w, h)
                .cursor(Cursor::Default)
                .enter_in_instant()
                .child(line),
        );
        if fit && sibling_pos.is_some() && w >= 420. && h >= 200. {
            let nav_size = 38.;
            let nav_y = ((h - nav_size) * 0.5).round();
            let nav = |id: &'static str, label: &'static str, icon: &Pixels, delta: isize, x: f32| {
                hold_controls(
                    super::button(id, label)
                        .size(nav_size, nav_size)
                        .radius(nav_size * 0.5)
                        .fill(color("#121319cc"))
                        .border(1., color("#ffffff1a"))
                        .shadow(4., 16., color("#00000044"))
                        .hover(color("#1e202be6"))
                        .press(color("#2b2e3cf0"))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            step_sibling(s, delta, tx);
                            s.player.show_controls(tx);
                        })
                        .child(t.icon(icon, 18., t.ink)),
                )
                .absolute(x, nav_y)
                .enter_in_instant()
            };
            canvas = canvas
                .child(nav("viewer-prev", "Previous image (PgUp)", &ic.chevron_left, -1, 16.))
                .child(nav(
                    "viewer-next",
                    "Next image (PgDn)",
                    &ic.chevron_right,
                    1,
                    (w - nav_size - 16.).round(),
                ));
        }
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: Viewport = Viewport {
        w: 680.,
        h: 460.,
        dpi: 1.,
        iw: 3200.,
        ih: 2133.,
    };

    #[test]
    fn decode_only_marks_pngs_with_transparent_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alpha.png");
        let mut im = image::RgbaImage::from_pixel(2, 2, image::Rgba([255; 4]));
        for alpha in [255, 254, 0] {
            im.get_pixel_mut(1, 1)[3] = alpha;
            im.save(&path).unwrap();
            let loaded = engine::load(&path, Kind::Image, &Default::default(), 0).unwrap();
            assert_eq!(loaded.data.info.has_alpha, alpha < 255);
        }
    }

    #[test]
    fn backdrop_cycle() {
        use Backdrop::*;
        assert_eq!(
            [Dark, Light, White, Black].map(Backdrop::next),
            [Light, White, Black, Dark]
        );
    }

    #[test]
    fn resumed_crop_keeps_source_center_across_window_and_display_changes() {
        let mut d = State::make_doc(1, None, String::new(), Kind::Image);
        PHOTO.change(&mut d, Zoom::Actual, PHOTO.w / 2., PHOTO.h / 2.);
        PHOTO.change(&mut d, Zoom::Pan(300., -144.), 0., 0.);
        PHOTO.change(&mut d, Zoom::Rotate, 0., 0.);
        let saved = serde_json::to_string(&ImagePreferences::capture(&d)).unwrap();
        let mut restored = State::make_doc(2, None, String::new(), Kind::Image);
        serde_json::from_str::<ImagePreferences>(&saved)
            .unwrap()
            .apply(&mut restored);
        assert_eq!(restored.view_rotation, 1);
        let v = Viewport {
            w: 820.,
            h: 590.,
            dpi: 2.,
            ..PHOTO
        }
        .oriented(restored.image_orientation());
        assert_eq!(v.scale(&restored), 1.);
        assert_eq!(v.size(1.), [1066.5, 1600.]);
        assert_eq!(v.pan(&restored, 1.), [72., 150.]);
        v.change(&mut restored, Zoom::Pan(10., -30.), 0., 0.);
        assert_eq!(restored.view_pan, [164., 240.]);
        for rotation in 1..=3 {
            PHOTO
                .oriented(rotation)
                .change(&mut restored, Zoom::Rotate, 0., 0.);
        }
        assert_eq!(restored.view_rotation, 4);
        assert_eq!(ImagePreferences::capture(&restored).rotation, 0);
        assert_eq!(restored.view_pan, [240., -164.]);
    }

    #[test]
    fn restored_fit_follows_new_viewport_and_clamps_invalid_zoom() {
        let mut d = State::make_doc(1, None, String::new(), Kind::Image);
        let pref = ImagePreferences {
            rotation: 5,
            zoom: -2.,
            pan: [540., -32.],
        };
        pref.apply(&mut d);
        assert_eq!(d.view_rotation, 1);
        assert_eq!(d.view_pan, [0., 0.]);
        for dpi in [1., 2.] {
            let v = Viewport { dpi, ..PHOTO }.oriented(d.image_orientation());
            assert_eq!(v.scale(&d), v.fit());
        }
        ImagePreferences { zoom: 200., ..pref }.apply(&mut d);
        assert_eq!(d.view_zoom, MAX_ZOOM);
    }

    #[test]
    fn steps_hit_actual_size_and_respect_the_limits() {
        let v = Viewport { dpi: 2., ..PHOTO };
        let mut d = State::make_doc(1, None, String::new(), Kind::Image);
        assert_eq!(percent(v.fit()), "42.5%");
        for expected in [0.5, 2. / 3., 0.75, 1., 1.25] {
            v.change(&mut d, Zoom::In, 340., 230.);
            assert_eq!(d.view_zoom, expected);
            assert_eq!(d.view_pan, [0., 0.]);
        }
        v.change(&mut d, Zoom::Out, 340., 230.);
        assert_eq!(d.view_zoom, 1.);
        assert_eq!(v.step(MAX_ZOOM, true), MAX_ZOOM);
        assert_eq!(v.step(v.min_zoom(), false), v.min_zoom());
    }

    #[test]
    fn inspect_toggles_fit_and_detail_for_large_and_small_images() {
        let small = Viewport {
            iw: 400.,
            ih: 260.,
            ..PHOTO
        };
        for (v, detail) in [(PHOTO, 1.), (small, 2.)] {
            let mut d = State::make_doc(1, None, String::new(), Kind::Image);
            v.change(&mut d, Zoom::Inspect, 220., 180.);
            assert_eq!(d.view_zoom, detail);
            assert!(d.view_pan[0] > 0.);
            v.change(&mut d, Zoom::Inspect, 220., 180.);
            assert_eq!(d.view_zoom, 0.);
            assert_eq!(d.view_pan, [0., 0.]);
        }
    }

    #[test]
    fn actual_size_preserves_odd_device_pixels() {
        let v = Viewport { dpi: 2., ..PHOTO };
        assert_eq!(v.size(1.), [1600., 1066.5]);
        assert_eq!(v.size(v.fit()), [680., 453.5]);
        assert_eq!(v.bounded_pan([1000., -1000.], 1.), [460., -303.25]);
    }

    #[test]
    fn zoom_uses_the_drawn_edge_and_fit_clears_pan() {
        let mut d = State::make_doc(1, None, String::new(), Kind::Image);
        PHOTO.change(&mut d, Zoom::Actual, 170., 115.);
        let [x, y] = d.view_pan;
        assert!((x - 630.).abs() < 0.001);
        // The rendered image starts at y=4, with an odd height of 453 pixels.
        let source_y = 115. - ((460. - 2133.) / 2. + y);
        assert!((source_y - 111. * 2133. / 453.).abs() < 0.001);
        PHOTO.change(&mut d, Zoom::Pan(100., 0.), 0., 0.);
        PHOTO.change(&mut d, Zoom::Pan(50., 0.), 0., 0.);
        assert!((d.view_pan[0] - 780.).abs() < 0.001);
        PHOTO.change(&mut d, Zoom::Fit, 0., 0.);
        assert_eq!(d.view_pan, [0., 0.]);
        assert_eq!(PHOTO.scale(&d), PHOTO.fit());
        PHOTO.change(&mut d, Zoom::By(1.), 10., 50.);
        assert_eq!(d.view_zoom, 0.);
        PHOTO.change(&mut d, Zoom::Actual, PHOTO.w / 2., PHOTO.h / 2.);
        assert_eq!(d.view_pan, [0., 0.]);
    }

    #[test]
    fn counter_clockwise_rotate_inverts_clockwise_rotation_and_pan() {
        let mut d = State::make_doc(1, None, String::new(), Kind::Image);
        PHOTO.change(&mut d, Zoom::Actual, PHOTO.w / 2., PHOTO.h / 2.);
        PHOTO.change(&mut d, Zoom::Pan(120., -48.), 0., 0.);
        let original_pan = d.view_pan;
        PHOTO.change(&mut d, Zoom::Rotate, 0., 0.);
        assert_eq!(d.view_rotation, 1);
        PHOTO
            .oriented(1)
            .change(&mut d, Zoom::RotateCCW, 0., 0.);
        assert_eq!(d.view_rotation, 0);
        assert_eq!(d.view_pan, original_pan);
        PHOTO.change(&mut d, Zoom::RotateCCW, 0., 0.);
        assert_eq!(d.view_rotation, -1);
        assert_eq!(ImagePreferences::capture(&d).rotation, 3);
    }

    #[test]
    fn metadata_label_formats_size_and_sibling_position() {
        assert_eq!(metadata_label("800 × 600 px", 0, None), "800 × 600 px");
        assert_eq!(
            metadata_label("800 × 600 px", 1_420_000, None),
            "800 × 600 px · 1.42 MB"
        );
        assert_eq!(
            metadata_label("800 × 600 px", 1_420_000, Some((2, 12))),
            "800 × 600 px · 1.42 MB · 2 / 12"
        );
    }

    #[test]
    fn siblings_sort_naturally_follow_file_symlinks_and_keep_hidden_current() {
        let dir = tempfile::tempdir().unwrap();
        let target_dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("img2.png");
        let ten = dir.path().join("IMG10.png");
        let hidden = dir.path().join(".secret.png");
        let txt = dir.path().join("notes.txt");
        let nested = dir.path().join("sub.png");
        let target = target_dir.path().join("ext.png");
        std::fs::write(&real, b"").unwrap();
        std::fs::write(&ten, b"").unwrap();
        std::fs::write(&hidden, b"").unwrap();
        std::fs::write(&txt, b"").unwrap();
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(&target, b"").unwrap();

        #[cfg(unix)]
        let link = {
            let link = dir.path().join("img3.png");
            let broken = dir.path().join("img4.png");
            let dir_link = dir.path().join("img5.png");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            std::os::unix::fs::symlink(target_dir.path().join("missing.png"), &broken).unwrap();
            std::os::unix::fs::symlink(target_dir.path(), &dir_link).unwrap();
            link
        };

        let listed = with_siblings(&real, |items, idx| (items.to_vec(), idx)).unwrap();
        #[cfg(unix)]
        {
            assert_eq!(listed.0, vec![real.clone(), link.clone(), ten.clone()]);
            assert_eq!(listed.1, 0);
            assert_eq!(sibling_position(&link), Some((2, 3)));
            assert_eq!(sibling_position(&ten), Some((3, 3)));
        }
        #[cfg(not(unix))]
        {
            assert_eq!(listed.0, vec![real.clone(), ten.clone()]);
            assert_eq!(listed.1, 0);
            assert_eq!(sibling_position(&ten), Some((2, 2)));
        }

        let hidden_pos = sibling_position(&hidden).unwrap();
        assert_eq!(hidden_pos.0, 1);
        assert_eq!(hidden_pos.1, listed.0.len() + 1);
    }

    #[test]
    fn percent_rounds_float_noise_without_losing_fractional_fit_values() {
        assert_eq!(percent(0.425), "42.5%");
        assert_eq!(percent(0.14), "14%");
        assert_eq!(percent(0.29), "29%");
        assert_eq!(percent(0.57), "57%");
        assert_eq!(percent(0.99999), "100%");
        assert_eq!(percent(0.01), "1%");
        assert_eq!(percent(1.25), "125%");
        assert_eq!(percent(16.), "1600%");
    }
}

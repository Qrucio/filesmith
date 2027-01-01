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
            rotation: d.view_rotation,
        }
    }

    pub(crate) fn apply(&self, d: &mut Doc) {
        d.view_rotation = self.rotation % 4;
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
                d.view_rotation = (d.view_rotation + 1) % 4;
                // Keep the same point in the middle. Clamp for display only:
                // four turns should restore the exact crop even at an edge.
                let [x, y] = d.view_pan;
                d.view_pan = [-y, x];
                return;
            }
            Zoom::RotateCCW => {
                d.view_rotation = (d.view_rotation + 3) % 4;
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
    let value = scale * 100.;
    if value < 100. && value.fract() != 0. {
        format!("{value:.1}%")
    } else {
        format!("{value:.0}%")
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
        let viewport = Viewport { w, h, dpi, iw, ih }.oriented(d.view_rotation);
        viewport.change(d, action, w / 2., h / 2.);
        if animated {
            tx.animated();
        } else {
            tx.instant();
        }
    });
}

fn has_alpha_format(d: &Doc) -> bool {
    let Some(path) = d.path.as_ref() else {
        return true;
    };
    matches!(
        engine::extension(path).as_str(),
        "png" | "webp" | "gif" | "svg" | "ico" | "avif" | "tif" | "tiff" | "bmp"
    )
}

fn checkerboard() -> Pixels {
    thread_local! {
        static TILE: Pixels = {
            let px = Pixels::new();
            px.set(
                2,
                2,
                vec![
                    0x28, 0x2a, 0x31, 0xff, 0x36, 0x39, 0x42, 0xff,
                    0x36, 0x39, 0x42, 0xff, 0x28, 0x2a, 0x31, 0xff,
                ],
            );
            px
        };
    }
    TILE.with(Clone::clone)
}

fn step_sibling(s: &mut State, delta: isize, tx: &mut Tx) -> bool {
    let Some(slot) = s.active else { return false };
    let Some(current_path) = s.docs.get(slot).and_then(|d| d.path.clone()) else {
        return false;
    };
    let Some(dir) = current_path.parent() else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut siblings: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path != current_path
                && (entry.file_name().as_encoded_bytes().starts_with(b".")
                    || !entry.file_type().is_ok_and(|t| t.is_file())
                    || Kind::of(&path).ok() != Some(Kind::Image))
            {
                return None;
            }
            Some(path)
        })
        .collect();
    if siblings.len() < 2 {
        return false;
    }
    siblings.sort_by_cached_key(|p| {
        (
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
            p.clone(),
        )
    });
    let Some(idx) = siblings.iter().position(|p| p == &current_path) else {
        return false;
    };
    let next_idx = (idx as isize + delta).rem_euclid(siblings.len() as isize) as usize;
    let next_path = siblings.swap_remove(next_idx);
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
    .oriented(d.view_rotation);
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
    if has_alpha_format(d) {
        let tile = checkerboard();
        frame = frame.child(
            el().w_full()
                .h_full()
                .absolute(0., 0.)
                .pixels_wrap(&tile, [0., 0., 16., 16.], rune::PixelsWrap::Repeat)
                .image_filter(rune::ImageFilter::Nearest),
        );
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
            if drag.phase == Phase::Up {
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
        let actual = !fit && scale == 1.;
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
        let button = |id, label| target(super::button(id, label));
        let dims = if d.view_rotation % 2 == 1 {
            format!("{} × {} px", v.iw.round() as u32, v.ih.round() as u32)
        } else {
            dims.clone()
        };
        let dims_w = (dims.len() as f32 * 6.8 + 18.).round().clamp(84., 128.);
        let line = row()
            .center_y()
            .px(INSET)
            .child(
                row().w(dims_w).center().child(
                    rune::text(dims)
                        .font(ui::sans(12., 400.).features("'tnum' 1"))
                        .color(t.muted),
                ),
            )
            .child(separator())
            .child(
                button("viewer-minus", "Zoom out (−)")
                    .disabled(at_min)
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
            .child(separator())
            .child(
                button(
                    "viewer-rotate",
                    "Rotate (R clockwise · Shift+R counter-clockwise)",
                )
                .on_press(|_: &mut State, tx: &mut Tx| zoom(tx, Zoom::Rotate, true))
                .on_press_with(rune::Mods::SHIFT, |_: &mut State, tx: &mut Tx| {
                    zoom(tx, Zoom::RotateCCW, true)
                })
                .child(t.icon(&ic.rotate_cw, 17., t.ink)),
            )
            .child(target(focus_button(s, t, fullscreen)));
        let width = dims_w + 2. * DIVIDER + 4. * HIT + READOUT + FIT + 2. * INSET;
        canvas = canvas.child(
            overlay(width, HIT + 2. * INSET, w, h)
                .cursor(Cursor::Default)
                .enter_in_instant()
                .child(line),
        );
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
        .oriented(restored.view_rotation);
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
        assert_eq!(restored.view_rotation, 0);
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
            let v = Viewport { dpi, ..PHOTO }.oriented(d.view_rotation);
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
        assert_eq!(d.view_rotation, 3);
    }
}

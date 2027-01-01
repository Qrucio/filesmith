use rune::{Color, Cursor, Curve, Easing, El, Pixels, TextStyle, Transition, el, hex, row, text};

pub fn color(value: &str) -> Color {
    hex(value).unwrap()
}

// The record sleeve colors carry through to the audio playhead.
pub fn spectrum(bar: El) -> El {
    bar.linear_gradient(
        std::f32::consts::FRAC_PI_2,
        [
            (0., color("#2452ff")),
            (0.30, color("#7f9cff")),
            (0.48, color("#fff0dc")),
            (0.74, color("#ff8f2b")),
            (1., color("#e8382c")),
        ],
    )
}

pub fn ease(seconds: f32) -> Curve {
    Curve::tween(seconds, Easing::cubic(0.23, 1., 0.32, 1.))
}

pub fn measure_text(value: &str, style: TextStyle) -> f32 {
    rune::text::measure(value, &[], style, None).0
}

// Keep compositing local to the controls. Raster pages and video frames
// are never scaled or faded with the chrome.
pub fn floating(panel: El) -> El {
    panel
        .transition(Transition::asymmetric(
            Transition::offset(0., 3.).combined(Transition::opacity()),
            Transition::opacity(),
        ))
        .transition_motion(ease(0.14), ease(0.12))
}

pub fn sans(size: f32, weight: f32) -> TextStyle {
    let tracking = if size >= 32. {
        -0.04 * size
    } else if size >= 22. {
        -0.024 * size
    } else if size >= 16. {
        -0.012 * size
    } else {
        0.
    };
    TextStyle::new(size, weight)
        .family(rune::Family::Named("IBM Plex Sans"))
        .tracking(tracking)
        .lh((size * 1.32).round())
}

const LABEL: f32 = 14.;
const META: f32 = 13.;

pub struct Theme {
    pub light: bool,
    pub bg: Color,
    pub desk: Color,
    pub stage: Color,
    pub field: Color,
    pub hover: Color,
    pub active_bg: Color,
    pub active_ink: Color,
    pub line: Color,
    pub edge: Color,
    pub ink: Color,
    pub muted: Color,
    pub soft: Color,
    pub accent: Color,
    pub accent_bg: Color,
    pub action_bg: Color,
    pub action_ink: Color,
    pub action_hover: Color,
    pub key_bg: Color,
    pub key_border: Color,
    pub paper_shadow: Color,
    pub good: Color,
    pub bad: Color,
}

impl Theme {
    pub fn new(light: bool, _width: f32) -> Self {
        if light {
            Self {
                light: true,
                bg: color("#f6f6f7"),
                desk: color("#e8e9ec"),
                stage: color("#fbfbfc"),
                field: color("#edeef0"),
                hover: color("#0f111a0c"),
                active_bg: color("#10132014"),
                active_ink: color("#12131c"),
                line: color("#0f111a12"),
                edge: color("#0f111a20"),
                ink: color("#12131c"),
                muted: color("#4b4d5a"),
                soft: color("#6b6d7a"),
                accent: color("#2452ff"),
                accent_bg: color("#2452ff1a"),
                action_bg: color("#12131c"),
                action_ink: color("#ffffff"),
                action_hover: color("#242636"),
                key_bg: color("#0f111a0b"),
                key_border: color("#0f111a1a"),
                paper_shadow: color("#12131c1a"),
                good: color("#157347"),
                bad: color("#b9382c"),
            }
        } else {
            Self {
                light: false,
                bg: color("#08090f"),
                desk: color("#0d0f16"),
                stage: color("#11131b"),
                field: color("#191c27"),
                hover: color("#ffffff10"),
                active_bg: color("#ffffff17"),
                active_ink: color("#ffffff"),
                line: color("#ffffff10"),
                edge: color("#ffffff1c"),
                ink: color("#f2f4f8"),
                muted: color("#c4c5cf"),
                soft: color("#a1a4b2"),
                accent: color("#6b93ff"),
                accent_bg: color("#3b6eff24"),
                action_bg: color("#f2f4f8"),
                action_ink: color("#0c0d14"),
                action_hover: color("#ffffff"),
                key_bg: color("#ffffff0e"),
                key_border: color("#ffffff1a"),
                paper_shadow: color("#00000060"),
                good: color("#78d4a2"),
                bad: color("#ff9488"),
            }
        }
    }

    pub fn paper_bg(&self) -> Color {
        if self.light {
            color("#ffffff")
        } else {
            color("#13151f")
        }
    }

    pub fn label(&self, value: impl Into<String>, size: f32, weight: f32, c: Color) -> El {
        text(value.into()).font(sans(size, weight)).color(c)
    }

    pub fn number(&self, value: impl Into<String>, c: Color) -> El {
        text(value.into())
            .font(sans(13., 500.).features("'tnum' 1"))
            .color(c)
    }

    pub fn mono(&self, value: impl Into<String>, size: f32, weight: f32, c: Color) -> El {
        text(value.into())
            .font(
                TextStyle::new(size, weight)
                    .family(rune::Family::Named(if weight >= 500. {
                        "IBM Plex Mono Medium"
                    } else {
                        "IBM Plex Mono"
                    }))
                    .features("'tnum' 1"),
            )
            .color(c)
    }

    pub fn icon(&self, px: &Pixels, size: f32, c: Color) -> El {
        el().size(size, size).pixels(px).pixels_tint(c)
    }

    pub fn keycap(&self, label_txt: impl Into<String>, height: f32, c: Color) -> El {
        row()
            .center()
            .h(height)
            .min_w(height)
            .px(6.)
            .radius(5.)
            .fill(self.key_bg)
            .border(1., self.key_border)
            .child(self.label(label_txt, 11.5, 500., c))
    }

    pub fn primary_icon_btn(&self, key: impl Into<String>, title: &str, px: &Pixels) -> El {
        row()
            .key(key.into())
            .label(title.to_string())
            .role("button")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .center()
            .h(42.0)
            .px(16.0)
            .gap(9.0)
            .radius(10.0)
            .fill(self.action_bg)
            .shadow(
                2.,
                10.,
                color(if self.light { "#12131c1e" } else { "#00000038" }),
            )
            .hover(self.action_hover)
            .press_scale(0.975)
            .press_motion(ease(0.09), ease(0.16))
            .child(self.icon(px, 16., self.action_ink))
            .child(self.label(title, LABEL, 600.0, self.action_ink))
    }

    pub fn secondary_icon_btn(&self, key: impl Into<String>, title: &str, px: &Pixels) -> El {
        row()
            .key(key.into())
            .label(title.to_string())
            .role("button")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .center()
            .h(34.0)
            .px(12.0)
            .gap(7.0)
            .radius(8.0)
            .fill(self.field)
            .border(1.0, self.edge)
            .hover(self.hover)
            .hover_border(self.soft)
            .press(self.line)
            .press_scale(0.97)
            .press_motion(ease(0.09), ease(0.16))
            .child(self.icon(px, 16., self.muted))
            .child(self.label(title, LABEL, 500.0, self.ink))
    }

    pub fn icon_btn(
        &self,
        key: impl Into<String>,
        label_txt: &str,
        px: &Pixels,
        active: bool,
    ) -> El {
        row()
            .key(key.into())
            .label(label_txt.to_string())
            .help(label_txt)
            .help_delay(0.45)
            .role("button")
            .focusable(true)
            .keeps_text_selection()
            .cursor(Cursor::Pointer)
            .center()
            .size(30.0, 30.0)
            .radius(7.0)
            .fill(if active {
                self.active_bg
            } else {
                Color::TRANSPARENT
            })
            .checked(active)
            .hover(if active { self.active_bg } else { self.hover })
            .press(self.line)
            .press_scale(0.95)
            .press_motion(ease(0.09), ease(0.16))
            .child(self.icon(px, 18., if active { self.active_ink } else { self.muted }))
    }

    pub fn segmented_track(&self) -> El {
        row().center_y().gap(2.)
    }

    pub fn segmented_icon_btn(
        &self,
        key: impl Into<String>,
        label_txt: &str,
        px: &Pixels,
        active: bool,
    ) -> El {
        self.icon_btn(key, label_txt, px, active).size(32., 30.)
    }

    pub fn ghost_icon_label(
        &self,
        key: impl Into<String>,
        title: &str,
        px: &Pixels,
        active: bool,
    ) -> El {
        row()
            .key(key.into())
            .label(title.to_string())
            .role("button")
            .focusable(true)
            .keeps_text_selection()
            .cursor(Cursor::Pointer)
            .center()
            .h(28.0)
            .px(8.0)
            .gap(6.0)
            .radius(7.0)
            .fill(if active {
                self.active_bg
            } else {
                Color::TRANSPARENT
            })
            .hover(if active { self.active_bg } else { self.hover })
            .press(self.line)
            .press_scale(0.96)
            .press_motion(ease(0.09), ease(0.16))
            .child(self.icon(px, 14., if active { self.active_ink } else { self.soft }))
            .child(self.label(
                title,
                META,
                if active { 600.0 } else { 500.0 },
                if active { self.active_ink } else { self.muted },
            ))
    }

    pub fn vdivider(&self, height: f32) -> El {
        el().w(1.0).h(height).fill(self.line)
    }
}

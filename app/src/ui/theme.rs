//! One design system for the window, dialogs, hover card and widget.

use std::sync::LazyLock;

use gpui::{point, px, rgb, rgba, App, BoxShadow, Font, FontFeatures, FontWeight, Hsla, SharedString, WindowAppearance};

pub struct Theme {
    pub dark: bool,
    pub bg: Hsla,
    pub surface: Hsla,
    pub surface_2: Hsla,
    pub surface_3: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub muted: Hsla,
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_soft: Hsla,
    pub primary_text: Hsla,
    pub good: Hsla,
    pub warn: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub info_soft: Hsla,
    pub track: Hsla,
    pub ring: Hsla,
}

static LIGHT: LazyLock<Theme> = LazyLock::new(|| Theme {
    dark: false,
    bg: rgb(0xf5f6f8).into(),
    surface: rgb(0xffffff).into(),
    surface_2: rgb(0xf3f4f6).into(),
    surface_3: rgb(0xeceef2).into(),
    border: rgb(0xe4e6eb).into(),
    border_strong: rgb(0xd3d6dd).into(),
    text: rgb(0x0f1115).into(),
    text_2: rgb(0x3f4451).into(),
    muted: rgb(0x6b7180).into(),
    primary: rgb(0x4f5bd5).into(),
    primary_hover: rgb(0x4350c4).into(),
    primary_soft: Hsla::from(rgb(0x4f5bd5)).alpha(0.1),
    primary_text: rgb(0xffffff).into(),
    good: rgb(0x16a34a).into(),
    warn: rgb(0xd97706).into(),
    danger: rgb(0xdc2626).into(),
    danger_soft: rgb(0xfdf0f0).into(),
    info_soft: rgb(0xf1f3fe).into(),
    track: rgb(0xeceef2).into(),
    ring: Hsla::from(rgb(0x4f5bd5)).alpha(0.35),
});

static DARK: LazyLock<Theme> = LazyLock::new(|| Theme {
    dark: true,
    bg: rgb(0x0c0d10).into(),
    surface: rgb(0x141519).into(),
    surface_2: rgb(0x1a1c21).into(),
    surface_3: rgb(0x22242a).into(),
    border: rgb(0x24262d).into(),
    border_strong: rgb(0x32353d).into(),
    text: rgb(0xeceef2).into(),
    text_2: rgb(0xc4c7cf).into(),
    muted: rgb(0x8b909c).into(),
    primary: rgb(0x7c86ff).into(),
    primary_hover: rgb(0x8f98ff).into(),
    primary_soft: Hsla::from(rgb(0x7c86ff)).alpha(0.14),
    primary_text: rgb(0x0b0c14).into(),
    good: rgb(0x34d399).into(),
    warn: rgb(0xfbbf24).into(),
    danger: rgb(0xf87171).into(),
    danger_soft: Hsla::from(rgb(0xf87171)).alpha(0.08),
    info_soft: Hsla::from(rgb(0x7c86ff)).alpha(0.08),
    track: rgb(0x24262d).into(),
    ring: Hsla::from(rgb(0x7c86ff)).alpha(0.45),
});

pub const RADIUS_SM: f32 = 6.;
pub const RADIUS: f32 = 8.;
pub const RADIUS_LG: f32 = 12.;

impl Theme {
    /// `setting` is "system", "light" or "dark".
    pub fn pick(setting: &str, system: WindowAppearance) -> &'static Theme {
        let dark = match setting {
            "light" => false,
            "dark" => true,
            _ => matches!(system, WindowAppearance::Dark | WindowAppearance::VibrantDark),
        };
        if dark { &DARK } else { &LIGHT }
    }

    pub fn shadow_sm(&self) -> Vec<BoxShadow> {
        vec![if self.dark { shadow(1., 2., 0x0000004d) } else { shadow(1., 2., 0x0f11150a) }]
    }

    pub fn shadow(&self) -> Vec<BoxShadow> {
        if self.dark {
            vec![shadow(4., 14., 0x00000040), shadow(1., 2., 0x0000004d)]
        } else {
            vec![shadow(4., 12., 0x0f11150d), shadow(1., 2., 0x0f11150a)]
        }
    }

    pub fn shadow_lg(&self) -> Vec<BoxShadow> {
        if self.dark {
            vec![shadow(2., 8., 0x00000066), shadow(24., 60., 0x00000099)]
        } else {
            vec![shadow(2., 6., 0x0f111514), shadow(20., 48., 0x0f11152e)]
        }
    }

    /// The focus outline: 2px wide, 2px away from the control. `on` is what's behind it.
    pub fn focus_ring(&self, on: Hsla) -> Vec<BoxShadow> {
        vec![halo(4., self.ring), halo(2., on)]
    }

    /// A solid-looking version of the soft primary halo around focused fields.
    pub fn field_ring(&self) -> Vec<BoxShadow> {
        vec![halo(3., self.primary_soft)]
    }
}

pub fn shadow(y: f32, blur: f32, color: u32) -> BoxShadow {
    BoxShadow {
        color: rgba(color).into(),
        offset: point(px(0.), px(y)),
        // CSS blurs over twice the distance GPUI's radius does.
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }
}

/// A sharp outline around a box, `spread` pixels wide.
pub fn halo(spread: f32, color: Hsla) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset: false,
    }
}

/// The interface font this PC has: the first that's installed.
pub fn font_family(cx: &App) -> SharedString {
    static FOUND: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| pick_font(cx, &["Segoe UI Variable Text", "Segoe UI", "Ubuntu", "Cantarell", "Noto Sans", "DejaVu Sans"])).clone()
}

pub fn mono_family(cx: &App) -> SharedString {
    static FOUND: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| pick_font(cx, &["Cascadia Mono", "Consolas", "Ubuntu Mono", "Noto Sans Mono", "DejaVu Sans Mono"])).clone()
}

fn pick_font(cx: &App, wanted: &[&'static str]) -> SharedString {
    let installed = cx.text_system().all_font_names();
    let name = wanted.iter().find(|w| installed.iter().any(|f| f == *w)).copied();
    name.unwrap_or(".SystemUIFont").into()
}

/// Digits that all have the same width.
pub fn tabular() -> FontFeatures {
    static TABULAR: LazyLock<FontFeatures> = LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
    TABULAR.clone()
}

pub fn ui_font(cx: &App, weight: f32) -> Font {
    Font { weight: FontWeight(weight), ..gpui::font(font_family(cx)) }
}

impl Theme {
    /// What fields show while they're empty.
    pub fn placeholder(&self) -> Hsla {
        rgb(0x757575).into()
    }

    pub fn selection(&self) -> Hsla {
        self.primary.alpha(0.3)
    }
}

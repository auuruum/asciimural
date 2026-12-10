//! The tokens from `docs/design.md`: colors, fonts, the accent rule, and
//! the egui style built from them.

use std::sync::Arc;

use asciimural_core::Rgb;
use egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Stroke, Style, TextStyle,
    Visuals, vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x05, 0x05, 0x05);
pub const WELL: Color32 = Color32::from_rgb(0, 0, 0);
pub const SURFACE_1: Color32 = Color32::from_rgb(0x0b, 0x0b, 0x0b);
pub const SURFACE_2: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
pub const SURFACE_3: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
/// Active segment on `SURFACE_2` (Customize).
pub const SELECTED_2: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
/// Active segment on `SURFACE_3` (Settings).
pub const SELECTED_3: Color32 = Color32::from_rgb(0x2e, 0x2e, 0x2e);
pub const PILL_ON: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1c);
pub const HAIRLINE: Color32 = Color32::from_rgb(0x16, 0x16, 0x16);
pub const BORDER: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
pub const GHOST_BG: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 20);
pub const GHOST_BORDER: Color32 = Color32::from_rgba_unmultiplied_const(255, 255, 255, 41);
pub const SWITCH_OFF: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
pub const TEXT: Color32 = Color32::from_rgb(0xed, 0xed, 0xed);
pub const TEXT_HOVER: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
pub const TEXT_2: Color32 = Color32::from_rgb(0xa8, 0xa8, 0xa8);
pub const TEXT_3: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);
pub const TEXT_DISABLED: Color32 = Color32::from_rgb(0x5c, 0x5c, 0x5c);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x05, 0x05, 0x05);
/// Error text (a broken settings file, a failed command).
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0x6b, 0x6b);
/// The accent when nothing is selected.
pub const FALLBACK_ACCENT: Color32 = TEXT;

/// Interface font weights. Each is its own egui family, since egui has
/// no font weights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    SemiBold,
    Bold,
    ExtraBold,
}

const FONTS: [(&str, &[u8]); 7] = [
    (
        "inter-400",
        include_bytes!("../../../assets/fonts/Inter-Regular.ttf"),
    ),
    (
        "inter-500",
        include_bytes!("../../../assets/fonts/Inter-Medium.ttf"),
    ),
    (
        "inter-600",
        include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"),
    ),
    (
        "inter-700",
        include_bytes!("../../../assets/fonts/Inter-Bold.ttf"),
    ),
    (
        "inter-800",
        include_bytes!("../../../assets/fonts/Inter-ExtraBold.ttf"),
    ),
    ("mono-400", asciimural_render_cpu::BUNDLED_FONT),
    (
        "mono-600",
        include_bytes!("../../../assets/fonts/JetBrainsMonoNL-SemiBold.ttf"),
    ),
];

/// Inter at `size` and `weight`.
pub fn inter(size: f32, weight: Weight) -> FontId {
    let name = match weight {
        Weight::Regular => return FontId::new(size, FontFamily::Proportional),
        Weight::Medium => "inter-500",
        Weight::SemiBold => "inter-600",
        Weight::Bold => "inter-700",
        Weight::ExtraBold => "inter-800",
    };
    FontId::new(size, FontFamily::Name(name.into()))
}

/// JetBrains Mono Regular.
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// JetBrains Mono SemiBold (the wordmark).
pub fn mono_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("mono-600".into()))
}

/// Loads the bundled fonts and sets the style from the tokens. System
/// fonts are never used.
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    for (name, bytes) in FONTS {
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
        let family = match name {
            "inter-400" => FontFamily::Proportional,
            "mono-400" => FontFamily::Monospace,
            other => FontFamily::Name(other.into()),
        };
        fonts.families.insert(family, vec![name.into()]);
    }
    // Inter has no box-drawing or block glyphs; fall back to the mono font.
    for (family, list) in fonts.families.iter_mut() {
        if *family != FontFamily::Monospace {
            list.push("mono-400".into());
        }
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| apply(style, FALLBACK_ACCENT));
}

/// Pushes the accent into the style; called every frame.
pub fn set_accent(ctx: &Context, accent: Color32) {
    if ctx.style_of(egui::Theme::Dark).visuals.selection.bg_fill != accent {
        ctx.style_mut_of(egui::Theme::Dark, |style| apply(style, accent));
    }
}

fn apply(style: &mut Style, accent: Color32) {
    style.text_styles = [
        (TextStyle::Heading, inter(18.0, Weight::Bold)),
        (TextStyle::Body, inter(14.0, Weight::Regular)),
        (TextStyle::Button, inter(14.0, Weight::Medium)),
        (TextStyle::Small, inter(13.0, Weight::Regular)),
        (TextStyle::Monospace, mono(12.0)),
    ]
    .into();
    style.spacing.item_spacing = vec2(0.0, 0.0);
    style.spacing.button_padding = vec2(14.0, 7.0);
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating = true;
    style.animation_time = 0.1;

    let v: &mut Visuals = &mut style.visuals;
    *v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE_1;
    v.window_stroke = Stroke::new(1.0, HAIRLINE);
    v.window_shadow = egui::epaint::Shadow::NONE;
    v.popup_shadow = egui::epaint::Shadow::NONE;
    v.window_corner_radius = 10.into();
    v.menu_corner_radius = 8.into();
    v.extreme_bg_color = WELL;
    v.faint_bg_color = SURFACE_1;
    v.override_text_color = None;
    v.hyperlink_color = TEXT;
    v.selection.bg_fill = accent;
    v.selection.stroke = Stroke::new(2.0, ON_ACCENT);
    v.text_cursor.stroke = Stroke::new(2.0, TEXT);
    v.slider_trailing_fill = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v.button_frame = true;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE_1;
    w.noninteractive.weak_bg_fill = SURFACE_1;
    w.noninteractive.bg_stroke = Stroke::new(1.0, HAIRLINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.noninteractive.corner_radius = 8.into();
    for (wv, fill) in [
        (&mut w.inactive, SURFACE_3),
        (&mut w.hovered, SELECTED_2),
        (&mut w.active, SELECTED_3),
        (&mut w.open, SELECTED_3),
    ] {
        wv.bg_fill = fill;
        wv.weak_bg_fill = fill;
        wv.bg_stroke = Stroke::new(1.0, BORDER);
        wv.fg_stroke = Stroke::new(1.0, TEXT);
        wv.corner_radius = 8.into();
        wv.expansion = 0.0;
    }
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT_2);
}

pub fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

/// The accent for a wallpaper whose declared (or dominant) color is `c`:
/// lightened in OKLCH until it reaches 4.5:1 against `BG`.
pub fn accent(c: Rgb) -> Color32 {
    let bg = luminance(BG);
    let ok = |c: Color32| contrast(luminance(c), bg) >= 4.5;
    let start = color(c);
    if ok(start) {
        return start;
    }
    let (l, a, b) = oklab(start);
    let (chroma, hue) = ((a * a + b * b).sqrt(), b.atan2(a));
    let mut lightness = l;
    while lightness < 1.0 {
        lightness = (lightness + 0.01).min(1.0);
        let c = from_oklab(lightness, chroma * hue.cos(), chroma * hue.sin());
        if ok(c) {
            return c;
        }
    }
    TEXT
}

fn linear(u: u8) -> f32 {
    let c = f32::from(u) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn gamma(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

/// WCAG relative luminance.
pub fn luminance(c: Color32) -> f32 {
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

pub fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn oklab(c: Color32) -> (f32, f32, f32) {
    let (r, g, b) = (linear(c.r()), linear(c.g()), linear(c.b()));
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    (
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    )
}

fn from_oklab(l: f32, a: f32, b: f32) -> Color32 {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    Color32::from_rgb(
        gamma(4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_),
        gamma(-1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_),
        gamma(-0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bright_accents_are_kept() {
        let c = Rgb::new(0xff, 0x9d, 0x4d);
        assert_eq!(accent(c), color(c));
    }

    #[test]
    fn dark_accents_are_lightened_until_they_pass() {
        for c in [Rgb::new(0x20, 0x10, 0x80), Rgb::new(0x30, 0, 0), Rgb::BLACK] {
            let a = accent(c);
            assert!(contrast(luminance(a), luminance(BG)) >= 4.5, "{c} -> {a:?}");
        }
        // The hue survives: a dark blue stays blue.
        let a = accent(Rgb::new(0x10, 0x20, 0x90));
        assert!(a.b() > a.r() && a.b() > a.g(), "{a:?}");
    }

    #[test]
    fn oklab_round_trips() {
        for c in [TEXT, ON_ACCENT, Color32::from_rgb(0x8d, 0xc5, 0xff)] {
            let (l, a, b) = oklab(c);
            assert_eq!(from_oklab(l, a, b), c);
        }
    }
}

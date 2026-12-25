//! Colours and fonts. The window is black with blue details.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak,
    Margin, Stroke, TextStyle, Theme, ThemePreference, vec2,
};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const BLACK: Color32 = Color32::BLACK;
/// Controls at rest, under the mouse and pressed.
pub const FIELD: Color32 = rgb(0x1C1C1C);
pub const HOVER: Color32 = rgb(0x303030);
pub const DOWN: Color32 = rgb(0x141414);
/// An open track, and the controls on it.
pub const BAND: Color32 = rgb(0x0E0E0E);
const BAND_FIELD: Color32 = rgb(0x242424);
const BAND_HOVER: Color32 = rgb(0x383838);
/// The part of a slider that is not filled.
pub const RAIL: Color32 = rgb(0x5C5C5C);
/// The empty part of a sound meter or a progress bar.
pub const WELL: Color32 = rgb(0x2E2E2E);
/// Between two settings.
pub const LINE: Color32 = rgb(0x1F1F1F);
/// Between the page and what stays in place around it.
pub const EDGE: Color32 = rgb(0x2A2A2A);
/// Around lists and text fields.
pub const STROKE: Color32 = rgb(0x444444);
/// Around a switch that is off.
pub const OUTLINE: Color32 = rgb(0x8A8A8A);
pub const TEXT: Color32 = rgb(0xF2F2F2);
/// Choices that are not taken.
pub const SOFT: Color32 = rgb(0xC8C8C8);
pub const DIM: Color32 = rgb(0xA6A6A6);
/// Fills that carry white text.
pub const BLUE: Color32 = rgb(0x0068B5);
pub const BLUE_HOVER: Color32 = rgb(0x0054AE);
pub const BLUE_DOWN: Color32 = rgb(0x00438B);
/// Thin details: where you are, and what is live or focused.
pub const ACCENT: Color32 = rgb(0x00A3F6);
pub const BRIGHT: Color32 = rgb(0x00C7FD);
pub const WARN: Color32 = rgb(0xF2B13C);
pub const BAD: Color32 = rgb(0xFF5A52);

pub const RADIUS: CornerRadius = CornerRadius::same(4);

const STRONG: &str = "strong";
const DISPLAY: &str = "display";
const DISPLAY_STRONG: &str = "display strong";
const ICONS: &str = "icons";

pub fn text(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(STRONG.into()))
}

/// The variant of the font for large words.
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(DISPLAY.into()))
}

pub fn display_strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(DISPLAY_STRONG.into()))
}

pub fn icon(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS.into()))
}

/// Lets the controls inside of `ui` stand out from an open track.
pub fn on_band(ui: &mut egui::Ui) {
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.bg_fill = BAND_FIELD;
    widgets.hovered.bg_fill = BAND_HOVER;
}

pub fn apply(ctx: &Context) {
    fonts(ctx);
    ctx.set_theme(ThemePreference::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        style.text_styles = [
            (TextStyle::Small, text(14.0)),
            (TextStyle::Body, text(17.0)),
            (TextStyle::Button, text(17.0)),
            (TextStyle::Heading, display_strong(28.0)),
            (TextStyle::Monospace, FontId::monospace(14.0)),
        ]
        .into();
        style.animation_time = 0.12;
        style.spacing.item_spacing = vec2(12.0, 0.0);
        style.spacing.interact_size = vec2(40.0, 40.0);
        style.spacing.menu_margin = Margin::same(4);
        let bar = &mut style.spacing.scroll;
        *bar = egui::style::ScrollStyle::floating();
        (bar.floating_width, bar.bar_width, bar.bar_outer_margin) = (4.0, 8.0, 8.0);
        style.interaction.selectable_labels = false;

        let v = &mut style.visuals;
        v.panel_fill = BLACK;
        v.window_fill = FIELD;
        v.window_stroke = Stroke::new(1.0, STROKE);
        v.window_corner_radius = RADIUS;
        v.menu_corner_radius = RADIUS;
        v.popup_shadow = egui::Shadow::NONE;
        v.extreme_bg_color = FIELD;
        v.weak_text_color = Some(DIM);
        v.disabled_alpha = 0.4;
        v.selection.bg_fill = BLUE;
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.text_cursor.stroke = Stroke::new(1.5, BRIGHT);
        let widgets = &mut v.widgets;
        widgets.noninteractive.fg_stroke.color = TEXT;
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        for (w, fill) in [
            (&mut widgets.inactive, FIELD),
            (&mut widgets.hovered, HOVER),
            (&mut widgets.active, DOWN),
            (&mut widgets.open, HOVER),
        ] {
            w.corner_radius = RADIUS;
            w.fg_stroke = Stroke::new(1.5, TEXT);
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::NONE;
            w.expansion = 0.0;
        }
    });
}

/// The typeface sits low in its line. This puts capitals into the middle.
const LIFT: f32 = -0.1;

/// The variable font of Windows 11, or the older one of Windows 10. The fonts
/// of egui are the fallback for symbols they lack.
fn fonts(ctx: &Context) {
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let read = |name: &str| std::fs::read(format!(r"{windows}\Fonts\{name}")).ok();
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    let mut add = |family: FontFamily, name: &str, data: FontData, rest: &[String]| {
        fonts.font_data.insert(name.into(), Arc::new(data));
        let list = std::iter::once(name.to_string()).chain(rest.iter().cloned()).collect();
        fonts.families.insert(family, list);
    };
    let named = |name: &str| FontFamily::Name(name.into());
    if let Some(file) = read("SegUIVar.ttf") {
        let file: &'static [u8] = file.leak();
        // Weight and optical size. The large variant is narrower and finer.
        for (family, name, weight, size) in [
            (FontFamily::Proportional, "text", 400.0, 12.0),
            (named(STRONG), STRONG, 600.0, 12.0),
            (named(DISPLAY), DISPLAY, 400.0, 36.0),
            (named(DISPLAY_STRONG), DISPLAY_STRONG, 600.0, 36.0),
        ] {
            let coords =
                egui::epaint::text::VariationCoords::new([(b"wght", weight), (b"opsz", size)]);
            let tweak = FontTweak { coords, y_offset_factor: LIFT, ..Default::default() };
            add(family, name, FontData::from_static(file).tweak(tweak), &fallback);
        }
    } else {
        for (families, name, file) in [
            ([FontFamily::Proportional, named(DISPLAY)], "text", "segoeui.ttf"),
            ([named(STRONG), named(DISPLAY_STRONG)], STRONG, "seguisb.ttf"),
        ] {
            let Some(file) = read(file) else { continue };
            for family in families {
                add(family, name, FontData::from_owned(file.clone()), &fallback);
            }
        }
    }
    let symbols = read("SegoeIcons.ttf").or_else(|| read("segmdl2.ttf"));
    if let Some(file) = symbols {
        add(FontFamily::Name(ICONS.into()), ICONS, FontData::from_owned(file), &fallback);
    }
    // Text in a family without a font would show as boxes.
    for name in [STRONG, DISPLAY, DISPLAY_STRONG, ICONS] {
        fonts.families.entry(named(name)).or_insert_with(|| fallback.clone());
    }
    ctx.set_fonts(fonts);
}

//! Colours and type. The blues come from the logo.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke,
    TextStyle, Theme, vec2,
};

pub struct Palette {
    pub back: Color32,
    pub side: Color32,
    /// The chosen page in the navigation.
    pub chosen: Color32,
    pub card: Color32,
    pub well: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    /// Only for what is being recorded right now.
    pub live: Color32,
    pub warn: Color32,
    pub bad: Color32,
}

const DARK: Palette = Palette {
    back: Color32::from_rgb(0x17, 0x19, 0x1e),
    side: Color32::from_rgb(0x11, 0x13, 0x17),
    chosen: Color32::from_rgb(0x2b, 0x2f, 0x38),
    card: Color32::from_rgb(0x1f, 0x22, 0x29),
    well: Color32::from_rgb(0x2b, 0x2f, 0x38),
    line: Color32::from_rgb(0x2e, 0x32, 0x3c),
    text: Color32::from_rgb(0xec, 0xee, 0xf2),
    dim: Color32::from_rgb(0xa0, 0xa7, 0xb4),
    accent: Color32::from_rgb(0x1f, 0x6f, 0xff),
    live: Color32::from_rgb(0x1c, 0xc4, 0xff),
    warn: Color32::from_rgb(0xf2, 0xb5, 0x3a),
    bad: Color32::from_rgb(0xff, 0x6b, 0x6b),
};

const LIGHT: Palette = Palette {
    back: Color32::from_rgb(0xf4, 0xf5, 0xf8),
    side: Color32::from_rgb(0xe9, 0xeb, 0xf0),
    chosen: Color32::from_rgb(0xff, 0xff, 0xff),
    card: Color32::from_rgb(0xff, 0xff, 0xff),
    well: Color32::from_rgb(0xe3, 0xe6, 0xed),
    line: Color32::from_rgb(0xdb, 0xde, 0xe6),
    text: Color32::from_rgb(0x19, 0x1c, 0x22),
    dim: Color32::from_rgb(0x58, 0x5f, 0x6d),
    accent: Color32::from_rgb(0x0b, 0x5c, 0xf5),
    live: Color32::from_rgb(0x00, 0x8f, 0xd3),
    warn: Color32::from_rgb(0x96, 0x5c, 0x00),
    bad: Color32::from_rgb(0xc2, 0x26, 0x26),
};

impl Palette {
    pub fn of(ui: &egui::Ui) -> &'static Self {
        if ui.visuals().dark_mode { &DARK } else { &LIGHT }
    }
}

pub fn apply(ctx: &Context) {
    fonts(ctx);
    ctx.set_theme(egui::ThemePreference::System);
    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |style| {
            let size = |size| FontId::new(size, FontFamily::Proportional);
            style.text_styles = [
                (TextStyle::Small, size(12.5)),
                (TextStyle::Body, size(14.5)),
                (TextStyle::Button, size(14.5)),
                (TextStyle::Heading, size(22.0)),
                (TextStyle::Monospace, FontId::monospace(13.5)),
            ]
            .into();
            style.spacing.item_spacing = vec2(8.0, 8.0);
            style.spacing.button_padding = vec2(12.0, 6.0);
            style.spacing.interact_size = vec2(40.0, 30.0);
            style.spacing.slider_width = 170.0;

            let v = &mut style.visuals;
            v.panel_fill = p.back;
            v.window_fill = p.card;
            v.window_stroke = Stroke::new(1.0, p.line);
            v.extreme_bg_color = p.well;
            v.selection.bg_fill = p.accent;
            v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
            v.slider_trailing_fill = true;
            let widgets = &mut v.widgets;
            widgets.noninteractive.fg_stroke.color = p.text;
            widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
            for w in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
                &mut widgets.open,
            ] {
                w.corner_radius = CornerRadius::same(7);
                w.fg_stroke = Stroke::new(1.5, p.text);
                w.bg_fill = p.well;
                w.weak_bg_fill = p.well;
                w.bg_stroke = Stroke::NONE;
                w.expansion = 0.0;
            }
            // A keyboard user has to see where the focus is.
            for w in [&mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
                w.bg_stroke = Stroke::new(1.0, p.accent);
            }
        });
    }
}

/// The font of Windows, so that the window does not look foreign. The fonts of
/// egui stay behind it for the symbols it lacks.
fn fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    if let Ok(data) = std::fs::read(format!(r"{windows}\Fonts\segoeui.ttf")) {
        fonts.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(data)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    ctx.set_fonts(fonts);
}

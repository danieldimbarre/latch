//! The few controls that egui does not have.

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Pos2, Response,
    RichText, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, epaint::PathStroke, pos2, vec2,
};

use crate::theme::Palette;

/// Room for the control on the right side of a [`row`].
const CONTROL: f32 = 330.0;

pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let p = Palette::of(ui);
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

pub fn heading(ui: &mut Ui, title: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(title).heading());
    ui.add_space(6.0);
}

/// A setting: its name and what it means on the left, the control on the right.
pub fn row(ui: &mut Ui, title: &str, hint: &str, control: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui);
    ui.horizontal(|ui| {
        let text = (ui.available_width() - CONTROL).max(160.0);
        if hint.is_empty() {
            let center = Layout::left_to_right(Align::Center);
            ui.allocate_ui_with_layout(vec2(text, 32.0), center, |ui| {
                ui.set_width(text);
                ui.label(title);
            });
        } else {
            ui.vertical(|ui| {
                ui.set_width(text);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(title);
                ui.label(RichText::new(hint).small().color(p.dim));
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

/// Separates two rows of a card.
pub fn line(ui: &mut Ui) {
    let p = Palette::of(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0, p.line));
}

pub fn note(ui: &mut Ui, color: Color32, text: impl Into<String>) {
    ui.label(RichText::new(text).small().color(color));
}

pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = Palette::of(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(42.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(egui::Role::Switch, enabled, *on, label));
    let at = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    let fill = if *on { p.accent } else { p.well };
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
    focus_ring(ui, &response, rect.expand(2.0), 14);
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, at);
    let knob = if *on { Color32::WHITE } else { p.dim };
    ui.painter().circle_filled(pos2(x, rect.center().y), 8.0, knob);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn focus_ring(ui: &Ui, response: &Response, rect: egui::Rect, radius: u8) {
    if response.has_focus() {
        let stroke = Stroke::new(2.0, Palette::of(ui).live);
        ui.painter().rect_stroke(rect, CornerRadius::same(radius), stroke, StrokeKind::Outside);
    }
}

/// One choice out of a few. The third value of an option says whether it can be
/// chosen.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str, bool)]) {
    let p = Palette::of(ui);
    let font = FontId::proportional(14.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|o| ui.painter().layout_no_wrap(o.1.into(), font.clone(), p.text).size().x + 26.0)
        .collect();
    let size = vec2(widths.iter().sum::<f32>() + 6.0, 32.0);
    let (rect, whole) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(8), p.well);
    let mut x = rect.left() + 3.0;
    for ((option, text, enabled), width) in options.iter().zip(widths) {
        let part = egui::Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(width, 26.0));
        x += width;
        let enabled = *enabled && ui.is_enabled();
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let response = ui.interact(part, whole.id.with(*text), sense);
        if response.clicked() {
            *value = *option;
        }
        let chosen = *value == *option;
        response
            .widget_info(|| WidgetInfo::selected(egui::Role::RadioButton, enabled, chosen, *text));
        if chosen {
            ui.painter().rect_filled(part, CornerRadius::same(6), p.accent);
        }
        focus_ring(ui, &response, part, 6);
        let color = match (chosen, enabled) {
            (true, _) => Color32::WHITE,
            (false, true) if response.hovered() => p.text,
            (false, true) => p.dim,
            (false, false) => p.dim.gamma_multiply(0.45),
        };
        ui.painter().text(part.center(), egui::Align2::CENTER_CENTER, text, font.clone(), color);
        if enabled {
            response.on_hover_cursor(CursorIcon::PointingHand);
        } else {
            response.on_hover_text("Não disponível nesta placa de vídeo");
        }
    }
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let p = Palette::of(ui);
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(p.accent))
        .on_hover_cursor(CursorIcon::PointingHand)
}

/// The buffer as a ring that fills up, like the one in the logo.
pub fn ring(ui: &mut Ui, size: f32, share: f32, active: bool, big: &str, small: &str) {
    let p = Palette::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, format!("{big} {small}")));
    let width = size * 0.075;
    let radius = size / 2.0 - width;
    let center = rect.center();
    ui.painter().circle_stroke(center, radius, Stroke::new(width, p.well));
    let at = |turn: f32| -> Pos2 {
        let angle = (turn - 0.25) * std::f32::consts::TAU;
        center + radius * vec2(angle.cos(), angle.sin())
    };
    let share = share.clamp(0.0, 1.0);
    let steps = (share * 120.0).ceil() as usize;
    if steps > 0 {
        let (from, to) = if active { (p.accent, p.live) } else { (p.dim, p.dim) };
        let turn = |n: usize| share * n as f32 / steps as f32;
        for n in 0..steps {
            let color = from.lerp_to_gamma(to, n as f32 / steps as f32);
            // The overlap hides the seams between the pieces.
            let end = (turn(n + 1) + 0.002).min(share);
            ui.painter()
                .add(Shape::line(vec![at(turn(n)), at(end)], PathStroke::new(width, color)));
        }
        ui.painter().circle_filled(at(0.0), width / 2.0, from);
        ui.painter().circle_filled(at(share), width / 2.0, to);
    }
    let text = |y: f32, text: &str, size: f32, color| {
        let at = center + vec2(0.0, y);
        ui.painter().text(at, egui::Align2::CENTER_CENTER, text, FontId::proportional(size), color);
    };
    text(-size * 0.04, big, size * 0.17, p.text);
    text(size * 0.12, small, 13.0, p.dim);
}

/// Peak level of a track. Sound is judged in decibels, so the bar shows them.
pub fn meter(ui: &mut Ui, width: f32, peak: f32) {
    let p = Palette::of(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(3), p.well);
    let decibels = 20.0 * peak.max(1e-6).log10();
    let share = ((decibels + 60.0) / 60.0).clamp(0.0, 1.0);
    if share > 0.0 {
        let filled = egui::Rect::from_min_size(rect.min, vec2(width * share, 6.0));
        let color = if decibels > -1.0 { p.bad } else { p.live };
        ui.painter().rect_filled(filled, CornerRadius::same(3), color);
    }
}

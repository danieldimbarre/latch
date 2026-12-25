//! The controls. They are painted here instead of taken from egui, so that they
//! share one shape, one size and one way to move.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Galley, Id, Key, Layout,
    Margin, Popup, Pos2, Rect, Response, ScrollArea, Sense, Stroke, StrokeKind, TextEdit,
    TextFormat, Ui, UiBuilder, Vec2, WidgetInfo, epaint::TextShape, pos2, text::LayoutJob, vec2,
};
use std::sync::Arc;

use crate::{
    motion::{CALM, QUICK, follow, follow_bool},
    theme::{
        ACCENT, BLUE, BLUE_DOWN, BLUE_HOVER, BRIGHT, DIM, LINE, OUTLINE, RADIUS, RAIL, SOFT,
        STROKE, TEXT, WARN, WELL, display, display_strong, icon, strong, text,
    },
};

/// Height of a control in its row.
pub const HEIGHT: f32 = 44.0;
/// Space above and below a control in its row.
const PAD: f32 = 10.0;

/// Keys of what egui remembers: the lines of a page, and how far down the page
/// has to reach.
const LINES: &str = "lines";
const REACH: &str = "reach";

/// Symbols of the icon fonts of Windows.
mod symbol {
    pub const DOWN: &str = "\u{E70D}";
    pub const CHECK: &str = "\u{E73E}";
}

/// Adds what every control has: a ring for people who use the keyboard, a hand
/// for the mouse, and scrolling to what has the focus.
fn finish(ui: &Ui, response: Response, rect: Rect, radius: u8) -> Response {
    if response.has_focus() {
        let ring = Stroke::new(2.0, BRIGHT);
        let radius = CornerRadius::same(radius + 2);
        ui.painter().rect_stroke(rect.expand(2.0), radius, ring, StrokeKind::Outside);
    }
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn hover(ui: &Ui, response: &Response) -> f32 {
    follow_bool(ui.ctx(), response.id.with("hover"), response.hovered(), QUICK)
}

/// The colour of a control that lies between rest and hover, or is pressed.
fn fill(ui: &Ui, response: &Response, near: f32) -> Color32 {
    let widgets = &ui.visuals().widgets;
    if response.is_pointer_button_down_on() {
        widgets.active.bg_fill
    } else {
        widgets.inactive.bg_fill.lerp_to_gamma(widgets.hovered.bg_fill, near)
    }
}

fn blue(response: &Response, near: f32) -> Color32 {
    if response.is_pointer_button_down_on() {
        BLUE_DOWN
    } else {
        BLUE.lerp_to_gamma(BLUE_HOVER, near)
    }
}

fn write(ui: &Ui, at: Pos2, align: Align2, words: &str, font: FontId, color: Color32) -> Rect {
    ui.painter().text(at, align, words, font, color)
}

/// `words` in one line, with the middle left out if they are too long. The
/// ends of a path say the most.
pub fn fit(ui: &Ui, words: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let lay = |words: String| ui.painter().layout_no_wrap(words, font.clone(), color);
    let whole = lay(words.into());
    if whole.size().x <= width {
        return whole;
    }
    let chars: Vec<char> = words.chars().collect();
    let cut = |keep: usize| {
        let (head, tail) = (keep / 2, keep - keep / 2);
        let part = |c: &[char]| c.iter().collect::<String>();
        lay(format!("{}…{}", part(&chars[..head]), part(&chars[chars.len() - tail..])))
    };
    let (mut fits, mut wide) = (0, chars.len());
    while wide - fits > 1 {
        let keep = (fits + wide) / 2;
        if cut(keep).size().x <= width { fits = keep } else { wide = keep }
    }
    cut(fits)
}

/// Points down, or up when `open` is 1.
pub fn chevron(ui: &Ui, center: Pos2, open: f32, color: Color32) {
    let galley = ui.painter().layout_no_wrap(symbol::DOWN.into(), icon(12.0), color);
    let shape = TextShape::new(center - galley.size() / 2.0, galley, color);
    let angle = open * std::f32::consts::PI;
    ui.painter().add(shape.with_angle_and_anchor(angle, Align2::CENTER_CENTER));
}

/// Large words, of which the marked ones say what is set.
pub fn sentence(ui: &Ui, parts: &[(&str, bool)]) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    for (words, bold) in parts {
        let (font_id, color) =
            if *bold { (display_strong(40.0), TEXT) } else { (display(40.0), DIM) };
        let format = TextFormat {
            font_id,
            color,
            extra_letter_spacing: -0.4,
            line_height: Some(52.0),
            ..Default::default()
        };
        job.append(words, 0.0, format);
    }
    ui.painter().layout_job(job)
}

/// The sentence that opens a page.
pub fn headline(ui: &mut Ui, parts: &[(&str, bool)]) -> Rect {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    let words: String = parts.iter().map(|p| p.0).collect();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Heading, true, &words));
    ui.painter().galley(rect.min, sentence(ui, parts), TEXT);
    rect
}

/// A line of small words. It keeps its place when there is nothing to say.
pub fn note(ui: &mut Ui, color: Color32, words: &str) -> Rect {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    if words.is_empty() {
        return rect;
    }
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, words));
    write(ui, rect.left_center(), Align2::LEFT_CENTER, words, text(14.0), color)
}

/// Where the controls start and how wide they are.
pub fn half(ui: &Ui) -> f32 {
    (ui.available_width() / 2.0).round()
}

/// The line above a setting. Automatic scrolling stops at one of them.
pub fn line(ui: &Ui, y: f32) {
    ui.painter().hline(ui.max_rect().x_range(), y + 0.5, Stroke::new(1.0, LINE));
    ui.data_mut(|d| d.get_temp_mut_or_default::<Vec<f32>>(Id::unique(LINES)).push(y));
}

/// Marks what waits for the Apply button.
pub fn waiting_dot(ui: &Ui, center: Pos2) {
    ui.painter().circle_filled(center, 3.0, WARN);
}

/// A setting: its name and what it means on the left, the control on the right,
/// both on the same line. All controls start at the same place.
pub struct Row<'a> {
    title: &'a str,
    hint: &'a str,
    color: Color32,
    waits: bool,
}

impl<'a> Row<'a> {
    pub fn new(title: &'a str, hint: &'a str) -> Self {
        Self { title, hint, color: DIM, waits: false }
    }

    /// Whether a change of it waits for the Apply button.
    pub fn waits(self, waits: bool) -> Self {
        Self { waits, ..self }
    }

    /// Whether the hint is a warning.
    pub fn warns(self, warns: bool) -> Self {
        Self { color: if warns { WARN } else { DIM }, ..self }
    }

    fn legend(&self, ui: &mut Ui) -> Rect {
        let width = ui.available_width();
        let measure = width - half(ui) - 24.0;
        let hint = (!self.hint.is_empty())
            .then(|| ui.painter().layout(self.hint.into(), text(14.0), self.color, measure));
        let extra = hint.as_ref().map_or(0.0, |h| (h.size().y - 9.0).round());
        let size = vec2(width, 1.0 + PAD + HEIGHT + PAD + extra);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, self.title));
        line(ui, rect.top());
        let at = pos2(rect.left(), rect.top() + 1.0 + PAD + HEIGHT / 2.0);
        write(ui, at, Align2::LEFT_CENTER, self.title, text(17.0), TEXT);
        if let Some(hint) = hint {
            ui.painter().galley(at + vec2(0.0, 11.0), hint, self.color);
        }
        if self.waits {
            waiting_dot(ui, at - vec2(12.0, -1.0));
        }
        rect
    }

    pub fn show(self, ui: &mut Ui, control: impl FnOnce(&mut Ui)) {
        let left = half(ui);
        let rect = self.legend(ui);
        let min = rect.min + vec2(left, 1.0 + PAD);
        beside(ui, Rect::from_min_max(min, pos2(rect.right(), min.y + HEIGHT)), control);
    }

    /// For a setting that is on or off. The whole row reacts.
    pub fn toggle(self, ui: &mut Ui, on: &mut bool) {
        let left = half(ui);
        let rect = self.legend(ui);
        let at = rect.min + vec2(left, 1.0 + PAD + HEIGHT / 2.0);
        let response = ui.interact(rect, ui.scope_id().with(self.title), Sense::click());
        knob(ui, response, at, on, self.title);
    }
}

/// Shows `content` from left to right in `rect`, which is inside of space that
/// is already taken. The layout around it does not move.
pub fn beside(ui: &mut Ui, rect: Rect, content: impl FnOnce(&mut Ui)) {
    let place = UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center));
    let mut inner = ui.new_child(place);
    inner.spacing_mut().item_spacing.x = 0.0;
    content(&mut inner);
}

/// Like [`Row`] for the controls of an open track: closer, and without lines.
pub fn detail(ui: &mut Ui, indent: f32, title: &str, control: impl FnOnce(&mut Ui)) {
    let left = half(ui);
    let size = vec2(ui.available_width(), HEIGHT + 12.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let at = pos2(rect.left() + indent, rect.top() + HEIGHT / 2.0);
    if !title.is_empty() {
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, title));
        write(ui, at, Align2::LEFT_CENTER, title, text(17.0), TEXT);
    }
    let min = rect.min + vec2(left, 0.0);
    beside(ui, Rect::from_min_max(min, pos2(rect.right(), min.y + HEIGHT)), control);
}

/// A switch in the middle of the left edge of `rect`.
pub fn switch(ui: &Ui, id: Id, rect: Rect, on: &mut bool, label: &str) {
    let response = ui.interact(rect, id, Sense::click());
    knob(ui, response, rect.left_center(), on, label);
}

fn knob(ui: &Ui, mut response: Response, at: Pos2, on: &mut bool, label: &str) {
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(egui::Role::Switch, enabled, *on, label));
    let rect = Rect::from_min_size(at - vec2(0.0, 13.0), vec2(48.0, 26.0));
    let place = follow_bool(ui.ctx(), response.id, *on, QUICK);
    let near = hover(ui, &response);
    let off = Stroke::new(2.0, OUTLINE.lerp_to_gamma(SOFT, near).gamma_multiply(1.0 - place));
    let fill = Color32::TRANSPARENT.lerp_to_gamma(blue(&response, near), place);
    ui.painter().rect(rect, 13, fill, off, StrokeKind::Inside);
    let x = egui::lerp(rect.left() + 13.0..=rect.right() - 13.0, place);
    let color = SOFT.lerp_to_gamma(Color32::WHITE, place);
    ui.painter().circle_filled(pos2(x, rect.center().y), egui::lerp(7.0..=9.0, place), color);
    finish(ui, response, rect, 13);
}

/// One choice out of a few in cells of equal width.
pub fn segments<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    possible: impl Fn(T) -> bool,
) {
    let why = "Esta placa de vídeo não grava nesse formato";
    segments_or(ui, value, options, possible, why);
}

/// [`segments`] for options that something else rules out, as `why` says.
pub fn segments_or<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    possible: impl Fn(T) -> bool,
    why: &str,
) {
    let options: Vec<_> = options.iter().map(|o| (o.0, o.1, "")).collect();
    cells(ui, HEIGHT, value, &options, possible, why);
}

/// The same for the choice that a page is about, with a word on each option.
pub fn tiles<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str, &str)]) {
    cells(ui, 84.0, value, options, |_| true, "");
}

/// The mark slides from the old choice to the new one.
fn cells<T: PartialEq + Copy>(
    ui: &mut Ui,
    height: f32,
    value: &mut T,
    options: &[(T, &str, &str)],
    possible: impl Fn(T) -> bool,
    why: &str,
) {
    let (rect, whole) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let width = rect.width() / options.len() as f32;
    let cell = |i: usize| {
        let x = |i: usize| (rect.left() + width * i as f32).round();
        Rect::from_x_y_ranges(x(i)..=x(i + 1), rect.y_range())
    };
    ui.painter().rect_filled(rect, RADIUS, ui.visuals().widgets.inactive.bg_fill);
    let mut responses = Vec::with_capacity(options.len());
    for (i, (option, name, note)) in options.iter().enumerate() {
        let enabled = possible(*option) && ui.is_enabled();
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let response = ui.interact(cell(i), whole.id.with(*name), sense);
        if response.clicked() {
            *value = *option;
        }
        let chosen = *option == *value;
        response.widget_info(|| {
            let label = if note.is_empty() { name.to_string() } else { format!("{name}: {note}") };
            WidgetInfo::selected(egui::Role::RadioButton, enabled, chosen, label)
        });
        let near = hover(ui, &response);
        if enabled && !chosen && (near > 0.0 || response.is_pointer_button_down_on()) {
            ui.painter().rect_filled(cell(i), RADIUS, fill(ui, &response, near));
        }
        responses.push((response, enabled));
    }
    let chosen = options.iter().position(|o| o.0 == *value);
    let mark = chosen.map(|i| {
        let from = follow(ui.ctx(), whole.id.with("mark"), cell(i).left() - rect.left(), 0.16);
        cell(i).translate(vec2(rect.left() + from - cell(i).left(), 0.0))
    });
    if let Some((mark, i)) = mark.zip(chosen) {
        let near = hover(ui, &responses[i].0);
        ui.painter().rect_filled(mark, RADIUS, blue(&responses[i].0, near));
    }
    for (i, ((_, name, note), (response, enabled))) in options.iter().zip(responses).enumerate() {
        let put = |ui: &Ui, main: Color32, small: Color32, bold: bool| {
            let at = cell(i);
            if note.is_empty() {
                let font = if bold { strong(17.0) } else { text(17.0) };
                write(ui, at.center(), Align2::CENTER_CENTER, name, font, main);
            } else {
                let at = at.left_center() + vec2(20.0, 0.0);
                write(ui, at - vec2(0.0, 9.0), Align2::LEFT_CENTER, name, strong(20.0), main);
                write(ui, at + vec2(0.0, 13.0), Align2::LEFT_CENTER, note, text(14.0), small);
            }
        };
        // Words turn white exactly where the mark covers them.
        let covered = mark.map(|m| m.intersect(cell(i))).filter(|m| m.width() > 0.0);
        if covered.is_none_or(|c| c.width() < cell(i).width() - 0.5) {
            let color = if enabled { SOFT } else { SOFT.gamma_multiply(0.4) };
            put(ui, color, DIM, false);
        }
        if let Some(covered) = covered {
            let mut over = ui.new_child(UiBuilder::new().max_rect(rect));
            over.set_clip_rect(covered.intersect(ui.clip_rect()));
            if chosen != Some(i) {
                // The mark is only passing by.
                over.painter().rect_filled(mark.unwrap_or(covered), RADIUS, BLUE);
            }
            put(&over, Color32::WHITE, Color32::WHITE, true);
        }
        if enabled {
            finish(ui, response, cell(i), 4);
        } else if ui.is_enabled() {
            response.on_hover_text(why);
        }
    }
}

/// How a [`button`] presents itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one thing to do next.
    Primary,
    Normal,
}

/// The width of a normal button.
pub fn button_width(ui: &Ui, words: &str) -> f32 {
    padded(&ui.painter().layout_no_wrap(words.into(), text(17.0), TEXT))
}

fn padded(words: &Galley) -> f32 {
    (words.size().x + 40.0).ceil()
}

pub fn button(ui: &mut Ui, kind: Kind, words: &str) -> Response {
    let font = if kind == Kind::Primary { strong(17.0) } else { text(17.0) };
    let words = ui.painter().layout_no_wrap(words.into(), font, TEXT);
    let height = ui.available_height().min(HEIGHT);
    let size = vec2(padded(&words), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let label = words.text().to_string();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, &label));
    let near = hover(ui, &response);
    let fill =
        if kind == Kind::Primary { blue(&response, near) } else { fill(ui, &response, near) };
    ui.painter().rect_filled(rect, RADIUS, fill);
    if kind == Kind::Primary && near > 0.0 {
        let edge = Stroke::new(1.0, ACCENT.gamma_multiply(near));
        ui.painter().rect_stroke(rect, RADIUS, edge, StrokeKind::Inside);
    }
    let color = if kind == Kind::Primary { Color32::WHITE } else { TEXT };
    let at = rect.center() - words.size() / 2.0;
    ui.painter().galley_with_override_text_color(at, words, color);
    finish(ui, response, rect, 4)
}

/// Words within a line that can be clicked.
pub fn link(ui: &Ui, left_center: Pos2, size: f32, words: &str) -> Response {
    let words = ui.painter().layout_no_wrap(words.into(), text(size), TEXT);
    let rect = Rect::from_min_size(left_center - vec2(0.0, words.size().y / 2.0), words.size());
    let id = ui.scope_id().with(words.text());
    let response = ui.interact(rect.expand2(vec2(6.0, 10.0)), id, Sense::click());
    let label = words.text().to_string();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Link, true, &label));
    let color = OUTLINE.lerp_to_gamma(TEXT, hover(ui, &response));
    ui.painter().galley(rect.min, words, TEXT);
    ui.painter().hline(rect.x_range(), rect.bottom() + 1.0, Stroke::new(1.0, color));
    finish(ui, response, rect.expand2(vec2(4.0, 2.0)), 4)
}

/// What was clicked in a [`field`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    Nothing,
    Main,
    Extra,
}

pub struct Field<'a> {
    /// The name of the setting, for screen readers.
    pub label: &'a str,
    pub value: &'a str,
    /// Shown instead of a value that is empty.
    pub empty: &'a str,
    pub action: &'a str,
    /// A second action, if not empty.
    pub extra: &'a str,
    /// Whether it waits for the user to do something.
    pub active: bool,
}

/// A value and what can be done with it. All of it is one button, except the
/// extra action.
pub fn field(ui: &mut Ui, field: Field) -> Pressed {
    let (rect, whole) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
    let enabled = ui.is_enabled();
    let shown = if field.value.is_empty() { field.empty } else { field.value };
    whole.widget_info(|| {
        WidgetInfo::labeled(egui::Role::Button, enabled, format!("{}: {shown}", field.label))
    });
    let near = hover(ui, &whole);
    ui.painter().rect_filled(rect, RADIUS, fill(ui, &whole, near));
    let mut right = rect.right() - 16.0;
    let mut pressed = Pressed::Nothing;
    if !field.action.is_empty() {
        let color = DIM.lerp_to_gamma(TEXT, near);
        let at = pos2(right, rect.center().y);
        right = write(ui, at, Align2::RIGHT_CENTER, field.action, text(17.0), color).left() - 20.0;
    }
    let mut second = None;
    if !field.extra.is_empty() {
        let words = ui.painter().layout_no_wrap(field.extra.into(), text(17.0), DIM);
        let min = pos2(right - words.size().x, rect.top());
        let area = Rect::from_min_max(min, pos2(right, rect.bottom())).expand2(vec2(10.0, 0.0));
        let response = ui.interact(area, whole.id.with("extra"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, field.extra));
        let color = DIM.lerp_to_gamma(TEXT, hover(ui, &response));
        let at = pos2(min.x, rect.center().y - words.size().y / 2.0);
        ui.painter().galley_with_override_text_color(at, words, color);
        right = min.x - 20.0;
        second = Some((response, area));
    }
    let color = if field.value.is_empty() { DIM } else { TEXT };
    let words = fit(ui, shown, text(17.0), color, right - rect.left() - 16.0);
    let at = pos2(rect.left() + 16.0, rect.center().y - words.size().y / 2.0);
    ui.painter().galley(at, words, color);
    if field.active {
        let ring = Stroke::new(2.0, BRIGHT);
        ui.painter().rect_stroke(rect, RADIUS, ring, StrokeKind::Outside);
    }
    if whole.clicked() {
        pressed = Pressed::Main;
    }
    if !field.active {
        finish(ui, whole, rect, 4);
    }
    if let Some((response, area)) = second {
        if response.clicked() {
            pressed = Pressed::Extra;
        }
        finish(ui, response, area.shrink2(vec2(2.0, 6.0)), 4);
    }
    pressed
}

/// A list that opens. Returns the item that was chosen.
pub fn list(ui: &mut Ui, label: &str, shown: &str, items: &[(String, bool)]) -> Option<usize> {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        WidgetInfo::labeled(egui::Role::ComboBox, enabled, format!("{label}: {shown}"))
    });
    let near = hover(ui, &response);
    ui.painter().rect_filled(rect, RADIUS, fill(ui, &response, near));
    let words = fit(ui, shown, text(17.0), TEXT, rect.width() - 64.0);
    let at = pos2(rect.left() + 16.0, rect.center().y - words.size().y / 2.0);
    ui.painter().galley(at, words, TEXT);
    let popup = Popup::menu(&response).gap(4.0).width(rect.width());
    let turn = follow_bool(ui.ctx(), response.id.with("open"), popup.is_open(), QUICK);
    let color = DIM.lerp_to_gamma(TEXT, near);
    chevron(ui, pos2(rect.right() - 22.0, rect.center().y), turn, color);
    let mut chosen = None;
    popup.show(|ui| {
        // The frame of the menu takes five pixels on each side.
        ui.set_width(rect.width() - 10.0);
        ScrollArea::vertical().max_height(HEIGHT * 6.5).show(ui, |ui| {
            for (i, (words, current)) in items.iter().enumerate() {
                if item(ui, words, *current).clicked() {
                    chosen = Some(i);
                }
            }
        });
    });
    finish(ui, response, rect, 4);
    chosen
}

fn item(ui: &mut Ui, words: &str, current: bool) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
    response.widget_info(|| WidgetInfo::selected(egui::Role::ListBoxOption, true, current, words));
    let marked = hover(ui, &response).max(response.has_focus() as u8 as f32);
    let fill = Color32::TRANSPARENT.lerp_to_gamma(Color32::from_gray(0x33), marked);
    ui.painter().rect_filled(rect, RADIUS, fill);
    let galley = fit(ui, words, text(17.0), TEXT, rect.width() - 52.0);
    let at = pos2(rect.left() + 11.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, TEXT);
    if current {
        let at = pos2(rect.right() - 18.0, rect.center().y);
        write(ui, at, Align2::CENTER_CENTER, symbol::CHECK, icon(14.0), TEXT);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A line of text to edit.
pub fn input(ui: &mut Ui, value: &mut String, label: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    ui.painter().rect_filled(rect, RADIUS, ui.visuals().widgets.inactive.bg_fill);
    let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
    let edit = TextEdit::singleline(value)
        .font(text(17.0))
        .frame(Frame::NONE.inner_margin(Margin::symmetric(16, 0)))
        .align(Align2::LEFT_CENTER)
        .min_size(rect.size())
        .desired_width(rect.width())
        .char_limit(40);
    let response = inner.add(edit);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::TextInput, enabled, label));
    let stroke = if response.has_focus() {
        Stroke::new(2.0, BRIGHT)
    } else {
        Stroke::new(1.0, STROKE.lerp_to_gamma(OUTLINE, hover(ui, &response)))
    };
    ui.painter().rect_stroke(rect, RADIUS, stroke, StrokeKind::Inside);
}

pub struct Slider<'a> {
    pub label: &'a str,
    /// What screen readers announce.
    pub value: f64,
    /// 0..=1.
    pub place: f32,
    pub width: f32,
    pub handle: Vec2,
    /// Places that are marked, 0..=1.
    pub ticks: &'a [f32],
}

/// How a slider was moved.
#[derive(Clone, Copy, PartialEq)]
pub enum Moved {
    To(f32),
    /// With the arrow keys.
    Step(bool),
}

pub fn slider(ui: &mut Ui, slider: Slider) -> Option<Moved> {
    let size = vec2(slider.width, 40.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let mut moved = response
        .interact_pointer_pos()
        .map(|p| Moved::To(egui::remap_clamp(p.x, rect.x_range(), 0.0..=1.0)));
    if response.has_focus() {
        // Keep the arrows here instead of moving the focus.
        ui.memory_mut(|m| {
            let filter = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
            m.set_focus_lock_filter(response.id, filter);
        });
        for (key, up) in [(Key::ArrowRight, true), (Key::ArrowLeft, false)] {
            if ui.input(|i| i.key_pressed(key)) {
                moved = Some(Moved::Step(up));
            }
        }
    }
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::slider(enabled, slider.value, slider.label));
    // Quick enough to stick to the mouse, and still no jumps between values.
    let place = follow(ui.ctx(), response.id, slider.place, 0.08);
    let (x, y) = (egui::lerp(rect.x_range(), place), rect.center().y);
    let bar = |to: f32, thick: f32| {
        Rect::from_x_y_ranges(rect.left()..=to, y - thick / 2.0..=y + thick / 2.0)
    };
    ui.painter().rect_filled(bar(rect.right(), 4.0), 2, RAIL);
    for tick in slider.ticks {
        let center = pos2(egui::lerp(rect.x_range().shrink(1.0), *tick), y);
        ui.painter().rect_filled(Rect::from_center_size(center, vec2(2.0, 14.0)), 1, RAIL);
    }
    let held = response.is_pointer_button_down_on() || response.dragged();
    ui.painter().rect_filled(bar(x, 8.0), RADIUS, if held { BLUE_HOVER } else { BLUE });
    let near = follow_bool(ui.ctx(), response.id.with("held"), response.hovered() || held, QUICK);
    let handle = slider.handle + vec2(2.0 * near, 0.0);
    let handle = Rect::from_center_size(pos2(x, y), handle);
    ui.painter().rect_filled(handle, RADIUS, TEXT.lerp_to_gamma(Color32::WHITE, near));
    finish(ui, response, handle, 4);
    moved
}

/// A slider that rests on `stops`, with its value in words beside it. A value
/// between two stops is shown where it belongs and stays until it is moved.
pub fn amount(
    ui: &mut Ui,
    label: &str,
    value: &mut u32,
    stops: &[u32],
    words: &str,
    read: impl FnOnce(&str) -> Option<u32>,
) {
    let last = stops.len() - 1;
    let above = stops.iter().position(|s| s >= value).unwrap_or(last);
    let mut place = above as f32;
    if above > 0 && stops[above] > *value {
        let (low, high) = (stops[above - 1], stops[above]);
        place -= (high - *value) as f32 / (high - low) as f32;
    }
    let width = ui.available_width() - 116.0;
    let moved = slider(
        ui,
        Slider {
            label,
            value: *value as f64,
            place: place / last as f32,
            width,
            handle: vec2(10.0, 24.0),
            ticks: &[],
        },
    );
    let index = match moved {
        Some(Moved::To(to)) => Some((to * last as f32).round() as usize),
        Some(Moved::Step(true)) => Some((place.floor() as usize + 1).min(last)),
        Some(Moved::Step(false)) => Some((place.ceil() as usize).saturating_sub(1)),
        None => None,
    };
    if let Some(index) = index {
        *value = stops[index];
    }
    let (rect, _) = ui.allocate_exact_size(vec2(116.0, HEIGHT), Sense::hover());
    let id = ui.scope_id().with("typed");
    if let Some(text) = typed(ui, id, rect.with_min_x(rect.left() + 20.0), Look::Box, words, label)
        && let Some(new) = read(&text)
    {
        *value = new;
    }
}

/// How words that can be [`typed`] look before they are clicked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Part of a [`sentence`], underlined.
    Large,
    /// In a frame of its own.
    Box,
    /// Without a frame until the mouse is over it.
    Plain,
}

/// Words that turn into an editor when they are clicked. Returns what was
/// typed, after Enter or a click elsewhere. Escape keeps the old value.
pub fn typed(
    ui: &mut Ui,
    id: Id,
    rect: Rect,
    look: Look,
    shown: &str,
    label: &str,
) -> Option<String> {
    let large = look == Look::Large;
    let font = if large { display_strong(40.0) } else { text(17.0) };
    let align = if large { Align2::LEFT_CENTER } else { Align2::CENTER_CENTER };
    let painter = ui.painter().clone();
    let underline = |color: Color32| {
        let y = rect.bottom() + 1.0;
        painter.hline(rect.x_range(), y, Stroke::new(2.0, color));
    };
    let Some(mut words) = ui.data(|d| d.get_temp::<String>(id)) else {
        let response = ui.interact(rect, id.with("button"), Sense::click());
        response.widget_info(|| {
            WidgetInfo::labeled(egui::Role::Button, true, format!("{label}: {shown}"))
        });
        let near = hover(ui, &response);
        match look {
            Look::Large => underline(RAIL.lerp_to_gamma(ACCENT, near)),
            Look::Box | Look::Plain => {
                let rest = if look == Look::Box { RAIL } else { Color32::TRANSPARENT };
                let fill = Color32::TRANSPARENT.lerp_to_gamma(fill(ui, &response, 1.0), near);
                let edge = Stroke::new(1.0, rest.lerp_to_gamma(OUTLINE, near));
                ui.painter().rect(rect, RADIUS, fill, edge, StrokeKind::Inside);
            }
        }
        if large {
            ui.painter().galley(rect.min, sentence(ui, &[(shown, true)]), TEXT);
        } else {
            write(ui, rect.center(), align, shown, font, TEXT);
        }
        if response.clicked() {
            ui.data_mut(|d| d.insert_temp(id, shown.to_string()));
        }
        finish(ui, response.on_hover_text("Clique para digitar"), rect, 4);
        return None;
    };
    let edit = id.with("edit");
    let fresh = TextEdit::load_state(ui.ctx(), edit).is_none();
    let all = egui::text::CCursorRange::two(
        egui::text::CCursor::new(0),
        egui::text::CCursor::new(words.chars().count()),
    );
    let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
    let editor = TextEdit::singleline(&mut words)
        .id(edit)
        .font(font)
        .frame(Frame::NONE.inner_margin(Margin::symmetric(if large { 0 } else { 8 }, 0)))
        .align(align)
        .min_size(rect.size())
        .desired_width(rect.width())
        .char_limit(16);
    let mut output = editor.show(&mut inner);
    if fresh {
        output.response.request_focus();
        output.state.cursor.set_char_range(Some(all));
        output.state.store(ui.ctx(), edit);
    }
    if large {
        underline(BRIGHT);
    } else {
        ui.painter().rect_stroke(rect, RADIUS, Stroke::new(2.0, BRIGHT), StrokeKind::Inside);
    }
    if output.response.lost_focus() {
        ui.data_mut(|d| {
            d.remove::<String>(id);
            d.remove::<egui::widgets::text_edit::TextEditState>(edit);
        });
        return (!ui.input(|i| i.key_pressed(Key::Escape))).then_some(words);
    }
    ui.data_mut(|d| d.insert_temp(id, words));
    None
}

/// More settings behind a row that says what they are about.
pub fn fold(ui: &mut Ui, about: &str, content: impl FnOnce(&mut Ui)) {
    let id = ui.scope_id().with(about);
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let left = half(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 65.0), Sense::hover());
    let response = ui.interact(rect, id.with("row"), Sense::click());
    if response.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    response.widget_info(|| {
        WidgetInfo::selected(egui::Role::DisclosureTriangle, true, open, "Avançado")
    });
    line(ui, rect.top());
    let near = hover(ui, &response);
    let turn = follow_bool(ui.ctx(), id, open, CALM);
    let middle = rect.top() + 33.0;
    let at = pos2(rect.left(), middle);
    let words = write(ui, at, Align2::LEFT_CENTER, "Avançado", text(17.0), TEXT);
    let arrow = pos2(words.right() + 16.0, middle + 1.0);
    chevron(ui, arrow, turn, DIM.lerp_to_gamma(TEXT, near));
    let color = DIM.gamma_multiply(1.0 - turn);
    let at = pos2(rect.left() + left, middle);
    write(ui, at, Align2::LEFT_CENTER, about, text(14.0), color);
    let ring = Rect::from_x_y_ranges(words.left() - 8.0..=arrow.x + 14.0, rect.y_range());
    finish(ui, response, ring.shrink2(vec2(0.0, 14.0)), 4);
    unroll(ui, id, turn, open, rect.top(), content);
}

/// Forgets the lines of the last frame. Belongs in front of a page.
pub fn begin_page(ui: &Ui) {
    ui.data_mut(|d| {
        d.remove::<Vec<f32>>(Id::unique(LINES));
        d.remove::<f32>(Id::unique(REACH));
    });
}

/// Leaves room below a page. An open section may need more room, so that the
/// page can scroll until it starts with a whole row.
pub fn end_page(ui: &mut Ui) {
    let reach = ui.data(|d| d.get_temp::<f32>(Id::unique(REACH))).unwrap_or(0.0);
    ui.add_space((reach - ui.cursor().top()).max(28.0));
}

/// Shows the upper part of `content`: `share` of its height, 0..=1. What opens
/// below `head` is scrolled into view, and the page then starts with a whole
/// row.
pub fn unroll(
    ui: &mut Ui,
    id: Id,
    share: f32,
    open: bool,
    head: f32,
    content: impl FnOnce(&mut Ui),
) {
    if share <= 0.0 {
        return;
    }
    let known = ui.data(|d| d.get_temp::<f32>(id.with("height"))).unwrap_or(0.0);
    let top = ui.cursor().min;
    let width = ui.available_width();
    let full = Rect::from_min_size(top, vec2(width, f32::INFINITY));
    let mut inner = ui.new_child(UiBuilder::new().max_rect(full).layout(*ui.layout()));
    if share < 1.0 {
        let seen = Rect::from_min_size(top, vec2(width, known * share));
        // Rings around controls reach over the edge at the sides.
        inner.set_clip_rect(ui.clip_rect().intersect(seen.expand2(vec2(20.0, 0.0))));
        inner.set_opacity(share);
    }
    content(&mut inner);
    let height = inner.min_rect().height();
    ui.data_mut(|d| d.insert_temp(id.with("height"), height));
    ui.allocate_space(vec2(width, height * share));
    let view = ui.clip_rect();
    // Where the page has to start to show the end of what is open.
    let least = top.y + height + 8.0 - view.height();
    if open && share < 1.0 && least > view.top() {
        let lines = ui.data(|d| d.get_temp::<Vec<f32>>(Id::unique(LINES))).unwrap_or_default();
        let start = lines.into_iter().find(|y| *y >= least).unwrap_or(head).min(head);
        let page = Rect::from_min_size(pos2(top.x, start), vec2(width, view.height()));
        ui.scroll_to_rect(page, Some(Align::Min));
        ui.data_mut(|d| d.insert_temp(id.with("start"), start - head));
    }
    let start = ui.data(|d| d.get_temp::<f32>(id.with("start")));
    if let Some(start) = start.filter(|_| open) {
        let reach = head + start + view.height();
        ui.data_mut(|d| {
            let known = d.get_temp_mut_or_default::<f32>(Id::unique(REACH));
            *known = known.max(reach);
        });
    } else {
        ui.data_mut(|d| d.remove::<f32>(id.with("start")));
    }
    if known != height {
        ui.ctx().request_repaint();
    }
}

/// How loud a track is. The line is in decibels, because they match how loud a
/// sound seems. It rises and falls smoothly.
pub fn meter(ui: &Ui, id: Id, rect: Rect, peak: f32) {
    let decibels = 20.0 * peak.max(1e-6).log10();
    let share = ((decibels + 60.0) / 60.0).clamp(0.0, 1.0);
    let shown = follow(ui.ctx(), id.with("level"), share, 0.35);
    ui.painter().rect_filled(rect, 1, WELL);
    if shown > 0.0 {
        let filled = Rect::from_min_size(rect.min, vec2(rect.width() * shown, rect.height()));
        ui.painter().rect_filled(filled, 1, BRIGHT);
    }
}

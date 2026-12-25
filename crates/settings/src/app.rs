//! State of the window and what is around the pages.

use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, CentralPanel, Color32, Context, CornerRadius, Frame, Layout, Panel, Rect,
    ScrollArea, Sense, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use latch_core::{
    config::Config,
    ipc::{Request, State, Status},
};

use crate::{
    bench::Bench,
    chrome,
    client::{Client, Event},
    folder,
    motion::{CALM, QUICK, appear, follow, follow_bool},
    pages::{self, Page, clock, spaced},
    theme::{
        self, ACCENT, BAD, BLACK, BRIGHT, DIM, EDGE, OUTLINE, TEXT, WARN, display_strong, strong,
        text,
    },
    widgets::{HEIGHT, Kind, button, headline, link, note, waiting_dot},
};

/// Time between two questions about the live status.
const REFRESH: Duration = Duration::from_millis(500);
/// The same while sound levels are on screen.
const REFRESH_LEVELS: Duration = Duration::from_millis(80);

/// Width of everything in the window. Longer lines are hard to follow.
const COLUMN: f32 = 840.0;
/// Height of the tabs and of the bar at the bottom.
const BAR: f32 = 64.0;

/// Which path a folder dialog is open for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Clips,
    Buffer,
}

pub enum Link {
    Connecting,
    /// With `other`, a daemon of another version of Latch runs.
    Offline {
        other: bool,
    },
    Online(Box<State>),
}

pub struct App {
    client: Client,
    pub link: Link,
    /// What the controls edit. Changes that need no new recording reach the
    /// daemon at once, the others wait for the Apply button.
    pub draft: Config,
    pub page: Page,
    /// The hotkey that waits for a key press.
    pub capturing: Option<usize>,
    /// The track whose details are open.
    pub track: Option<usize>,
    /// When the quit button was clicked for the first time.
    pub quit_asked: Option<Instant>,
    pub picking: Option<(Folder, Receiver<PathBuf>)>,
    /// The test of this PC, or what it found.
    pub bench: Option<Bench>,
    message: Option<String>,
    applying: bool,
    asked: Instant,
    waiting: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        theme::apply(&cc.egui_ctx);
        chrome::blacken(cc, [0x2a, 0x2a, 0x2a]);
        Self {
            client: Client::new(cc.egui_ctx.clone()),
            link: Link::Connecting,
            draft: Config::default(),
            page: Page::Replay,
            capturing: None,
            track: None,
            quit_asked: None,
            picking: None,
            bench: None,
            message: None,
            applying: false,
            asked: Instant::now(),
            waiting: false,
        }
    }

    pub fn send(&self, request: Request) {
        self.client.send(request);
    }

    /// Uses `config` at once, also if that starts a new recording.
    pub fn apply(&mut self, config: Config) {
        self.applying = true;
        self.message = None;
        self.client.send(Request::SetConfig(Box::new(config)));
    }

    pub fn applying(&self) -> bool {
        self.applying
    }

    pub fn pick(&mut self, ctx: &Context, target: Folder) {
        if self.picking.is_none() {
            self.picking = Some((target, folder::pick(ctx.clone())));
        }
    }

    fn receive(&mut self) {
        while let Some(event) = self.client.poll() {
            match event {
                Event::State(state) => {
                    // Keeps edits that are not applied yet, unless the daemon
                    // was offline.
                    let untouched = match &self.link {
                        Link::Online(old) => self.applying || *old.config == self.draft,
                        _ => true,
                    };
                    if untouched {
                        self.draft = (*state.config).clone();
                    }
                    self.applying = false;
                    // A daemon that is new does not answer old questions.
                    self.waiting = false;
                    self.link = Link::Online(state);
                }
                Event::Status(status) => {
                    self.waiting = false;
                    if let Link::Online(state) = &mut self.link {
                        state.status = status;
                    }
                }
                Event::Done => self.message = None,
                Event::Failed(e) => {
                    self.applying = false;
                    self.waiting = false;
                    self.message = Some(e);
                    // Shows what is really in use again.
                    self.client.send(Request::GetState);
                }
                Event::Offline { other } => {
                    self.applying = false;
                    self.waiting = false;
                    self.link = Link::Offline { other };
                }
            }
        }
        if let Some((target, receiver)) = &self.picking {
            match receiver.try_recv() {
                Ok(path) => {
                    match target {
                        Folder::Clips => self.draft.save.dir = path,
                        Folder::Buffer => self.draft.buffer.dir = path,
                    }
                    self.picking = None;
                }
                Err(TryRecvError::Disconnected) => self.picking = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    /// Sends what can change without a new recording, once the user has let go
    /// of the mouse and left the text field.
    fn sync(&mut self, ctx: &Context) {
        let Link::Online(state) = &mut self.link else { return };
        if self.applying || ctx.input(|i| i.pointer.any_down()) || ctx.text_edit_focused() {
            return;
        }
        let config = state.config.harmless(&self.draft);
        if config != *state.config {
            self.client.send(Request::SetConfig(Box::new(config.clone())));
            *state.config = config;
        }
    }

    fn tabs(&mut self, ui: &mut Ui) {
        let origin = ui.cursor().min;
        let mut mark = Rect::NOTHING;
        ui.spacing_mut().item_spacing.x = 40.0;
        ui.horizontal(|ui| {
            for page in Page::ALL {
                let words = page.title();
                let words = ui.painter().layout_no_wrap(words.into(), display_strong(22.0), TEXT);
                let size = vec2(words.size().x, BAR);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                if response.clicked() {
                    self.page = page;
                    self.capturing = None;
                }
                let chosen = self.page == page;
                response.widget_info(|| {
                    WidgetInfo::selected(egui::Role::Tab, true, chosen, page.title())
                });
                let bright = chosen || response.hovered();
                let bright = follow_bool(ui.ctx(), response.id, bright, QUICK);
                let color = DIM.lerp_to_gamma(TEXT, bright);
                let at = rect.center() - words.size() / 2.0;
                ui.painter().galley_with_override_text_color(at, words, color);
                if let Link::Online(state) = &self.link
                    && page.waits(&state.config, &self.draft)
                {
                    waiting_dot(ui, pos2(rect.right() + 11.0, rect.center().y + 1.0));
                }
                if chosen {
                    mark = rect;
                }
                if response.has_focus() {
                    let ring = egui::Stroke::new(2.0, BRIGHT);
                    let rect = rect.expand2(vec2(8.0, -12.0));
                    let kind = egui::StrokeKind::Outside;
                    ui.painter().rect_stroke(rect, CornerRadius::same(6), ring, kind);
                }
                response.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
        });
        let id = ui.scope_id().with("mark");
        let left = follow(ui.ctx(), id.with("left"), mark.left() - origin.x, CALM);
        let width = follow(ui.ctx(), id.with("width"), mark.width(), CALM);
        let mark =
            Rect::from_min_size(pos2(origin.x + left, mark.bottom() - 12.0), vec2(width, 3.0));
        ui.painter().rect_filled(mark, CornerRadius::ZERO, ACCENT);
    }

    /// The bar at the bottom: what happens now or, if changes wait, the button
    /// that applies them. Nothing else to click is ever at the place of that
    /// button, so that a late click cannot hit it and erase the replay.
    fn bar(&mut self, ui: &mut Ui) {
        let Link::Online(state) = &self.link else { return };
        let (status, config) = (state.status.clone(), state.config.clone());
        let total = config.buffer.seconds.max(1);
        let kept = status.buffered_seconds.min(total);
        let pending = config.restarts_recording(&self.draft);
        let (id, ctx) = (ui.scope_id(), ui.ctx().clone());

        // How full the replay is, over the whole width of the window.
        let area = ui.max_rect();
        ui.painter().hline(area.x_range(), area.top() + 0.5, egui::Stroke::new(1.0, EDGE));
        let share = if pending { 1.0 } else { kept as f32 / total as f32 };
        let share = follow(&ctx, id.with("kept"), share, CALM);
        let warm = follow_bool(&ctx, id.with("warm"), pending, CALM);
        let live = follow_bool(&ctx, id.with("live"), status.recording, CALM);
        let color = OUTLINE.lerp_to_gamma(ACCENT, live).lerp_to_gamma(WARN, warm);
        let filled = Rect::from_min_size(area.min, vec2(area.width() * share, 2.0));
        ui.painter().rect_filled(filled, 0, color);

        let failed = self.message.clone().or(status.error.clone()).map(|e| sentence_case(&e));
        column(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            let middle = rect.center().y + 1.0;
            let mut right = rect.right();
            // What is said here changes with a short rise.
            let shown = appear(&ctx, id.with(("shown", pending, failed.is_some())), CALM);
            ui.multiply_opacity(shown);
            let down = vec2(0.0, 6.0 * (1.0 - shown));
            if pending {
                let place = Rect::from_min_max(
                    pos2(rect.right() - 260.0, middle - 20.0),
                    pos2(rect.right(), middle + 20.0),
                );
                right = place.left() - 16.0;
                let layout = Layout::right_to_left(Align::Center);
                let place = UiBuilder::new().max_rect(place.translate(down)).layout(layout);
                ui.scope_builder(place, |ui| {
                    ui.add_enabled_ui(!self.applying, |ui| {
                        if button(ui, Kind::Primary, "Aplicar").clicked() {
                            self.apply(self.draft.clone());
                        }
                        if button(ui, Kind::Normal, "Descartar").clicked() {
                            self.draft = (*config).clone();
                            self.track = None;
                            self.message = None;
                        }
                    });
                });
            }
            let left = rect.left() + 20.0;
            let painter = ui.painter().with_clip_rect(Rect::from_min_max(
                pos2(rect.left() - 8.0, rect.top() + 2.0),
                pos2(right, rect.bottom()),
            ));
            let write = |at: egui::Pos2, words: &str, font, color| {
                painter.text(at + down, Align2::LEFT_CENTER, words, font, color)
            };
            let (dot, first, second) = if let Some(cause) = &failed {
                // A second sentence says what helps.
                let parts = cause.split_once(". ");
                match parts.filter(|(_, help)| help.starts_with(char::is_uppercase)) {
                    Some((cause, help)) => (BAD, format!("{cause}."), help.into()),
                    None if pending => {
                        let help = "Aplicar tenta de novo com as mudanças.";
                        (BAD, cause.clone(), help.into())
                    }
                    None => (BAD, cause.clone(), String::new()),
                }
            } else if pending && kept > 0 {
                let words =
                    format!("Aplicar reinicia a gravação e apaga os {} guardados.", clock(kept));
                let key = &config.hotkeys.save;
                let help = if key.is_empty() {
                    String::new()
                } else {
                    format!("Para não perder esse trecho, salve antes com {}.", spaced(key))
                };
                (WARN, words, help)
            } else if pending {
                (WARN, "Aplicar reinicia a gravação.".into(), String::new())
            } else {
                let (dot, words) = match &status {
                    Status { paused: true, .. } => (OUTLINE, "Pausado"),
                    Status { recording: true, .. } => (BRIGHT, "Gravando"),
                    _ => (OUTLINE, "Esperando um jogo"),
                };
                (dot, words.into(), String::new())
            };
            painter.circle_filled(pos2(rect.left() + 4.0, middle + 0.5) + down, 4.0, dot);
            if !second.is_empty() {
                write(pos2(left, middle - 11.0), &first, strong(16.0), TEXT);
                write(pos2(left, middle + 11.0), &second, text(14.0), DIM);
                return;
            }
            let words = write(pos2(left, middle), &first, strong(16.0), TEXT);
            if pending || failed.is_some() {
                return;
            }
            let time = format!("{} de {}", clock(kept), clock(total));
            let time = write(pos2(words.right() + 14.0, middle), &time, text(16.0), DIM);
            if status.paused
                && link(ui, pos2(time.right() + 20.0, middle), 16.0, "Continuar").clicked()
            {
                self.client.send(Request::SetPaused(false));
            }
        });
    }

    fn offline(&mut self, ui: &mut Ui) {
        let Link::Offline { other } = self.link else { return };
        column(ui, |ui| {
            ui.add_space(BAR + 36.0);
            if other {
                headline(ui, &[("Outra versão do Latch ", false), ("está aberta", true)]);
                ui.add_space(8.0);
                note(ui, DIM, "Saia dela pelo ícone perto do relógio e abra o Latch de novo.");
                return;
            }
            headline(ui, &[("Nada está ", false), ("sendo gravado", true)]);
            ui.add_space(8.0);
            note(
                ui,
                DIM,
                "O gravador está fechado. Quando ele abrir, as configurações aparecem aqui.",
            );
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                ui.set_min_height(HEIGHT);
                if button(ui, Kind::Primary, "Começar a gravar").clicked() {
                    let exe = std::env::current_exe().map(|exe| exe.with_file_name("latch.exe"));
                    self.message = exe
                        .and_then(|exe| std::process::Command::new(exe).spawn())
                        .err()
                        .map(|e| format!("Não foi possível abrir o gravador: {e}"));
                }
            });
            ui.add_space(16.0);
            note(ui, BAD, self.message.as_deref().unwrap_or_default());
        });
    }
}

/// The daemon reports errors as parts of a sentence.
fn sentence_case(words: &str) -> String {
    let mut chars = words.trim_end_matches('.').chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", chars.as_str())
}

/// Puts `content` into the column in the middle of the window.
fn column<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let area = ui.available_rect_before_wrap();
    let width = COLUMN.min(area.width() - 80.0).round();
    let left = (area.center().x - width / 2.0).round();
    let rect = Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()));
    let layout = Layout::top_down(Align::Min);
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(layout), content).inner
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.receive();
        let online = matches!(self.link, Link::Online(_));
        if online {
            let refresh = if self.page == Page::Audio { REFRESH_LEVELS } else { REFRESH };
            // A minimised window draws nothing and so asks nothing.
            if !self.waiting && self.asked.elapsed() >= refresh {
                self.asked = Instant::now();
                self.waiting = true;
                self.client.send(Request::GetStatus);
            }
            ui.ctx().request_repaint_after(refresh);
        }
        let black = Frame::new().fill(BLACK);
        if online {
            let fixed = |panel: Panel| {
                panel.frame(black).exact_size(BAR).resizable(false).show_separator_line(false)
            };
            fixed(Panel::top("tabs")).show(ui, |ui| column(ui, |ui| self.tabs(ui)));
            fixed(Panel::bottom("bar")).show(ui, |ui| self.bar(ui));
        }
        CentralPanel::default().frame(black).show(ui, |ui| {
            if !online {
                self.offline(ui);
                return;
            }
            // Another page fades in instead of jumping into place.
            let shown = appear(ui.ctx(), ui.scope_id().with(self.page), QUICK);
            ui.multiply_opacity(shown);
            let page = ScrollArea::vertical().id_salt(self.page).auto_shrink(false);
            let page = page.show(ui, |ui| {
                column(ui, |ui| {
                    ui.add_space(36.0);
                    pages::show(self, ui);
                });
            });
            // The tabs stay still while the page moves under them.
            if page.state.clamped_offset().y > 0.5 {
                let y = page.inner_rect.top() + 0.5;
                ui.painter().hline(page.inner_rect.x_range(), y, egui::Stroke::new(1.0, EDGE));
            }
        });
        self.sync(ui.ctx());
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        Color32::to_normalized_gamma_f32(BLACK)
    }
}

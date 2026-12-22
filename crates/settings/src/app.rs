//! State of the window and what is around the pages.

use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, CentralPanel, Color32, Context, CornerRadius, CursorIcon, Frame, Layout, Margin,
    Panel, RichText, ScrollArea, Sense, Stroke, TextureHandle, Ui, WidgetInfo, vec2,
};
use latch_core::{
    config::Config,
    ipc::{Request, State},
};

use crate::{
    client::{Client, Event},
    folder,
    pages::{self, Page},
    theme::{self, Palette},
    widgets::primary,
};

/// Time between two questions about the live status.
const REFRESH: Duration = Duration::from_millis(500);

/// Which path a folder dialog is open for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Clips,
    Buffer,
}

pub enum Link {
    Connecting,
    Offline,
    Online(Box<State>),
}

pub struct App {
    client: Client,
    logo: Option<TextureHandle>,
    pub link: Link,
    /// What the controls edit. The daemon gets it with "Aplicar".
    pub draft: Config,
    pub page: Page,
    /// The hotkey that waits for a key press.
    pub capturing: Option<usize>,
    pub picking: Option<(Folder, Receiver<PathBuf>)>,
    message: Option<String>,
    applying: bool,
    asked: Instant,
    waiting: bool,
}

impl App {
    pub fn new(ctx: &Context) -> Self {
        theme::apply(ctx);
        let logo = eframe::icon_data::from_png_bytes(crate::LOGO).ok().map(|icon| {
            let size = [icon.width as usize, icon.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            ctx.load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        Self {
            client: Client::new(ctx.clone()),
            logo,
            link: Link::Connecting,
            draft: Config::default(),
            page: Page::Home,
            capturing: None,
            picking: None,
            message: None,
            applying: false,
            asked: Instant::now(),
            waiting: false,
        }
    }

    pub fn send(&self, request: Request) {
        self.client.send(request);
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
                    // Edits survive a daemon that was restarted meanwhile.
                    let untouched = match &self.link {
                        Link::Online(old) => self.applying || *old.config == self.draft,
                        _ => true,
                    };
                    if untouched {
                        self.draft = (*state.config).clone();
                    }
                    self.applying = false;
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
                }
                Event::Offline => {
                    self.applying = false;
                    self.waiting = false;
                    self.link = Link::Offline;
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

    fn navigation(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        ui.horizontal(|ui| {
            if let Some(logo) = &self.logo {
                ui.image((logo.id(), vec2(30.0, 30.0)));
            }
            ui.label(RichText::new("Latch").size(20.0));
        });
        ui.add_space(18.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        for page in Page::ALL {
            let size = vec2(ui.available_width(), 34.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            if response.clicked() {
                self.page = page;
                self.capturing = None;
            }
            let chosen = self.page == page;
            response
                .widget_info(|| WidgetInfo::selected(egui::Role::Tab, true, chosen, page.title()));
            if chosen || response.hovered() || response.has_focus() {
                let fill = if chosen { p.chosen } else { p.chosen.gamma_multiply(0.5) };
                ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
            }
            let color = if chosen { p.text } else { p.dim };
            ui.painter().text(
                rect.left_center() + vec2(12.0, 0.0),
                egui::Align2::LEFT_CENTER,
                page.title(),
                egui::FontId::proportional(14.5),
                color,
            );
            response.on_hover_cursor(CursorIcon::PointingHand);
        }
    }

    /// Shown only while there is something to apply.
    fn actions(&mut self, ui: &mut Ui) {
        let Link::Online(state) = &self.link else { return };
        let p = Palette::of(ui);
        let restarts = state.config.restarts_recording(&self.draft) && state.status.recording;
        ui.horizontal(|ui| {
            let (color, text) = match &self.message {
                Some(e) => (p.bad, e.as_str()),
                None if restarts => {
                    (p.warn, "Aplicar reinicia a gravação e esvazia o buffer atual.")
                }
                None => (p.dim, "Há alterações que ainda não foram aplicadas."),
            };
            ui.colored_label(color, text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.applying, |ui| {
                    let label = if self.applying { "Aplicando…" } else { "Aplicar" };
                    if primary(ui, label).clicked() {
                        self.applying = true;
                        self.message = None;
                        self.client.send(Request::SetConfig(Box::new(self.draft.clone())));
                    }
                    if ui.button("Descartar").clicked() {
                        self.draft = (*state.config).clone();
                        self.message = None;
                    }
                });
            });
        });
    }

    fn offline(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.32);
            if matches!(self.link, Link::Connecting) {
                ui.colored_label(p.dim, "Conectando ao Latch…");
                return;
            }
            ui.label(RichText::new("O Latch não está em execução").size(20.0));
            ui.colored_label(
                p.dim,
                "Nada está sendo gravado. As configurações aparecem quando ele abrir.",
            );
            ui.add_space(10.0);
            if primary(ui, "Iniciar o Latch").clicked() {
                let exe = std::env::current_exe().map(|exe| exe.with_file_name("latch.exe"));
                if let Err(e) = exe.and_then(|exe| std::process::Command::new(exe).spawn()) {
                    self.message = Some(format!("Não foi possível iniciar: {e}"));
                }
            }
            if let Some(e) = &self.message {
                ui.colored_label(p.bad, e);
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.receive();
        let online = matches!(self.link, Link::Online(_));
        if online {
            // A minimised or covered window draws nothing and so asks nothing.
            if !self.waiting && self.asked.elapsed() >= REFRESH {
                self.asked = Instant::now();
                self.waiting = true;
                self.client.send(Request::GetStatus);
            }
            ui.ctx().request_repaint_after(REFRESH);
        }
        let p = Palette::of(ui);
        let side = Frame::new().fill(p.side).inner_margin(Margin::symmetric(14, 18));
        Panel::left("navigation").frame(side).exact_size(190.0).resizable(false).show(ui, |ui| {
            self.navigation(ui);
        });
        let changed = matches!(&self.link, Link::Online(s) if *s.config != self.draft);
        if changed || (online && self.message.is_some()) {
            let bar = Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.0, p.line))
                .inner_margin(Margin::symmetric(24, 12));
            Panel::bottom("actions").frame(bar).show(ui, |ui| self.actions(ui));
        }
        CentralPanel::default().frame(Frame::new().fill(p.back)).show(ui, |ui| {
            if !online {
                self.offline(ui);
                return;
            }
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                Frame::new().inner_margin(Margin::symmetric(24, 18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    pages::show(self, ui);
                });
            });
        });
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        Color32::to_normalized_gamma_f32(visuals.panel_fill)
    }
}

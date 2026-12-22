//! The settings window. It is a program of its own, so that the daemon never
//! loads a user interface and closing the window frees everything.

#![windows_subsystem = "windows"]

mod app;
mod client;
mod folder;
mod pages;
mod theme;
mod widgets;

/// The daemon looks for this title to bring an open window to the front.
const TITLE: &str = "Configurações do Latch";

pub const LOGO: &[u8] = include_bytes!("../../../assets/latch-128.png");

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([900.0, 640.0])
        .with_min_inner_size([760.0, 520.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(LOGO) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx)))))
}

use eframe::egui;

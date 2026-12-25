//! The settings window. It is a program of its own, so that the daemon never
//! loads a user interface and closing the window frees everything.

#![windows_subsystem = "windows"]

mod app;
mod audio;
mod bench;
mod chrome;
mod client;
mod folder;
mod length;
mod motion;
mod pages;
mod theme;
mod widgets;

use eframe::egui;

/// The daemon looks for this title to bring an open window to the front. It is
/// not drawn, but the taskbar and screen readers use it.
const TITLE: &str = "Configurações do Latch";

/// For the taskbar and Alt+Tab. The title bar does not show it.
const ICON: &[u8] = include_bytes!("../../../assets/latch-128.png");

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1080.0, 728.0])
        .with_min_inner_size([920.0, 560.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

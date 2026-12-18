#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod app;
mod mime;
mod oauth;
mod settings;
mod store;
mod theme;
mod ui;
mod updater;
mod utf7;
mod vault;
mod web;
mod worker;

use eframe::egui;

fn main() -> eframe::Result<()> {
    updater::cleanup();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Peter Mail")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([980.0, 560.0])
            .with_maximized(true)
            .with_decorations(false)
            .with_icon(std::sync::Arc::new(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default(),
            )),
        ..Default::default()
    };
    eframe::run_native("Peter Mail", options, Box::new(|cc| Ok(Box::new(app::Root::new(cc)))))
}

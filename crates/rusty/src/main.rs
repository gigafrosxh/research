//! Rusty: ein Browser mit Servo-Engine, Datei-Explorer und eigener Suche.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod archive;
mod blocker;
mod bookmarks;
mod deep_search;
mod dir_size;
mod downloads;
mod explorer;
mod fileops;
mod filepicker;
mod git;
mod highlight;
mod history;
mod keywords;
mod local_files;
mod palette;
mod reader;
mod readinglist;
mod search;
mod settings;
mod settings_page;
mod store;
mod tags;
mod theme;
mod web;

use eframe::egui;

fn main() -> eframe::Result {
    let started = std::time::Instant::now();
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("Krypto-Provider konnte nicht installiert werden");

    let viewport = egui::ViewportBuilder::default()
        .with_title("Rusty")
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([720.0, 480.0])
        // macOS: Inhalt bis unter die Titelleiste ziehen, Ampel-Knöpfe bleiben.
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);

    // Adressen oder Ordner aus der Kommandozeile öffnen: `rusty ~/Projekte rust-lang.org`
    let open: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Rusty",
        options,
        Box::new(|cc| Ok(Box::new(app::RustyApp::new(cc, open, started)))),
    )
}

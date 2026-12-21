//! Farbwelt und Stil von Rusty.
//!
//! Dunkles Anthrazit mit Rust-Orange als Akzent, Abstände und Rundungen
//! im Stil von macOS.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

/// Rust-Orange, die Hauptakzentfarbe.
pub const RUST: Color32 = Color32::from_rgb(0xF7, 0x4C, 0x00);
/// Dunkleres Rost-Rot für gedrückte Zustände und Ränder.
pub const RUST_DEEP: Color32 = Color32::from_rgb(0xCE, 0x42, 0x2B);
/// Helles Kupfer für Hervorhebungen in Text.
pub const COPPER: Color32 = Color32::from_rgb(0xDE, 0xA5, 0x84);

/// Hintergrund des Fensterinhalts.
pub const BG: Color32 = Color32::from_rgb(0x1C, 0x1B, 0x1A);
/// Hintergrund der Werkzeugleiste und Tabs.
pub const CHROME: Color32 = Color32::from_rgb(0x26, 0x24, 0x22);
/// Hintergrund der Seitenleiste.
pub const SIDEBAR: Color32 = Color32::from_rgb(0x21, 0x1F, 0x1D);
/// Eingabefelder wie die Adressleiste.
pub const FIELD: Color32 = Color32::from_rgb(0x32, 0x2F, 0x2C);
/// Feine Trennlinien.
pub const HAIRLINE: Color32 = Color32::from_rgb(0x3A, 0x36, 0x33);
/// Normaler Text.
pub const TEXT: Color32 = Color32::from_rgb(0xEC, 0xE7, 0xE2);
/// Zurückgenommener Text.
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x9A, 0x93, 0x8C);

/// Höhe der Werkzeugleiste. Auf macOS liegen darin auch die Ampel-Knöpfe.
pub const TOOLBAR_HEIGHT: f32 = 46.0;
/// Höhe der Tab-Leiste.
pub const TABBAR_HEIGHT: f32 = 40.0;
/// Platz links für die Ampel-Knöpfe von macOS.
pub const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") {
    78.0
} else {
    10.0
};
/// Grün für Git-Zusätze und den Tag „Fertig“.
pub const GREEN: Color32 = Color32::from_rgb(0x5F, 0xC2, 0x7A);
/// Gelb für geänderte Dateien.
pub const AMBER: Color32 = Color32::from_rgb(0xE8, 0xA8, 0x3A);
/// Violett für den Tag „Design“.
pub const VIOLET: Color32 = Color32::from_rgb(0xA7, 0x8B, 0xFA);

/// Wendet den Rusty-Stil auf den egui-Kontext an.
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);

    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = CHROME;
    visuals.extreme_bg_color = FIELD;
    visuals.faint_bg_color = Color32::from_rgb(0x24, 0x22, 0x20);
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = COPPER;
    visuals.selection.bg_fill = RUST.gamma_multiply(0.45);
    visuals.selection.stroke = Stroke::new(1.0, RUST);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);

    let radius = CornerRadius::same(6);
    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.corner_radius = radius;
    }
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, HAIRLINE);
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_fill = FIELD;
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x3A, 0x35, 0x31);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, RUST_DEEP);
    visuals.widgets.active.weak_bg_fill = RUST_DEEP;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, RUST);

    ctx.set_visuals(visuals);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.interact_size.y = 26.0;
    });
}

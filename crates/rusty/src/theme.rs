//! Farbwelt und Stil von Rusty.
//!
//! Die Farben kommen aus einer [`Palette`], die zur Laufzeit wechseln kann
//! (Dunkel/Hell, Akzentfarbe). Zugriff über kleine Funktionen wie
//! [`rust()`] oder [`text_dim()`], damit jede Stelle der Oberfläche sofort
//! die aktuelle Palette nutzt.

use std::sync::RwLock;

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};
use serde::{Deserialize, Serialize};

/// Höhe der Werkzeugleiste.
pub const TOOLBAR_HEIGHT: f32 = 46.0;
/// Höhe der Tab-Leiste.
pub const TABBAR_HEIGHT: f32 = 40.0;
/// Platz links für die Ampel-Knöpfe von macOS.
pub const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") {
    78.0
} else {
    10.0
};

/// Hell oder dunkel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Dunkel,
    Hell,
    /// Folgt der Einstellung des Betriebssystems.
    System,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Dunkel, Mode::Hell, Mode::System];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Dunkel => "Dunkel",
            Mode::Hell => "Hell",
            Mode::System => "Wie das System",
        }
    }
}

/// Akzentfarbe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accent {
    /// Rust-Orange, wie das Rust-Logo.
    #[default]
    Rost,
    /// Warmes Kupfer.
    Kupfer,
    /// Rot wie Ferris, das Rust-Maskottchen.
    Ferris,
    /// Grünspan, die Patina auf altem Kupfer.
    Patina,
}

impl Accent {
    pub const ALL: [Accent; 4] = [Accent::Rost, Accent::Kupfer, Accent::Ferris, Accent::Patina];

    pub fn label(self) -> &'static str {
        match self {
            Accent::Rost => "Rost",
            Accent::Kupfer => "Kupfer",
            Accent::Ferris => "Ferris",
            Accent::Patina => "Patina",
        }
    }

    /// Hauptfarbe und dunklere Variante.
    pub fn colors(self) -> (Color32, Color32) {
        match self {
            Accent::Rost => (
                Color32::from_rgb(0xF7, 0x4C, 0x00),
                Color32::from_rgb(0xCE, 0x42, 0x2B),
            ),
            Accent::Kupfer => (
                Color32::from_rgb(0xD0, 0x86, 0x4A),
                Color32::from_rgb(0xA8, 0x63, 0x2E),
            ),
            Accent::Ferris => (
                Color32::from_rgb(0xF0, 0x3E, 0x3E),
                Color32::from_rgb(0xC0, 0x2A, 0x2A),
            ),
            Accent::Patina => (
                Color32::from_rgb(0x3F, 0xB5, 0x9A),
                Color32::from_rgb(0x2B, 0x8C, 0x76),
            ),
        }
    }
}

/// Alle Farben der Oberfläche.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub rust: Color32,
    pub rust_deep: Color32,
    pub copper: Color32,
    pub bg: Color32,
    pub chrome: Color32,
    pub sidebar: Color32,
    pub field: Color32,
    pub hairline: Color32,
    pub hover: Color32,
    pub active_tab: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub violet: Color32,
}

impl Palette {
    pub fn dark(accent: Accent) -> Self {
        let (rust, rust_deep) = accent.colors();
        Self {
            rust,
            rust_deep,
            copper: Color32::from_rgb(0xDE, 0xA5, 0x84),
            bg: Color32::from_rgb(0x1C, 0x1B, 0x1A),
            chrome: Color32::from_rgb(0x26, 0x24, 0x22),
            sidebar: Color32::from_rgb(0x21, 0x1F, 0x1D),
            field: Color32::from_rgb(0x32, 0x2F, 0x2C),
            hairline: Color32::from_rgb(0x3A, 0x36, 0x33),
            hover: Color32::from_rgb(0x2E, 0x2B, 0x28),
            active_tab: Color32::from_rgb(0x3A, 0x36, 0x32),
            text: Color32::from_rgb(0xEC, 0xE7, 0xE2),
            text_dim: Color32::from_rgb(0x9A, 0x93, 0x8C),
            green: Color32::from_rgb(0x5F, 0xC2, 0x7A),
            amber: Color32::from_rgb(0xE8, 0xA8, 0x3A),
            violet: Color32::from_rgb(0xA7, 0x8B, 0xFA),
        }
    }

    /// Helle Palette. Text und Linien nutzen die dunklere Akzentvariante,
    /// damit der Kontrast auf hellem Grund reicht.
    pub fn light(accent: Accent) -> Self {
        let (_, rust_deep) = accent.colors();
        Self {
            rust: rust_deep,
            rust_deep,
            copper: Color32::from_rgb(0x9A, 0x4E, 0x1E),
            bg: Color32::from_rgb(0xFB, 0xF9, 0xF7),
            chrome: Color32::from_rgb(0xF0, 0xEC, 0xE8),
            sidebar: Color32::from_rgb(0xEA, 0xE5, 0xE0),
            field: Color32::WHITE,
            hairline: Color32::from_rgb(0xD9, 0xD2, 0xCB),
            hover: Color32::from_rgb(0xE4, 0xDE, 0xD8),
            active_tab: Color32::WHITE,
            text: Color32::from_rgb(0x22, 0x1E, 0x1B),
            text_dim: Color32::from_rgb(0x6E, 0x66, 0x5F),
            green: Color32::from_rgb(0x2E, 0x8B, 0x4A),
            amber: Color32::from_rgb(0xB0, 0x74, 0x10),
            violet: Color32::from_rgb(0x6D, 0x4F, 0xD8),
        }
    }
}

static PALETTE: RwLock<Option<Palette>> = RwLock::new(None);

fn palette() -> Palette {
    PALETTE
        .read()
        .ok()
        .and_then(|p| *p)
        .unwrap_or_else(|| Palette::dark(Accent::Rost))
}

macro_rules! color_fns {
    ($($name:ident),* $(,)?) => {
        $(
            #[doc = concat!("Aktuelle Farbe `", stringify!($name), "`.")]
            pub fn $name() -> Color32 {
                palette().$name
            }
        )*
    };
}

color_fns!(
    rust, rust_deep, copper, bg, chrome, sidebar, field, hairline, hover, active_tab, text,
    text_dim, green, amber, violet,
);

/// Lädt die Icon-Schrift. Einmal beim Start aufrufen.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}

/// Wendet Modus, Akzent und Zoom an. Kann jederzeit erneut aufgerufen werden.
pub fn apply(ctx: &egui::Context, mode: Mode, accent: Accent, zoom: f32) {
    let dark = match mode {
        Mode::Dunkel => true,
        Mode::Hell => false,
        Mode::System => ctx
            .system_theme()
            .map(|t| t == egui::Theme::Dark)
            .unwrap_or(true),
    };
    let p = if dark {
        Palette::dark(accent)
    } else {
        Palette::light(accent)
    };
    if let Ok(mut slot) = PALETTE.write() {
        *slot = Some(p);
    }

    let theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(theme);
    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.chrome;
    visuals.extreme_bg_color = p.field;
    visuals.faint_bg_color = if dark {
        Color32::from_rgb(0x24, 0x22, 0x20)
    } else {
        Color32::from_rgb(0xF4, 0xF0, 0xEC)
    };
    visuals.override_text_color = Some(p.text);
    visuals.hyperlink_color = p.copper;
    visuals.selection.bg_fill = p.rust.gamma_multiply(0.40);
    visuals.selection.stroke = Stroke::new(1.0, p.rust);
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
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.hairline);
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_fill = p.field;
    visuals.widgets.hovered.weak_bg_fill = p.hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.rust_deep);
    visuals.widgets.active.weak_bg_fill = p.rust_deep;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.rust);

    ctx.set_visuals_of(theme, visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.interact_size.y = 26.0;
    });
    ctx.set_zoom_factor(zoom.clamp(0.6, 2.0));
}

/// Schreibt Tastenkürzel lesbar aus. Die eingebauten Schriften haben kein
/// ⌘ und ⇧, deshalb wird daraus „Cmd+“ und „Shift+“ (unter Windows und
/// Linux „Strg+“).
pub fn keys(text: &str) -> String {
    let cmd = if cfg!(target_os = "macos") {
        "Cmd+"
    } else {
        "Strg+"
    };
    text.replace('⌘', cmd)
        .replace('⇧', "Shift+")
        .replace('−', "-")
        .replace('↑', "Pfeil hoch")
        .replace('⌫', "Backspace")
}

#[cfg(test)]
mod tests {
    #[test]
    fn keys_are_spelled_out() {
        let cmd = if cfg!(target_os = "macos") {
            "Cmd+"
        } else {
            "Strg+"
        };
        assert_eq!(super::keys("(⌘⇧S)"), format!("({cmd}Shift+S)"));
        assert_eq!(super::keys("⌘−"), format!("{cmd}-"));
    }
}

//! Die Seite `rusty:settings`.

use std::path::Path;

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_phosphor::regular as icon;

use crate::search::{accent_button, card};
use crate::settings::{Settings, Startup};
use crate::theme::{self, Accent, Mode};

/// Was nach einer Änderung auf der Seite zu tun ist. Gespeichert wird
/// danach immer.
pub enum SettingsAction {
    /// Modus, Akzent oder Zoom geändert: Farben neu anwenden.
    Theme,
    /// Versteckte Dateien ein/aus: offene Explorer-Tabs anpassen.
    ShowHidden,
    /// Sonstige Änderung, nur speichern.
    Changed,
    ClearHistory,
    ResetBookmarks,
    OpenBookmarks,
    OpenDataFolder,
}

pub fn show(ui: &mut egui::Ui, s: &mut Settings, path: Option<&Path>) -> Option<SettingsAction> {
    let mut action = None;
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Zentriert über Abstände statt über Margin (die ist auf i8 begrenzt).
            let width = ui.available_width().min(720.0);
            let margin = ((ui.available_width() - width) / 2.0).max(16.0);
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_max_width(width);
                    page(ui, s, path, &mut action);
                });
            });
            ui.add_space(28.0);
        });
    action
}

fn page(
    ui: &mut egui::Ui,
    s: &mut Settings,
    path: Option<&Path>,
    action: &mut Option<SettingsAction>,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(icon::SLIDERS_HORIZONTAL)
                .size(28.0)
                .color(theme::rust()),
        );
        ui.label(RichText::new("Einstellungen").size(26.0).strong());
    });
    ui.label(
        RichText::new("Änderungen gelten sofort und werden automatisch gespeichert.")
            .color(theme::text_dim()),
    );
    ui.add_space(18.0);

    // Darstellung
    card(ui, false, |ui| {
        heading(ui, icon::PALETTE, "Darstellung");
        row(ui, "Erscheinungsbild", |ui| {
            for mode in Mode::ALL {
                if ui.selectable_label(s.mode == mode, mode.label()).clicked() && s.mode != mode {
                    s.mode = mode;
                    *action = Some(SettingsAction::Theme);
                }
            }
        });
        row(ui, "Akzentfarbe", |ui| {
            for accent in Accent::ALL {
                if swatch(ui, accent, s.accent == accent).clicked() && s.accent != accent {
                    s.accent = accent;
                    *action = Some(SettingsAction::Theme);
                }
            }
        });
        row(ui, "Zoom", |ui| {
            let mut percent = (s.zoom * 100.0).round();
            let slider = egui::Slider::new(&mut percent, 60.0..=200.0)
                .step_by(10.0)
                .suffix(" %");
            if ui.add(slider).changed() {
                s.zoom = percent / 100.0;
                *action = Some(SettingsAction::Theme);
            }
            if ui.button("Zurücksetzen").clicked() && s.zoom != 1.0 {
                s.zoom = 1.0;
                *action = Some(SettingsAction::Theme);
            }
        });
        hint(ui, &theme::keys("Zoom auch mit ⌘+ / ⌘− / ⌘0."));
    });
    ui.add_space(12.0);

    // Start und Fenster
    card(ui, false, |ui| {
        heading(ui, icon::ROCKET_LAUNCH, "Start");
        row(ui, "Beim Start öffnen", |ui| {
            egui::ComboBox::from_id_salt("startup")
                .selected_text(s.startup.label())
                .width(240.0)
                .show_ui(ui, |ui| {
                    for option in Startup::ALL {
                        if ui
                            .selectable_value(&mut s.startup, option, option.label())
                            .changed()
                        {
                            *action = Some(SettingsAction::Changed);
                        }
                    }
                });
        });
        row(ui, "Seitenleiste", |ui| {
            if ui
                .checkbox(&mut s.sidebar, theme::keys("anzeigen (⌘⇧S)"))
                .changed()
            {
                *action = Some(SettingsAction::Changed);
            }
        });
    });
    ui.add_space(12.0);

    // Dateien
    card(ui, false, |ui| {
        heading(ui, icon::FOLDER_SIMPLE, "Dateien");
        row(ui, "Versteckte Dateien", |ui| {
            if ui.checkbox(&mut s.show_hidden, "anzeigen").changed() {
                *action = Some(SettingsAction::ShowHidden);
            }
        });
    });
    ui.add_space(12.0);

    // Suche und Verlauf
    card(ui, false, |ui| {
        heading(ui, icon::CLOCK_COUNTER_CLOCKWISE, "Suchverlauf");
        row(ui, "Verlauf führen", |ui| {
            if ui
                .checkbox(&mut s.keep_history, "Suchanfragen merken")
                .changed()
            {
                *action = Some(SettingsAction::Changed);
            }
        });
        row(ui, "Eigener Index", |ui| {
            if ui
                .checkbox(&mut s.index_visits, "besuchte Seiten aufnehmen")
                .on_hover_text(
                    "Holt öffentliche Seiten, die du besuchst, noch einmal ohne Cookies ab \
                     und nimmt sie in Rustys Suchindex auf. robots.txt und noindex gelten. \
                     Adressen mit Parametern (?…) oder Zugangsdaten und lokale Adressen \
                     bleiben draußen. Ab Werk aus.",
                )
                .changed()
            {
                *action = Some(SettingsAction::Changed);
            }
        });
        row(ui, "Tracker", |ui| {
            if ui
                .checkbox(
                    &mut s.block_trackers,
                    "bekannte Tracker und Werbung blockieren",
                )
                .on_hover_text(
                    "Blockiert Anfragen an bekannte Analyse- und Werbedienste, nie die \
                     besuchte Website selbst. Ausnahmen setzt das Schild in der \
                     Symbolleiste. Eigene Domains ergänzt blocklist.txt im \
                     Konfigurationsordner.",
                )
                .changed()
            {
                *action = Some(SettingsAction::Changed);
            }
        });
        if !s.tracker_allow.is_empty() {
            row(ui, "Ausnahmen", |ui| {
                ui.label(s.tracker_allow.join(", "));
                if ui.button("Alle entfernen").clicked() {
                    s.tracker_allow.clear();
                    *action = Some(SettingsAction::Changed);
                }
            });
        }
        row(ui, "Gespeichert", |ui| {
            ui.label(format!("{} Suchanfragen", s.history.len()));
            if ui
                .add_enabled(!s.history.is_empty(), egui::Button::new("Verlauf löschen"))
                .clicked()
            {
                *action = Some(SettingsAction::ClearHistory);
            }
        });
    });
    ui.add_space(12.0);

    // Schlüsselwörter
    card(ui, false, |ui| {
        heading(ui, icon::KEY, "Schlüsselwörter");
        hint(
            ui,
            "In der Adressleiste sucht „w Rust“ direkt in Wikipedia. %s in der Adresse \
             steht für den Suchbegriff.",
        );
        ui.add_space(4.0);
        let mut remove = None;
        egui::Grid::new("keywords")
            .num_columns(4)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Kürzel").small().color(theme::text_dim()));
                ui.label(RichText::new("Name").small().color(theme::text_dim()));
                ui.label(RichText::new("Adresse").small().color(theme::text_dim()));
                ui.end_row();
                for (i, k) in s.keywords.iter_mut().enumerate() {
                    let mut changed = false;
                    changed |= ui
                        .add_sized([60.0, 22.0], egui::TextEdit::singleline(&mut k.key))
                        .changed();
                    changed |= ui
                        .add_sized([130.0, 22.0], egui::TextEdit::singleline(&mut k.name))
                        .changed();
                    changed |= ui
                        .add_sized([330.0, 22.0], egui::TextEdit::singleline(&mut k.url))
                        .changed();
                    ui.horizontal(|ui| {
                        if !crate::keywords::valid(k) {
                            ui.label(RichText::new(icon::WARNING).color(theme::amber()))
                                .on_hover_text(
                                    "Kürzel ohne Leerzeichen, Adresse mit http(s) und %s",
                                );
                        }
                        if ui
                            .small_button(icon::TRASH)
                            .on_hover_text("Schlüsselwort entfernen")
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                    ui.end_row();
                    if changed {
                        *action = Some(SettingsAction::Changed);
                    }
                }
            });
        if let Some(i) = remove {
            s.keywords.remove(i);
            *action = Some(SettingsAction::Changed);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    s.keywords.len() < crate::keywords::KEYWORD_LIMIT,
                    egui::Button::new(format!("{}  Hinzufügen", icon::PLUS)),
                )
                .clicked()
            {
                s.keywords.push(crate::keywords::Keyword {
                    key: String::new(),
                    name: String::new(),
                    url: "https://".into(),
                });
            }
            if ui.button("Standard wiederherstellen").clicked() {
                s.keywords = crate::keywords::defaults();
                *action = Some(SettingsAction::Changed);
            }
        });
    });
    ui.add_space(12.0);

    // Lesezeichen
    card(ui, false, |ui| {
        heading(ui, icon::STAR, "Lesezeichen");
        hint(
            ui,
            &theme::keys(&format!(
                "{} Lesezeichen. Bearbeiten, sortieren, importieren und exportieren auf \
                 der eigenen Seite (⌥⌘B).",
                s.bookmarks.len()
            )),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Lesezeichen verwalten").clicked() {
                *action = Some(SettingsAction::OpenBookmarks);
            }
            if ui.button("Standard-Lesezeichen ergänzen").clicked() {
                *action = Some(SettingsAction::ResetBookmarks);
            }
        });
    });
    ui.add_space(12.0);

    // Über Rusty
    card(ui, true, |ui| {
        heading(ui, icon::GEAR_SIX, "Über Rusty");
        ui.label(concat!(
            "Rusty ",
            env!("CARGO_PKG_VERSION"),
            " · Engine: Servo · Oberfläche: egui"
        ));
        if let Some(path) = path {
            ui.label(
                RichText::new(format!("Einstellungen: {}", path.display()))
                    .small()
                    .color(theme::text_dim()),
            );
        }
        ui.add_space(6.0);
        if accent_button(ui, "Datenordner öffnen").clicked() {
            *action = Some(SettingsAction::OpenDataFolder);
        }
    });
}

fn heading(ui: &mut egui::Ui, glyph: &str, title: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(glyph).size(18.0).color(theme::rust()));
        ui.label(RichText::new(title).size(17.0).strong());
    });
    ui.add_space(8.0);
}

fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(170.0, 26.0), egui::Sense::hover());
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(14.0),
            theme::text_dim(),
        );
        add(ui);
    });
    ui.add_space(4.0);
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::text_dim()));
}

/// Runder Farbknopf für eine Akzentfarbe.
fn swatch(ui: &mut egui::Ui, accent: Accent, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let (main, _) = accent.colors();
    let painter = ui.painter();
    painter.circle_filled(rect.center(), 11.0, main);
    if selected {
        painter.circle_stroke(rect.center(), 14.0, Stroke::new(2.0, theme::text()));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            icon::CHECK,
            egui::FontId::proportional(13.0),
            Color32::WHITE,
        );
    } else if response.hovered() {
        painter.rect_stroke(
            rect,
            CornerRadius::same(15),
            Stroke::new(1.0, theme::hairline()),
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_text(accent.label())
}

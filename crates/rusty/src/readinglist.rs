//! Leseliste (`rusty:reading`): Seiten für später merken, ohne sie als
//! Lesezeichen aufzuheben. Gelesenes wandert nach unten und lässt sich
//! gesammelt entfernen.

use eframe::egui::{self, CornerRadius, RichText};
use egui_phosphor::regular as icon;
use serde::{Deserialize, Serialize};

use crate::theme;

/// Höchstens so viele Einträge; die ältesten gelesenen fallen zuerst weg.
pub const READING_LIMIT: usize = 1000;

/// Ein Eintrag der Leseliste.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadingItem {
    pub title: String,
    pub address: String,
    /// Sekunden seit 1970, wann die Seite gemerkt wurde.
    pub added: u64,
    pub read: bool,
}

/// Was die Seite von der App möchte. Einträge werden über ihre Adresse
/// benannt, damit eine inzwischen geänderte Liste nichts verwechselt.
#[derive(Debug, PartialEq)]
pub enum ReadingAction {
    /// Öffnen und als gelesen markieren.
    Open(String),
    ToggleRead(String),
    Remove(String),
    ClearRead,
}

/// Ergebnis von [`add`].
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Yes,
    /// Gemerkt, aber die Liste war voll mit Ungelesenem: das älteste
    /// ungelesene fiel heraus.
    DroppedUnread,
    /// Keine Web-Seite.
    Invalid,
}

/// Fügt eine Seite vorne an. Ist sie schon in der Liste, rückt sie nach
/// vorn und gilt wieder als ungelesen.
pub fn add(list: &mut Vec<ReadingItem>, title: &str, address: &str, now: u64) -> Added {
    let lower = address.get(..8).unwrap_or(address).to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Added::Invalid;
    }
    let mut outcome = Added::Yes;
    list.retain(|item| item.address != address);
    let title = title.trim();
    list.insert(
        0,
        ReadingItem {
            title: if title.is_empty() { address } else { title }
                .chars()
                .take(300)
                .collect(),
            address: address.to_owned(),
            added: now,
            read: false,
        },
    );
    while list.len() > READING_LIMIT {
        // Zuerst das älteste gelesene, sonst das älteste überhaupt.
        let victim = match list.iter().rposition(|item| item.read) {
            Some(read) => read,
            None => {
                outcome = Added::DroppedUnread;
                list.len() - 1
            }
        };
        list.remove(victim);
    }
    outcome
}

/// Führt eine Aktion aus. Gibt die Adresse zurück, die geöffnet werden
/// soll.
pub fn apply(list: &mut Vec<ReadingItem>, action: ReadingAction) -> Option<String> {
    match action {
        ReadingAction::Open(address) => {
            if let Some(item) = list.iter_mut().find(|i| i.address == address) {
                item.read = true;
            }
            Some(address)
        }
        ReadingAction::ToggleRead(address) => {
            if let Some(item) = list.iter_mut().find(|i| i.address == address) {
                item.read = !item.read;
            }
            None
        }
        ReadingAction::Remove(address) => {
            list.retain(|i| i.address != address);
            None
        }
        ReadingAction::ClearRead => {
            list.retain(|i| !i.read);
            None
        }
    }
}

/// Jetzt in Sekunden seit 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// „vor 5 Minuten“, „vor 3 Tagen“ …
fn age(added: u64, now: u64) -> String {
    let secs = now.saturating_sub(added);
    match secs {
        0..60 => "gerade eben".into(),
        60..3600 => format!("vor {} Min.", secs / 60),
        3600..86_400 => format!("vor {} Std.", secs / 3600),
        86_400..172_800 => "gestern".into(),
        _ => format!("vor {} Tagen", secs / 86_400),
    }
}

/// Zustand der Seite.
#[derive(Default)]
pub struct ReadingPage {
    /// Nur Ungelesenes zeigen.
    unread_only: bool,
}

impl ReadingPage {
    pub fn show(&mut self, ui: &mut egui::Ui, list: &[ReadingItem]) -> Option<ReadingAction> {
        let mut action = None;
        let now = now();
        let unread = list.iter().filter(|i| !i.read).count();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = ui.available_width().min(820.0);
                let margin = ((ui.available_width() - width) / 2.0).max(16.0);
                ui.add_space(28.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(margin);
                    ui.vertical(|ui| {
                        ui.set_max_width(width);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(icon::EYEGLASSES)
                                    .size(28.0)
                                    .color(theme::rust()),
                            );
                            ui.label(RichText::new("Leseliste").size(26.0).strong());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            list.len() > unread,
                                            egui::Button::new(format!(
                                                "{}  Gelesene entfernen",
                                                icon::BROOM
                                            )),
                                        )
                                        .clicked()
                                    {
                                        action = Some(ReadingAction::ClearRead);
                                    }
                                    ui.checkbox(&mut self.unread_only, "Nur ungelesene");
                                },
                            );
                        });
                        ui.label(
                            RichText::new(theme::keys(&format!(
                                "{unread} ungelesen von {}. ⌘⇧L merkt die aktuelle Seite.",
                                list.len()
                            )))
                            .color(theme::text_dim()),
                        );
                        ui.add_space(14.0);
                        if list.is_empty() {
                            ui.label(
                                RichText::new(
                                    "Noch nichts gemerkt. Seiten, die du später lesen willst, \
                                     landen hier – über ⌘⇧L, die Befehlspalette oder das \
                                     Kontextmenü der Seite.",
                                )
                                .color(theme::text_dim()),
                            );
                            return;
                        }
                        // Ungelesenes zuerst, jeweils neueste oben.
                        let ordered = list
                            .iter()
                            .filter(|i| !i.read)
                            .chain(list.iter().filter(|i| i.read && !self.unread_only));
                        for item in ordered {
                            if let Some(a) = row(ui, item, now) {
                                action = Some(a);
                            }
                        }
                    });
                });
                ui.add_space(24.0);
            });
        action
    }
}

/// Eine Zeile: Klick öffnet, rechts gelesen/ungelesen und Entfernen.
fn row(ui: &mut egui::Ui, item: &ReadingItem, now: u64) -> Option<ReadingAction> {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(7), theme::hover());
    }
    let painter = ui.painter();
    // Ungelesen: gefüllter Punkt in Rust-Orange, wie in Mail.
    if !item.read {
        painter.circle_filled(
            rect.left_center() + egui::vec2(10.0, 0.0),
            4.0,
            theme::rust(),
        );
    }
    let title_color = if item.read {
        theme::text_dim()
    } else {
        theme::text()
    };
    let host = url::Url::parse(&item.address)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| item.address.clone());
    let text_width = rect.width() - 120.0;
    for (text, y, size, color) in [
        (item.title.clone(), 4.0, 14.0, title_color),
        (
            format!("{host} · {}", age(item.added, now)),
            24.0,
            12.0,
            theme::text_dim(),
        ),
    ] {
        let mut job =
            egui::text::LayoutJob::simple_singleline(text, egui::FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        let galley = painter.layout_job(job);
        painter.galley(rect.left_top() + egui::vec2(24.0, y), galley, color);
    }
    let mut out = None;
    if hovered {
        let buttons = [
            (
                icon::X,
                "Entfernen",
                ReadingAction::Remove(item.address.clone()),
            ),
            (
                if item.read {
                    icon::ENVELOPE_SIMPLE
                } else {
                    icon::CHECK
                },
                if item.read {
                    "Als ungelesen markieren"
                } else {
                    "Als gelesen markieren"
                },
                ReadingAction::ToggleRead(item.address.clone()),
            ),
        ];
        for (n, (glyph, hint, act)) in buttons.into_iter().enumerate() {
            let center = egui::pos2(rect.right() - 20.0 - n as f32 * 32.0, rect.center().y);
            let button = egui::Rect::from_center_size(center, egui::vec2(28.0, 28.0));
            let r = ui
                .interact(
                    button,
                    ui.scope_id().with(("reading", &item.address, n)),
                    egui::Sense::click(),
                )
                .on_hover_text(hint);
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(15.0),
                if r.hovered() {
                    theme::rust()
                } else {
                    theme::text_dim()
                },
            );
            if r.clicked() {
                out = Some(act);
            }
        }
    }
    if out.is_none() && response.clicked() {
        out = Some(ReadingAction::Open(item.address.clone()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merken_und_lesen() {
        let mut list = Vec::new();
        assert_eq!(add(&mut list, "A", "https://a.at", 1), Added::Yes);
        assert_eq!(add(&mut list, " ", "https://b.at", 2), Added::Yes);
        assert_eq!(
            add(&mut list, "X", "javascript:alert(1)", 3),
            Added::Invalid
        );
        assert_eq!(add(&mut list, "X", "rusty:history", 3), Added::Invalid);
        assert_eq!(list[0].title, "https://b.at");
        assert_eq!(
            apply(&mut list, ReadingAction::Open("https://a.at".into())),
            Some("https://a.at".into())
        );
        assert!(list[1].read);
        // Erneut gemerkt: nach vorn und wieder ungelesen.
        add(&mut list, "A", "https://a.at", 4);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].address, "https://a.at");
        assert!(!list[0].read);
        apply(&mut list, ReadingAction::ToggleRead("https://b.at".into()));
        apply(&mut list, ReadingAction::ClearRead);
        assert_eq!(list.len(), 1);
        apply(&mut list, ReadingAction::Remove("https://a.at".into()));
        assert!(list.is_empty());
    }

    #[test]
    fn grenze_wirft_gelesenes_zuerst() {
        let mut list = Vec::new();
        for n in 0..READING_LIMIT {
            add(&mut list, "x", &format!("https://{n}.at"), n as u64);
        }
        // Das zweitälteste ist gelesen und fällt statt des ältesten weg.
        let second_oldest = list[READING_LIMIT - 2].address.clone();
        apply(&mut list, ReadingAction::ToggleRead(second_oldest.clone()));
        assert_eq!(add(&mut list, "neu", "https://neu.at", 9999), Added::Yes);
        assert_eq!(list.len(), READING_LIMIT);
        assert!(!list.iter().any(|i| i.address == second_oldest));
        assert!(list.iter().any(|i| i.address == "https://0.at"));
        // Jetzt nur Ungelesenes: das älteste fällt, und das wird gemeldet.
        assert_eq!(
            add(&mut list, "neu2", "https://neu2.at", 10_000),
            Added::DroppedUnread
        );
    }

    #[test]
    fn alter_lesbar() {
        assert_eq!(age(100, 130), "gerade eben");
        assert_eq!(age(0, 300), "vor 5 Min.");
        assert_eq!(age(0, 90_000), "gestern");
        assert_eq!(age(500, 0), "gerade eben");
    }
}

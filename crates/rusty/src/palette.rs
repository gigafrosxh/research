//! Befehlspalette (Cmd+K): Befehle, offene Tabs, Lesezeichen, Verlauf und
//! Orte an einer Stelle durchsuchen und per Tastatur ausführen.

use std::path::PathBuf;

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_phosphor::regular as icon;

use crate::history::History;
use crate::settings::Bookmark;
use crate::theme::{self, Mode};

/// Höchstzahl Einträge in der Liste.
const LIMIT: usize = 12;

/// Befehle, die die Palette kennt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    NewTab,
    CloseTab,
    ReopenTab,
    TogglePin,
    Settings,
    History,
    Bookmarks,
    ReadingList,
    ReadLater,
    Index,
    Bookmark,
    Sidebar,
    Reload,
    Back,
    Forward,
    Files,
    ToggleGrid,
    Find,
    Reader,
    Split,
    Screenshot,
    CopyAddress,
    Mode(Mode),
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

/// Was beim Auswählen eines Eintrags passiert.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Command(Command),
    /// Zum offenen Tab mit diesem Index wechseln.
    Tab(usize),
    /// Adresse öffnen (Lesezeichen, Verlauf).
    Open(String),
    Folder(PathBuf),
}

/// Ein Eintrag der Liste.
#[derive(Clone, Debug)]
pub struct Item {
    pub glyph: &'static str,
    pub title: String,
    pub detail: String,
    /// Gruppe, rechts angezeigt („Befehl“, „Tab“ …).
    pub kind: &'static str,
    /// Tastenkürzel, falls es eins gibt.
    pub keys: &'static str,
    pub target: Target,
}

/// Ein offener Tab, wie ihn die Palette sieht.
pub struct TabInfo {
    pub title: String,
    pub address: String,
    pub glyph: &'static str,
}

fn commands() -> Vec<Item> {
    let c = |glyph, title: &str, keys, command| Item {
        glyph,
        title: title.to_owned(),
        detail: String::new(),
        kind: "Befehl",
        keys,
        target: Target::Command(command),
    };
    vec![
        c(icon::PLUS, "Neuer Tab", "⌘T", Command::NewTab),
        c(icon::X, "Tab schließen", "⌘W", Command::CloseTab),
        c(
            icon::ARROW_COUNTER_CLOCKWISE,
            "Geschlossenen Tab wieder öffnen",
            "⌘⇧T",
            Command::ReopenTab,
        ),
        c(
            icon::PUSH_PIN,
            "Tab anheften oder lösen",
            "",
            Command::TogglePin,
        ),
        c(icon::GEAR_SIX, "Einstellungen", "⌘,", Command::Settings),
        c(
            icon::CLOCK_COUNTER_CLOCKWISE,
            "Verlauf",
            "⌘Y",
            Command::History,
        ),
        c(icon::DATABASE, "Suchindex", "", Command::Index),
        c(
            icon::BOOKMARKS_SIMPLE,
            "Lesezeichen verwalten, importieren, exportieren",
            "⌥⌘B",
            Command::Bookmarks,
        ),
        c(
            icon::STAR,
            "Lesezeichen setzen oder entfernen",
            "⌘D",
            Command::Bookmark,
        ),
        c(
            icon::SIDEBAR_SIMPLE,
            "Seitenleiste ein- oder ausblenden",
            "⌘⇧S",
            Command::Sidebar,
        ),
        c(icon::ARROW_CLOCKWISE, "Neu laden", "⌘R", Command::Reload),
        c(icon::ARROW_LEFT, "Zurück", "⌘[", Command::Back),
        c(icon::ARROW_RIGHT, "Vorwärts", "⌘]", Command::Forward),
        c(icon::FOLDER, "Dateien öffnen", "⌘E", Command::Files),
        c(
            icon::MAGNIFYING_GLASS,
            "Auf der Seite suchen / Ordner filtern",
            "⌘F",
            Command::Find,
        ),
        c(icon::BOOK_OPEN_TEXT, "Leseansicht", "⌘⇧R", Command::Reader),
        c(
            icon::COLUMNS,
            "Geteilte Ansicht ein/aus",
            "⌘\\",
            Command::Split,
        ),
        c(
            icon::CAMERA,
            "Bildschirmfoto der Seite",
            "⌘⇧B",
            Command::Screenshot,
        ),
        c(icon::LINK, "Adresse kopieren", "⌘⇧C", Command::CopyAddress),
        c(icon::EYEGLASSES, "Später lesen", "⌘⇧L", Command::ReadLater),
        c(icon::EYEGLASSES, "Leseliste", "", Command::ReadingList),
        c(
            icon::SQUARES_FOUR,
            "Explorer: Raster oder Liste",
            "",
            Command::ToggleGrid,
        ),
        c(
            icon::MOON,
            "Design: Dunkel",
            "",
            Command::Mode(Mode::Dunkel),
        ),
        c(icon::SUN, "Design: Hell", "", Command::Mode(Mode::Hell)),
        c(
            icon::CIRCLE_HALF,
            "Design: Wie das System",
            "",
            Command::Mode(Mode::System),
        ),
        c(
            icon::MAGNIFYING_GLASS_PLUS,
            "Vergrößern",
            "⌘+",
            Command::ZoomIn,
        ),
        c(
            icon::MAGNIFYING_GLASS_MINUS,
            "Verkleinern",
            "⌘-",
            Command::ZoomOut,
        ),
        c(
            icon::MAGNIFYING_GLASS,
            "Originalgröße",
            "⌘0",
            Command::ZoomReset,
        ),
    ]
}

fn places() -> Vec<Item> {
    let mut out = Vec::new();
    let mut add = |name: &str, dir: Option<PathBuf>| {
        if let Some(dir) = dir {
            out.push(Item {
                glyph: icon::FOLDER,
                title: name.to_owned(),
                detail: dir.display().to_string(),
                kind: "Ort",
                keys: "",
                target: Target::Folder(dir),
            });
        }
    };
    add("Benutzerordner", dirs::home_dir());
    add("Schreibtisch", dirs::desktop_dir());
    add("Dokumente", dirs::document_dir());
    add("Downloads", dirs::download_dir());
    add("Bilder", dirs::picture_dir());
    out
}

/// Unscharfer Vergleich: Alle Zeichen der Anfrage müssen der Reihe nach im
/// Text vorkommen. Höher ist besser; `None`, wenn es nicht passt.
/// Zusammenhängende Treffer und Treffer am Wortanfang zählen mehr.
pub fn fuzzy(query: &str, text: &str) -> Option<i32> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if query.is_empty() {
        return Some(0);
    }
    let text: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0;
    let mut qi = 0;
    let mut last: Option<usize> = None;
    for (ti, &c) in text.iter().enumerate() {
        if qi == query.len() {
            break;
        }
        if c != query[qi] {
            continue;
        }
        score += 10;
        let word_start = ti == 0 || !text[ti - 1].is_alphanumeric();
        if word_start {
            score += 15;
        }
        match last {
            Some(l) if l + 1 == ti => score += 12,
            Some(l) => score -= ((ti - l - 1) as i32).min(8),
            None => score -= (ti as i32).min(10),
        }
        last = Some(ti);
        qi += 1;
    }
    if qi < query.len() {
        return None;
    }
    // Zusammenhängender Treffer (z. B. „tab“ in „Neuer Tab“) schlägt
    // verstreute Buchstaben, am Wortanfang noch mehr.
    let needle: String = query.iter().collect();
    let haystack: String = text.iter().collect();
    if let Some(pos) = haystack.find(&needle) {
        score += 30;
        let before = haystack[..pos].chars().next_back();
        if before.is_none_or(|c| !c.is_alphanumeric()) {
            score += 20;
        }
    }
    Some(score)
}

/// Stellt die Liste für eine Anfrage zusammen.
pub fn build(
    query: &str,
    tabs: &[TabInfo],
    bookmarks: &[Bookmark],
    history: &History,
) -> Vec<Item> {
    let mut all: Vec<Item> = Vec::new();
    for (i, t) in tabs.iter().enumerate() {
        all.push(Item {
            glyph: t.glyph,
            title: t.title.clone(),
            detail: t.address.clone(),
            kind: "Tab",
            keys: "",
            target: Target::Tab(i),
        });
    }
    all.extend(commands());
    for b in bookmarks {
        all.push(Item {
            glyph: icon::STAR,
            title: b.title.clone(),
            detail: b.address.clone(),
            kind: "Lesezeichen",
            keys: "",
            target: Target::Open(b.address.clone()),
        });
    }
    all.extend(places());
    if query.trim().is_empty() {
        all.truncate(LIMIT);
        return all;
    }
    // Verlauf nur bei einer Anfrage, die neuesten zuerst.
    let mut visits: Vec<_> = history.visits.iter().collect();
    visits.sort_by_key(|v| std::cmp::Reverse(v.last));
    for v in visits.into_iter().take(500) {
        if bookmarks.iter().any(|b| b.address == v.url) {
            continue;
        }
        all.push(Item {
            glyph: icon::CLOCK_COUNTER_CLOCKWISE,
            title: if v.title.is_empty() {
                v.url.clone()
            } else {
                v.title.clone()
            },
            detail: v.url.clone(),
            kind: "Verlauf",
            keys: "",
            target: Target::Open(v.url.clone()),
        });
    }
    let mut scored: Vec<(i32, usize, Item)> = all
        .into_iter()
        .enumerate()
        .filter_map(|(order, item)| {
            let title = fuzzy(query, &item.title);
            // Treffer nur in der Adresse zählen weniger.
            let detail = fuzzy(query, &item.detail).map(|s| s / 2 - 10);
            let best = title.max(detail)?;
            Some((best, order, item))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(LIMIT).map(|(_, _, i)| i).collect()
}

/// Zustand der offenen Palette.
#[derive(Default)]
pub struct Palette {
    pub query: String,
    items: Vec<Item>,
    /// Anfrage, für die `items` berechnet wurde (`None`: neu berechnen).
    built_for: Option<String>,
    selected: usize,
    focus: bool,
}

impl Palette {
    pub fn new() -> Self {
        Self {
            focus: true,
            ..Self::default()
        }
    }

    /// Zeichnet die Palette. Gibt `Some(Some(target))` beim Auswählen
    /// zurück, `Some(None)` zum Schließen und `None`, solange sie offen bleibt.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        tabs: &[TabInfo],
        bookmarks: &[Bookmark],
        history: &History,
    ) -> Option<Option<Target>> {
        // Neu bauen, wenn sich Anfrage oder Tabs geändert haben (z. B. Cmd+W
        // bei offener Palette), damit Einträge nicht auf falsche Tabs zeigen.
        let tab_key: Vec<&str> = tabs.iter().map(|t| t.address.as_str()).collect();
        let key = format!("{}\u{0}{}", self.query, tab_key.join("\u{0}"));
        if self.built_for.as_deref() != Some(key.as_str()) {
            let query_changed = self
                .built_for
                .as_deref()
                .is_none_or(|k| k.split('\u{0}').next() != Some(self.query.as_str()));
            self.items = build(&self.query, tabs, bookmarks, history);
            self.built_for = Some(key);
            if query_changed || self.selected >= self.items.len() {
                self.selected = 0;
            }
        }
        let count = self.items.len();
        let mut enter = false;
        ctx.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) && count > 0 {
                self.selected = (self.selected + 1) % count;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) && count > 0 {
                self.selected = (self.selected + count - 1) % count;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                enter = true;
            }
        });
        let id = egui::Id::unique("rusty-palette");
        let screen = ctx.content_rect();
        let width = (screen.width() - 80.0).clamp(320.0, 620.0);
        let mut clicked = None;
        let modal = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 90.0)),
            )
            .backdrop_color(Color32::from_black_alpha(70))
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome())
                    .stroke(Stroke::new(1.0, theme::hairline()))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(8.0)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 10],
                        blur: 28,
                        spread: 0,
                        color: Color32::from_black_alpha(110),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(icon::MAGNIFYING_GLASS)
                            .size(17.0)
                            .color(theme::rust()),
                    );
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .hint_text("Befehl, Tab, Lesezeichen oder Ort suchen")
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY)
                            .font(egui::FontId::proportional(15.0)),
                    );
                    if self.focus {
                        edit.request_focus();
                        self.focus = false;
                    }
                });
                ui.add_space(4.0);
                ui.separator();
                if self.items.is_empty() {
                    ui.add_space(10.0);
                    ui.label(RichText::new("Nichts gefunden").color(theme::text_dim()));
                    ui.add_space(10.0);
                }
                for (i, item) in self.items.iter().enumerate() {
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 34.0),
                        egui::Sense::click(),
                    );
                    if response.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                        self.selected = i;
                    }
                    if i == self.selected {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(7),
                            theme::rust().gamma_multiply(0.22),
                        );
                    }
                    let painter = ui.painter();
                    painter.text(
                        rect.left_center() + egui::vec2(10.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        item.glyph,
                        egui::FontId::proportional(15.0),
                        theme::rust(),
                    );
                    // Rechts: Tastenkürzel oder Gruppe.
                    let right = if item.keys.is_empty() {
                        item.kind.to_owned()
                    } else {
                        theme::keys(item.keys)
                    };
                    let right_galley = painter.layout_no_wrap(
                        right,
                        egui::FontId::proportional(11.5),
                        theme::text_dim(),
                    );
                    let right_w = right_galley.size().x;
                    painter.galley(
                        egui::pos2(
                            rect.right() - 10.0 - right_w,
                            rect.center().y - right_galley.size().y / 2.0,
                        ),
                        right_galley,
                        theme::text_dim(),
                    );
                    let space = rect.width() - 34.0 - right_w - 24.0;
                    let mut job = egui::text::LayoutJob::simple_singleline(
                        item.title.clone(),
                        egui::FontId::proportional(13.5),
                        theme::text(),
                    );
                    job.wrap = egui::text::TextWrapping::truncate_at_width(space * 0.6);
                    let title = painter.layout_job(job);
                    let title_w = title.size().x;
                    painter.galley(
                        egui::pos2(rect.left() + 34.0, rect.center().y - title.size().y / 2.0),
                        title,
                        theme::text(),
                    );
                    if !item.detail.is_empty() {
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            format!("  –  {}", item.detail),
                            egui::FontId::proportional(12.0),
                            theme::text_dim(),
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(
                            (space - title_w).max(30.0),
                        );
                        let galley = painter.layout_job(job);
                        painter.galley(
                            egui::pos2(
                                rect.left() + 34.0 + title_w,
                                rect.center().y - galley.size().y / 2.0,
                            ),
                            galley,
                            theme::text_dim(),
                        );
                    }
                    if response.clicked() {
                        clicked = Some(item.target.clone());
                    }
                }
            });
        if let Some(target) = clicked {
            return Some(Some(target));
        }
        if enter {
            return Some(self.items.get(self.selected).map(|i| i.target.clone()));
        }
        if modal.should_close() {
            return Some(None);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matches_in_order() {
        assert!(fuzzy("eins", "Einstellungen").is_some());
        assert!(fuzzy("estl", "Einstellungen").is_some());
        assert!(fuzzy("xyz", "Einstellungen").is_none());
        assert!(fuzzy("nie", "Einstellungen").is_none());
        assert_eq!(fuzzy("", "egal"), Some(0));
    }

    #[test]
    fn fuzzy_prefers_word_starts_and_runs() {
        let start = fuzzy("ver", "Verlauf").unwrap();
        let middle = fuzzy("ver", "Wiederverwenden").unwrap();
        assert!(start > middle);
        let run = fuzzy("tab", "Neuer Tab").unwrap();
        let spread = fuzzy("tab", "Tastatur anzeigen b").unwrap();
        assert!(run > spread);
    }

    #[test]
    fn build_ranks_commands_and_tabs() {
        let tabs = vec![TabInfo {
            title: "Rust Blog".into(),
            address: "https://blog.rust-lang.org/".into(),
            glyph: icon::GLOBE,
        }];
        let history = History::default();
        let items = build("einst", &tabs, &[], &history);
        assert_eq!(items[0].target, Target::Command(Command::Settings));
        let items = build("blog", &tabs, &[], &history);
        assert_eq!(items[0].target, Target::Tab(0));
        // Ohne Anfrage zuerst die offenen Tabs.
        let items = build("", &tabs, &[], &history);
        assert_eq!(items[0].target, Target::Tab(0));
    }
}

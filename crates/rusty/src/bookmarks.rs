//! Lesezeichen verwalten (`rusty:bookmarks`): bearbeiten, sortieren,
//! löschen, aus anderen Browsern importieren und exportieren.
//!
//! Import und Export nutzen das Netscape-Lesezeichenformat (HTML), das
//! Safari, Chrome, Firefox und Edge alle schreiben und lesen.

use std::path::{Path, PathBuf};

use eframe::egui::{self, CornerRadius, RichText};
use egui_phosphor::regular as icon;

use crate::filepicker::{FilePickerState, PickerOutcome};
use crate::settings::Bookmark;
use crate::theme;

/// Größte Datei, die importiert wird.
const IMPORT_FILE_LIMIT: u64 = 20 * 1024 * 1024;
/// Höchstens so viele Lesezeichen insgesamt.
pub const BOOKMARK_LIMIT: usize = 5000;

/// Was die Seite von der App möchte.
#[derive(Debug, PartialEq)]
pub enum BookmarkAction {
    Open(String),
    Remove(usize),
    Update(usize, Bookmark),
    Move(usize, usize),
    Import(PathBuf),
    Export,
}

/// Zustand der Seite.
#[derive(Default)]
pub struct BookmarksPage {
    filter: String,
    /// Eintrag, der gerade bearbeitet wird, mit den Feldern.
    editing: Option<(usize, String, String)>,
    /// Offene Dateiauswahl für den Import.
    picker: Option<FilePickerState>,
    /// Ergebnis des letzten Imports oder Exports.
    pub note: Option<String>,
}

impl BookmarksPage {
    pub fn show(&mut self, ui: &mut egui::Ui, bookmarks: &[Bookmark]) -> Option<BookmarkAction> {
        let mut action = None;
        let page = ui.max_rect();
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
                        self.header(ui, bookmarks, &mut action);
                        ui.add_space(14.0);
                        self.list(ui, bookmarks, &mut action);
                    });
                });
                ui.add_space(24.0);
            });
        if let Some(picker) = &mut self.picker {
            let id = ui.scope_id().with("bookmark-import");
            match picker.ui(ui.ctx(), id, page, "Lesezeichen-Import") {
                PickerOutcome::Open => {}
                PickerOutcome::Cancel => self.picker = None,
                PickerOutcome::Chosen(paths) => {
                    self.picker = None;
                    if let Some(path) = paths.into_iter().next() {
                        action = Some(BookmarkAction::Import(path));
                    }
                }
            }
        }
        action
    }

    fn header(
        &mut self,
        ui: &mut egui::Ui,
        bookmarks: &[Bookmark],
        action: &mut Option<BookmarkAction>,
    ) {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(icon::BOOKMARKS_SIMPLE)
                    .size(28.0)
                    .color(theme::rust()),
            );
            ui.label(RichText::new("Lesezeichen").size(26.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !bookmarks.is_empty(),
                        egui::Button::new(format!("{}  Exportieren", icon::EXPORT)),
                    )
                    .on_hover_text("Als HTML-Datei in den Download-Ordner")
                    .clicked()
                {
                    *action = Some(BookmarkAction::Export);
                }
                if ui
                    .button(format!("{}  Importieren", icon::DOWNLOAD_SIMPLE))
                    .on_hover_text("HTML-Export aus Safari, Chrome, Firefox oder Edge")
                    .clicked()
                {
                    self.picker = Some(
                        FilePickerState::new(
                            &[],
                            &["html".to_owned(), "htm".to_owned()],
                            false,
                            false,
                        )
                        .with_purpose(
                            "Lesezeichen importieren",
                            "HTML-Export aus Safari, Chrome, Firefox oder Edge",
                        ),
                    );
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .hint_text(format!(
                            "{}  Lesezeichen durchsuchen",
                            icon::MAGNIFYING_GLASS
                        ))
                        .desired_width(220.0),
                );
            });
        });
        ui.label(
            RichText::new(format!(
                "{} Lesezeichen. Die ersten erscheinen in der Seitenleiste.",
                bookmarks.len()
            ))
            .color(theme::text_dim()),
        );
        if let Some(note) = &self.note {
            ui.label(RichText::new(note).color(theme::green()));
        }
    }

    fn list(
        &mut self,
        ui: &mut egui::Ui,
        bookmarks: &[Bookmark],
        action: &mut Option<BookmarkAction>,
    ) {
        if bookmarks.is_empty() {
            ui.label(
                RichText::new("Noch keine Lesezeichen. Der Stern in der Symbolleiste fügt die aktuelle Seite hinzu.")
                    .color(theme::text_dim()),
            );
            return;
        }
        let needle = self.filter.trim().to_lowercase();
        let filtering = !needle.is_empty();
        let mut shown = 0;
        for (i, bookmark) in bookmarks.iter().enumerate() {
            if filtering
                && !bookmark.title.to_lowercase().contains(&needle)
                && !bookmark.address.to_lowercase().contains(&needle)
            {
                continue;
            }
            shown += 1;
            if let Some((at, title, address)) = &mut self.editing
                && *at == i
            {
                let mut done = None;
                egui::Frame::new()
                    .fill(theme::field())
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        egui::Grid::new(("bookmark-edit", i))
                            .num_columns(2)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                ui.label(RichText::new("Name").color(theme::text_dim()));
                                ui.add(
                                    egui::TextEdit::singleline(title).desired_width(f32::INFINITY),
                                );
                                ui.end_row();
                                ui.label(RichText::new("Adresse").color(theme::text_dim()));
                                ui.add(
                                    egui::TextEdit::singleline(address)
                                        .desired_width(f32::INFINITY),
                                );
                                ui.end_row();
                            });
                        ui.horizontal(|ui| {
                            let valid = valid_address(address);
                            if ui
                                .add_enabled(valid, egui::Button::new("Sichern"))
                                .clicked()
                            {
                                done = Some(true);
                            }
                            if ui.button("Abbrechen").clicked() {
                                done = Some(false);
                            }
                            if !valid {
                                ui.label(
                                    RichText::new(
                                        "Adresse muss mit http://, https:// oder / beginnen",
                                    )
                                    .small()
                                    .color(theme::amber()),
                                );
                            }
                        });
                    });
                match done {
                    Some(true) => {
                        let title = title.trim();
                        let address = address.trim().to_owned();
                        *action = Some(BookmarkAction::Update(
                            i,
                            Bookmark {
                                title: if title.is_empty() {
                                    address.clone()
                                } else {
                                    title.to_owned()
                                },
                                address,
                            },
                        ));
                        self.editing = None;
                    }
                    Some(false) => self.editing = None,
                    None => {}
                }
                continue;
            }
            if let Some(a) = row(ui, i, bookmark, bookmarks.len(), filtering) {
                match a {
                    RowAction::Edit => {
                        self.editing = Some((i, bookmark.title.clone(), bookmark.address.clone()))
                    }
                    RowAction::Do(a) => *action = Some(a),
                }
            }
        }
        if shown == 0 {
            ui.label(RichText::new("Nichts gefunden.").color(theme::text_dim()));
        }
    }
}

enum RowAction {
    Edit,
    Do(BookmarkAction),
}

/// Eine Zeile: Klick öffnet, rechts Hoch/Runter, Bearbeiten, Löschen.
fn row(
    ui: &mut egui::Ui,
    i: usize,
    bookmark: &Bookmark,
    count: usize,
    filtering: bool,
) -> Option<RowAction> {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(7), theme::hover());
    }
    let painter = ui.painter();
    let glyph = if bookmark.address.starts_with('/') || bookmark.address.starts_with('~') {
        icon::FOLDER
    } else {
        icon::GLOBE
    };
    painter.text(
        rect.left_center() + egui::vec2(12.0, 0.0),
        egui::Align2::LEFT_CENTER,
        glyph,
        egui::FontId::proportional(16.0),
        theme::rust(),
    );
    let text_width = rect.width() - 190.0;
    for (text, y, size, color) in [
        (&bookmark.title, 3.0, 14.0, theme::text()),
        (&bookmark.address, 22.0, 12.0, theme::text_dim()),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.clone(),
            egui::FontId::proportional(size),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        let galley = painter.layout_job(job);
        painter.galley(rect.left_top() + egui::vec2(38.0, y), galley, color);
    }
    let mut out = None;
    if hovered {
        // Knöpfe rechts, von außen nach innen.
        let buttons: [(&str, &str, bool, Option<RowAction>); 4] = [
            (
                icon::TRASH,
                "Löschen",
                true,
                Some(RowAction::Do(BookmarkAction::Remove(i))),
            ),
            (
                icon::PENCIL_SIMPLE,
                "Bearbeiten",
                true,
                Some(RowAction::Edit),
            ),
            (
                icon::ARROW_DOWN,
                "Nach unten",
                !filtering && i + 1 < count,
                Some(RowAction::Do(BookmarkAction::Move(i, i + 1))),
            ),
            (
                icon::ARROW_UP,
                "Nach oben",
                !filtering && i > 0,
                Some(RowAction::Do(BookmarkAction::Move(i, i.saturating_sub(1)))),
            ),
        ];
        for (n, (glyph, hint, enabled, act)) in buttons.into_iter().enumerate() {
            let center = egui::pos2(rect.right() - 20.0 - n as f32 * 32.0, rect.center().y);
            let button = egui::Rect::from_center_size(center, egui::vec2(28.0, 28.0));
            let r = ui
                .interact(
                    button,
                    ui.scope_id().with(("bm", i, n)),
                    egui::Sense::click(),
                )
                .on_hover_text(hint);
            let color = if !enabled {
                theme::hairline()
            } else if r.hovered() {
                theme::rust()
            } else {
                theme::text_dim()
            };
            ui.painter().text(
                center,
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(15.0),
                color,
            );
            if enabled && r.clicked() {
                out = act;
            }
        }
    }
    if out.is_none() && response.clicked() {
        out = Some(RowAction::Do(BookmarkAction::Open(
            bookmark.address.clone(),
        )));
    }
    out
}

/// Adressen, die ein Lesezeichen haben darf: Web oder ein Ordner.
fn valid_address(address: &str) -> bool {
    let a = address.trim();
    a.starts_with("http://")
        || a.starts_with("https://")
        || a.starts_with('/')
        || a.starts_with("~/")
}

/// Liest eine Lesezeichen-Datei im Netscape-Format. Ordner werden
/// flach gelesen; nur http(s)-Adressen werden übernommen.
pub fn import_file(path: &Path) -> Result<Vec<Bookmark>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > IMPORT_FILE_LIMIT {
        return Err("Datei ist zu groß".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(parse_netscape(&String::from_utf8_lossy(&bytes)))
}

/// Findet alle `<A HREF="…">Titel</A>` in `html`.
pub fn parse_netscape(html: &str) -> Vec<Bookmark> {
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(start) = lower[pos..].find("<a ").map(|n| n + pos) {
        let Some(tag_end) = lower[start..].find('>').map(|n| n + start) else {
            break;
        };
        let tag = &html[start..tag_end];
        let close = lower[tag_end..]
            .find("</a")
            .map_or(html.len(), |n| n + tag_end);
        let title = decode_entities(strip_tags(&html[tag_end + 1..close]).trim());
        pos = close;
        let Some(href) = attribute(tag, "href") else {
            continue;
        };
        let href = decode_entities(&href);
        if !(href.starts_with("http://") || href.starts_with("https://")) {
            continue;
        }
        let title = if title.is_empty() {
            href.clone()
        } else {
            title
        };
        out.push(Bookmark {
            title: title.chars().take(300).collect(),
            address: href.chars().take(4000).collect(),
        });
        if out.len() >= BOOKMARK_LIMIT {
            break;
        }
    }
    out
}

/// Wert eines Attributs (in Anführungszeichen) aus einem Tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find(name).map(|n| n + from) {
        from = at + name.len();
        // Ganzes Wort: davor ein Leerzeichen, danach `=`.
        let before_ok = lower[..at].ends_with(|c: char| c.is_ascii_whitespace());
        let rest = lower[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let value_start = tag.len() - rest.len() + 1;
        let value = tag[value_start..].trim_start();
        let quote = value.chars().next()?;
        if quote == '"' || quote == '\'' {
            let inner = &value[1..];
            return inner.find(quote).map(|n| inner[..n].to_owned());
        }
        let end = value
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(value.len());
        return Some(value[..end].to_owned());
    }
    None
}

/// Entfernt Tags aus einem Text.
fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in text.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

/// Die üblichen HTML-Entitäten.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        // Byteweise suchen: `rest[..12]` könnte mitten in einem Umlaut enden.
        let Some(semi) = rest.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some(' '),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Fügt `new` an `existing` an, ohne Adressen doppelt aufzunehmen.
/// Gibt die Zahl der neuen Lesezeichen zurück.
pub fn merge(existing: &mut Vec<Bookmark>, new: Vec<Bookmark>) -> usize {
    let mut known: std::collections::HashSet<String> =
        existing.iter().map(|b| same_page_key(&b.address)).collect();
    let before = existing.len();
    for bookmark in new {
        if existing.len() >= BOOKMARK_LIMIT {
            break;
        }
        if known.insert(same_page_key(&bookmark.address)) {
            existing.push(bookmark);
        }
    }
    existing.len() - before
}

/// Vergleichsschlüssel: „https://docs.rs“ und „https://DOCS.rs/“ sind
/// dieselbe Seite.
fn same_page_key(address: &str) -> String {
    url::Url::parse(address.trim()).map_or_else(|_| address.trim().to_owned(), String::from)
}

/// Lesezeichen als Netscape-HTML.
pub fn export_html(bookmarks: &[Bookmark]) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <!-- Von Rusty exportiert. -->\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
         <TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
    );
    for b in bookmarks {
        out.push_str(&format!(
            "    <DT><A HREF=\"{}\">{}</A>\n",
            escape(&b.address),
            escape(&b.title)
        ));
    }
    out.push_str("</DL><p>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netscape_import() {
        let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<DL><p>
  <DT><H3>Ordner</H3>
  <DL><p>
    <DT><A HREF="https://www.rust-lang.org/" ADD_DATE="1">Rust &amp; Co</A>
    <DT><a href='https://docs.rs'>docs.rs</a>
    <DT><A HREF="javascript:alert(1)">Böse</A>
    <DT><A ICON="data:x" HREF="https://servo.org">  </A>
    <DT><A HREF="https://ex.de/?a=1&amp;b=2">&#228;&#xFC;</A>
  </DL><p>
</DL>"#;
        let b = parse_netscape(html);
        assert_eq!(b.len(), 4);
        assert_eq!(b[0].title, "Rust & Co");
        assert_eq!(b[1].address, "https://docs.rs");
        assert_eq!(b[2].title, "https://servo.org");
        assert_eq!(b[3].address, "https://ex.de/?a=1&b=2");
        assert_eq!(b[3].title, "äü");
    }

    #[test]
    fn export_und_wieder_import() {
        let list = vec![Bookmark {
            title: "A <b> & \"c\"".into(),
            address: "https://x.y/?q=1&r=2".into(),
        }];
        assert_eq!(parse_netscape(&export_html(&list)), list);
    }

    #[test]
    fn zusammenfuehren_ohne_doppelte() {
        let mut list = vec![Bookmark {
            title: "a".into(),
            address: "https://a".into(),
        }];
        let new = vec![
            Bookmark {
                title: "a2".into(),
                address: "https://a".into(),
            },
            Bookmark {
                title: "b".into(),
                address: "https://b".into(),
            },
            Bookmark {
                title: "b2".into(),
                address: "https://b".into(),
            },
            Bookmark {
                title: "a3".into(),
                address: "https://A/".into(),
            },
        ];
        assert_eq!(merge(&mut list, new), 1);
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn kaputte_eingaben() {
        for html in [
            "<a ",
            "<a href=",
            "<a href=\"x",
            "&#99999999;",
            "<A HREF=https://a.b>t",
            "&",
        ] {
            let _ = parse_netscape(html);
            let _ = decode_entities(html);
        }
        assert_eq!(decode_entities("a &unbekannt; &#x41;"), "a &unbekannt; A");
        assert_eq!(decode_entities("&äöüäöüäöü;"), "&äöüäöüäöü;");
        assert_eq!(
            parse_netscape("<a href=\"https://ä.at\">&ä€</a>")[0].title,
            "&ä€"
        );
        assert!(valid_address("https://x"));
        assert!(!valid_address("javascript:alert(1)"));
    }
}

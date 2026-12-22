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
    /// Position, bisherige Adresse (zur Kontrolle) und neuer Inhalt.
    Update(usize, String, Bookmark),
    Move(usize, usize),
    /// Ergebnis eines Imports, gelesen in einem Hintergrund-Thread.
    Imported(Result<Parsed, String>),
    Export,
}

/// Zustand der Seite.
#[derive(Default)]
pub struct BookmarksPage {
    filter: String,
    /// Eintrag, der gerade bearbeitet wird: Position, bisherige Adresse
    /// und die Felder.
    editing: Option<(usize, String, String, String)>,
    /// Offene Dateiauswahl für den Import.
    picker: Option<FilePickerState>,
    /// Ergebnis des letzten Imports oder Exports.
    pub note: Option<String>,
    /// Laufender Import: Lesen und Zerlegen einer großen Datei geschieht
    /// abseits der Oberfläche.
    importing: Option<std::sync::mpsc::Receiver<Result<Parsed, String>>>,
    /// Abgeholtes Import-Ergebnis, das noch an die App geht.
    finished: Option<BookmarkAction>,
}

impl BookmarksPage {
    /// `active`: Diese Hälfte der geteilten Ansicht hat die Tastatur.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        bookmarks: &[Bookmark],
        active: bool,
    ) -> Option<BookmarkAction> {
        // Ein fertiger Import wartet, bis ein Bild ohne andere Aktion kommt;
        // sonst ginge er neben einem Klick verloren.
        if self.finished.is_none() {
            self.finished = self.poll_import();
        }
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
            match picker.ui(ui.ctx(), id, page, "Lesezeichen-Import", active) {
                PickerOutcome::Open => {}
                PickerOutcome::Cancel => self.picker = None,
                PickerOutcome::Chosen(paths) => {
                    self.picker = None;
                    if let Some(path) = paths.into_iter().next() {
                        self.start_import(ui.ctx(), path);
                    }
                }
            }
        }
        if action.is_none() {
            action = self.finished.take();
        } else if self.finished.is_some() {
            ui.ctx().request_repaint();
        }
        action
    }

    fn start_import(&mut self, ctx: &egui::Context, path: PathBuf) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("rusty-bookmark-import".into())
            .spawn(move || {
                let _ = tx.send(import_file(&path));
                ctx.request_repaint();
            });
        match spawned {
            Ok(_) => {
                self.importing = Some(rx);
                self.note = Some("Importiere …".into());
            }
            Err(e) => self.note = Some(format!("Import fehlgeschlagen: {e}")),
        }
    }

    /// Fertigen Import abholen.
    fn poll_import(&mut self) -> Option<BookmarkAction> {
        let rx = self.importing.as_ref()?;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("Import abgebrochen".into()),
        };
        self.importing = None;
        Some(BookmarkAction::Imported(result))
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
                    .add_enabled(
                        self.importing.is_none(),
                        egui::Button::new(format!("{}  Importieren", icon::DOWNLOAD_SIMPLE)),
                    )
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
            // Umbrechen: Die Seite liegt in einer waagrechten Zeile, dort
            // würde ein langer Hinweis sonst abgeschnitten.
            ui.add(egui::Label::new(RichText::new(note).color(theme::green())).wrap());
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
        // Hat sich die Liste geändert (Löschen, Verschieben, Stern), passt
        // die gemerkte Position nicht mehr: Bearbeitung beenden, statt
        // beim Sichern ein anderes Lesezeichen zu überschreiben.
        if let Some((at, original, ..)) = &self.editing
            && bookmarks.get(*at).is_none_or(|b| b.address != *original)
        {
            self.editing = None;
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
            if let Some((at, original, title, address)) = &mut self.editing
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
                            original.clone(),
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
                        self.editing = Some((
                            i,
                            bookmark.address.clone(),
                            bookmark.title.clone(),
                            bookmark.address.clone(),
                        ))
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
pub fn valid_address(address: &str) -> bool {
    importable(address.trim())
}

/// Liest eine Lesezeichen-Datei im Netscape-Format. Ordner werden
/// flach gelesen; nur http(s)-Adressen werden übernommen.
pub fn import_file(path: &Path) -> Result<Parsed, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > IMPORT_FILE_LIMIT {
        return Err("Datei ist zu groß".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(parse_netscape(&String::from_utf8_lossy(&bytes)))
}

/// Ergebnis eines Imports.
#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    pub bookmarks: Vec<Bookmark>,
    /// Links mit Adressen, die Rusty nicht übernimmt (`javascript:`,
    /// `place:`, zu lang …).
    pub skipped: usize,
}

/// So viele Links liest der Import höchstens, bevor Duplikate entfernt
/// werden; die Grenze von [`BOOKMARK_LIMIT`] gilt erst danach.
const PARSE_LIMIT: usize = 50_000;
/// Längere Adressen werden übersprungen statt verfälscht gekürzt.
const ADDRESS_LIMIT: usize = 4000;

/// Findet alle `<A HREF="…">Titel</A>` in `html`.
pub fn parse_netscape(html: &str) -> Parsed {
    let mut out = Parsed::default();
    // Nur ASCII wird kleingeschrieben, die Byte-Positionen bleiben gleich.
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut pos = 0;
    while let Some(start) = lower[pos..].find('<').map(|n| n + pos) {
        pos = start + 1;
        // Ein `<a`, gefolgt von Leerraum (auch Zeilenumbruch) oder `>`.
        if bytes.get(start + 1) != Some(&b'a')
            || !bytes
                .get(start + 2)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
        {
            continue;
        }
        let (href, tag_end) = read_href(html, start + 2);
        let text_start = (tag_end + 1).min(html.len());
        let text_end = title_end(&lower, text_start);
        pos = text_end.max(pos);
        let Some(href) = href else {
            continue;
        };
        let href = decode_entities(href.trim());
        if !importable(&href) || href.chars().count() > ADDRESS_LIMIT {
            out.skipped += 1;
            continue;
        }
        let title = decode_entities(strip_tags(&html[text_start..text_end]).trim());
        let title = if title.is_empty() {
            href.clone()
        } else {
            title
        };
        out.bookmarks.push(Bookmark {
            title: title.chars().take(300).collect(),
            address: href,
        });
        if out.bookmarks.len() >= PARSE_LIMIT {
            break;
        }
    }
    out
}

/// Liest die Attribute eines Tags ab `from` (nach dem Tag-Namen) bis zum
/// schließenden `>` außerhalb von Anführungszeichen. Gibt den Wert von
/// `href` und die Position des `>` zurück.
fn read_href(html: &str, from: usize) -> (Option<&str>, usize) {
    let b = html.as_bytes();
    let mut i = from;
    let mut href = None;
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        if i >= b.len() || b[i] == b'>' {
            return (href, i);
        }
        let name_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'>' {
            i += 1;
        }
        let name = &html[name_start..i];
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
            let quote = b[i];
            let value_start = i + 1;
            i = value_start;
            // Ein fehlendes schließendes Anführungszeichen endet spätestens
            // am Zeilenende, statt die restliche Datei zu verschlucken.
            while i < b.len() && b[i] != quote && b[i] != b'\n' {
                i += 1;
            }
            let value = &html[value_start..i];
            i = (i + 1).min(b.len());
            value
        } else {
            let value_start = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                i += 1;
            }
            &html[value_start..i]
        };
        if href.is_none() && name.eq_ignore_ascii_case("href") {
            href = Some(value);
        }
    }
}

/// Ende des Link-Texts: `</a>`, oder der nächste Eintrag, falls das
/// schließende Tag fehlt.
fn title_end(lower: &str, from: usize) -> usize {
    // Von `<` zu `<` gehen statt jede Marke einzeln bis zum Dateiende zu
    // suchen: sonst wird eine große Datei ohne `</a>` quadratisch teuer.
    let mut at = from;
    while let Some(n) = lower[at..].find('<') {
        at += n;
        let rest = &lower[at..];
        // `</a` nur als eigenes Tag, nicht als Anfang von `</abbr>`.
        let closes_link = rest.starts_with("</a")
            && rest[3..]
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_whitespace() || b == b'>');
        let next_entry = closes_link
            || ["<dt", "<dd", "<dl", "</dl", "<h3"]
                .iter()
                .any(|m| rest.starts_with(m))
            || (rest.starts_with("<a")
                && rest[2..]
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_whitespace() || b == b'>'));
        if next_entry {
            return at;
        }
        at += 1;
    }
    lower.len()
}

/// Adressen, die der Import übernimmt: Web-Seiten und Ordner (so wie
/// Rusty sie selbst exportiert).
fn importable(address: &str) -> bool {
    let lower = address.get(..8).unwrap_or(address).to_ascii_lowercase();
    let bytes = address.as_bytes();
    // Windows: „C:\…“ oder „C:/…“ und Netzwerkpfade „\\server\…“.
    let windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || address.starts_with('/')
        || address.starts_with("~/")
        || windows_drive
        || address.starts_with("\\\\")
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
        let parsed = parse_netscape(html);
        assert_eq!(parsed.skipped, 1);
        let b = parsed.bookmarks;
        assert_eq!(b.len(), 4);
        assert_eq!(b[0].title, "Rust & Co");
        assert_eq!(b[1].address, "https://docs.rs");
        assert_eq!(b[2].title, "https://servo.org");
        assert_eq!(b[3].address, "https://ex.de/?a=1&b=2");
        assert_eq!(b[3].title, "äü");
    }

    #[test]
    fn review_funde_import() {
        // Zeilenumbruch nach <A, `>` in der Adresse, fehlendes </A>,
        // href in einem anderen Attribut, Großbuchstaben im Schema.
        let html = "<DT><A\nHREF=\"https://a.at/?x=1>2\">A</A>\n\
                    <DT><A HREF=\"https://b.at\">B ohne Ende\n\
                    <DT><A TITLE=\"x href=https://falsch\" HREF=\"HTTPS://c.at\">C</A>\n\
                    <DT><A HREF=\"https://d.at\">D</A>";
        let b = parse_netscape(html).bookmarks;
        let addresses: Vec<_> = b.iter().map(|b| b.address.as_str()).collect();
        assert_eq!(
            addresses,
            [
                "https://a.at/?x=1>2",
                "https://b.at",
                "HTTPS://c.at",
                "https://d.at"
            ]
        );
        assert_eq!(b[1].title, "B ohne Ende");
        let more = "<DT><A HREF=\"https://e.at\">E <abbr>X</abbr> Y</A>\n\
                    <DT><A HREF=\"https://f.at>F</A>\n\
                    <DT><A HREF=\"https://g.at\">G</A>";
        let b = parse_netscape(more).bookmarks;
        assert_eq!(b[0].title, "E X Y");
        assert_eq!(b.last().unwrap().address, "https://g.at");
        // Zu lange Adressen werden übersprungen, nicht gekürzt.
        let long = format!("<a href=\"https://x.at/{}\">L</a>", "a".repeat(5000));
        let parsed = parse_netscape(&long);
        assert!(parsed.bookmarks.is_empty());
        assert_eq!(parsed.skipped, 1);
        // Die Grenze von 5000 gilt nach dem Entfernen der Duplikate.
        let mut many = String::new();
        for _ in 0..BOOKMARK_LIMIT {
            many.push_str("<a href=\"https://same.at\">s</a>");
        }
        many.push_str("<a href=\"https://neu.at\">n</a>");
        let mut list = Vec::new();
        assert_eq!(merge(&mut list, parse_netscape(&many).bookmarks), 2);
    }

    #[test]
    fn export_und_wieder_import() {
        let list = vec![
            Bookmark {
                title: "A <b> & \"c\"".into(),
                address: "https://x.y/?q=1&r=2".into(),
            },
            Bookmark {
                title: "Projekte".into(),
                address: "/Users/ich/Projekte".into(),
            },
        ];
        assert_eq!(parse_netscape(&export_html(&list)).bookmarks, list);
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
            parse_netscape("<a href=\"https://ä.at\">&ä€</a>").bookmarks[0].title,
            "&ä€"
        );
        assert!(valid_address("https://x"));
        assert!(valid_address("HTTPS://x"));
        assert!(valid_address("C:\\Users\\ich"));
        assert!(valid_address("\\\\server\\share"));
        assert!(!valid_address("C:"));
        assert!(!valid_address("javascript:alert(1)"));
    }
}

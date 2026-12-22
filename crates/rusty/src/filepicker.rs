//! Dateiauswahl für Uploads aus Webseiten (`<input type=file>`).
//!
//! Servo fragt über `EmbedderControl::FilePicker` nach Dateien. Statt eines
//! Systemdialogs zeigt Rusty ein eigenes Sheet im Stil des macOS-Öffnen-
//! Dialogs, gebaut aus den Bausteinen des eingebauten Explorers.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;

use crate::explorer::{self, Entry};
use crate::theme;

thread_local! {
    /// Zuletzt benutzter Ordner; die nächste Auswahl beginnt dort.
    static LAST_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Art eines Eintrags, nach Auflösen symbolischer Links.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Dir,
    /// Reguläre Datei; nur diese lassen sich hochladen.
    File,
    /// Gerät, FIFO, Socket oder kaputter Link: nie wählbar.
    Other,
}

/// Ein Eintrag der Dateiauswahl.
struct Item {
    name: String,
    path: PathBuf,
    kind: Kind,
    size: u64,
}

impl Item {
    fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }
}

/// Bestimmt die Art von `path`. Symlinks werden aufgelöst: ein Link auf
/// einen Ordner ist ein Ordner (zum Hineinwechseln), nie eine „Datei“, die
/// beim Hochladen einen ganzen Ordner mitnähme.
fn kind_of(path: &Path) -> (Kind, u64) {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => (Kind::Dir, 0),
        Ok(m) if m.is_file() => (Kind::File, m.len()),
        _ => (Kind::Other, 0),
    }
}

fn to_items(entries: Vec<Entry>) -> Vec<Item> {
    entries
        .into_iter()
        .filter(|e| !e.hidden)
        .map(|e| {
            let (kind, size) = kind_of(&e.path);
            Item {
                name: e.name,
                path: e.path,
                kind,
                size,
            }
        })
        .collect()
}

type Listing = (PathBuf, Result<Vec<Item>, String>);

/// Zustand der offenen Dateiauswahl.
pub struct FilePickerState {
    dir: PathBuf,
    entries: Vec<Item>,
    loading: Option<Receiver<Listing>>,
    error: Option<String>,
    /// Ausgewählte Pfade in der Reihenfolge der Auswahl.
    selected: Vec<PathBuf>,
    /// Ausgangspunkt für Shift-Klick.
    anchor: Option<PathBuf>,
    filter: String,
    /// Erlaubte Endungen klein und ohne Punkt; leer = alle.
    accept: Vec<String>,
    multiple: bool,
    directory: bool,
    /// Zuvor besuchte Ordner für „Zurück“.
    back: Vec<PathBuf>,
    /// Ordner, deren Upload noch bestätigt werden muss.
    confirm: Option<Vec<PathBuf>>,
    /// Hinweis nach einer abgelehnten Wahl.
    error_note: Option<String>,
    /// Überschrift und Zusatz statt „Datei hochladen … angefragt von …“,
    /// wenn Rusty selbst eine Datei braucht (etwa für einen Import).
    purpose: Option<(String, String)>,
}

/// Ergebnis eines Bildes mit offener Dateiauswahl.
pub enum PickerOutcome {
    Open,
    Chosen(Vec<PathBuf>),
    Cancel,
}

impl FilePickerState {
    /// `current` sind die bisher gewählten Dateien des Feldes, `accept` die
    /// Endungen aus dem `accept`-Attribut.
    pub fn new(current: &[PathBuf], accept: &[String], multiple: bool, directory: bool) -> Self {
        let start = current
            .first()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .filter(|p| p.is_dir())
            .or_else(|| LAST_DIR.with(|d| d.borrow().clone()).filter(|p| p.is_dir()))
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut state = Self {
            dir: start.clone(),
            entries: Vec::new(),
            loading: None,
            error: None,
            selected: current.to_vec(),
            anchor: None,
            filter: String::new(),
            accept: normalize_accept(accept),
            multiple,
            directory,
            back: Vec::new(),
            confirm: None,
            error_note: None,
            purpose: None,
        };
        let selected = std::mem::take(&mut state.selected);
        state.load(start);
        state.selected = selected;
        state
    }

    fn load(&mut self, dir: PathBuf) {
        let (tx, rx) = mpsc::channel();
        let target = dir.clone();
        std::thread::spawn(move || {
            let listing = explorer::read_dir(&target).map(to_items);
            let _ = tx.send((target, listing));
        });
        self.dir = dir;
        self.loading = Some(rx);
        self.error = None;
        // Nichts aus dem alten Ordner darf wählbar bleiben, bis der neue da ist.
        self.entries.clear();
        self.selected.clear();
        self.anchor = None;
        self.confirm = None;
    }

    fn navigate(&mut self, dir: PathBuf) {
        if dir != self.dir {
            self.back.push(self.dir.clone());
        }
        self.selected.clear();
        self.anchor = None;
        self.filter.clear();
        self.load(dir);
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.loading else {
            return;
        };
        match rx.try_recv() {
            Ok((dir, result)) => {
                self.loading = None;
                if dir != self.dir {
                    return;
                }
                match result {
                    Ok(mut entries) => {
                        sort_entries(&mut entries);
                        self.entries = entries;
                    }
                    Err(err) => {
                        self.entries.clear();
                        self.error = Some(err);
                    }
                }
            }
            Err(TryRecvError::Empty) => ctx.request_repaint(),
            Err(TryRecvError::Disconnected) => {
                self.loading = None;
                self.error = Some("Ordner konnte nicht gelesen werden".to_owned());
            }
        }
    }

    /// Lässt sich der Eintrag anklicken (Ordner zum Öffnen oder Wählen,
    /// passende reguläre Dateien)?
    fn selectable(&self, entry: &Item) -> bool {
        match entry.kind {
            Kind::Dir => true,
            Kind::File => !self.directory && accepts(&entry.name, &self.accept),
            Kind::Other => false,
        }
    }

    /// Darf der Eintrag als Ergebnis zurückgegeben werden?
    fn returnable(&self, entry: &Item) -> bool {
        match entry.kind {
            Kind::Dir => self.directory,
            Kind::File => !self.directory && accepts(&entry.name, &self.accept),
            Kind::Other => false,
        }
    }

    /// Indizes der sichtbaren Einträge (Filterfeld).
    fn visible(&self) -> Vec<usize> {
        visible_entries(&self.entries, &self.filter)
    }

    /// Klick auf Eintrag `index` mit den gedrückten Sondertasten.
    fn click(&mut self, index: usize, command: bool, shift: bool) {
        self.error_note = None;
        let path = self.entries[index].path.clone();
        if self.multiple
            && shift
            && let Some(anchor) = &self.anchor
        {
            let visible = self.visible();
            let from = visible
                .iter()
                .position(|i| self.entries[*i].path == *anchor);
            let to = visible.iter().position(|i| *i == index);
            if let (Some(a), Some(b)) = (from, to) {
                let (a, b) = (a.min(b), a.max(b));
                self.selected = visible[a..=b]
                    .iter()
                    .map(|i| &self.entries[*i])
                    .filter(|e| self.returnable(e))
                    .map(|e| e.path.clone())
                    .collect();
                return;
            }
        }
        if self.multiple && command {
            if let Some(pos) = self.selected.iter().position(|p| *p == path) {
                self.selected.remove(pos);
            } else {
                self.selected.push(path.clone());
            }
        } else {
            self.selected = vec![path.clone()];
        }
        self.anchor = Some(path);
    }

    /// Was „Öffnen“ jetzt zurückgäbe; `None`, wenn noch nichts passt.
    /// Zählt nur, was gerade sichtbar und ausdrücklich markiert ist; ein
    /// Ordner wird nie stillschweigend (etwa der geöffnete) freigegeben.
    fn choice(&self) -> Option<Vec<PathBuf>> {
        if self.loading.is_some() {
            return None;
        }
        let visible = self.visible();
        let chosen: Vec<PathBuf> = self
            .selected
            .iter()
            .filter(|p| {
                visible
                    .iter()
                    .map(|i| &self.entries[*i])
                    .find(|e| e.path == **p)
                    .is_some_and(|e| self.returnable(e))
            })
            .cloned()
            .collect();
        (!chosen.is_empty()).then_some(chosen)
    }

    /// Ein einzelner markierter Ordner, den Enter öffnen würde.
    fn selected_folder(&self) -> Option<PathBuf> {
        match self.selected.as_slice() {
            [one]
                if !self.directory && self.entries.iter().any(|e| e.path == *one && e.is_dir()) =>
            {
                Some(one.clone())
            }
            _ => None,
        }
    }

    /// Prüft die Wahl unmittelbar vor der Übergabe noch einmal auf der
    /// Platte: Eine Datei kann inzwischen ein Ordner oder Link geworden sein.
    /// Ordner gehen erst nach einer Rückfrage hinaus.
    fn finish(&mut self, paths: Vec<PathBuf>) -> PickerOutcome {
        let want = if self.directory {
            Kind::Dir
        } else {
            Kind::File
        };
        if let Some(bad) = paths.iter().find(|p| kind_of(p).0 != want) {
            self.error_note = Some(format!(
                "{} hat sich geändert, bitte neu wählen",
                bad.file_name().unwrap_or_default().to_string_lossy()
            ));
            self.load(self.dir.clone());
            return PickerOutcome::Open;
        }
        if self.directory && self.confirm.as_ref() != Some(&paths) {
            self.confirm = Some(paths);
            return PickerOutcome::Open;
        }
        LAST_DIR.with(|d| *d.borrow_mut() = Some(self.dir.clone()));
        PickerOutcome::Chosen(paths)
    }

    /// Für eine Auswahl, die Rusty selbst braucht: eigene Überschrift.
    pub fn with_purpose(mut self, title: &str, detail: &str) -> Self {
        self.purpose = Some((title.to_owned(), detail.to_owned()));
        self
    }

    /// Zeichnet die Auswahl als Sheet oben über der Seite `page`.
    /// `keyboard`: Nur die aktive Hälfte der geteilten Ansicht nimmt
    /// Pfeile, Enter und Escape an.
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        page: egui::Rect,
        host: &str,
        keyboard: bool,
    ) -> PickerOutcome {
        self.poll(ctx);
        // Vor dem Zeichnen merken, ob ein Textfeld die Tastatur hatte: Ein
        // Enter im Filterfeld gibt den Fokus noch im selben Bild ab und
        // soll dann nicht auch noch die Auswahl bestätigen.
        let field_had_focus = ctx.memory(|m| m.focused()).is_some();
        ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, id.with("dim")))
            .rect_filled(page, 0.0, egui::Color32::from_black_alpha(70));
        let width = 680.0_f32.min(page.width() - 24.0);
        let height = 440.0_f32.min(page.height() - 24.0);
        let mut outcome = PickerOutcome::Open;
        let mut go_to: Option<PathBuf> = None;
        let (command, shift) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift));

        egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(page.center().x - width / 2.0, page.top() + 8.0))
            .show(ctx, |ui| {
                popup_frame().show(ui, |ui| {
                    ui.set_width(width - 28.0);
                    // Kopf: was gewählt wird und für wen.
                    let what = match (&self.purpose, self.directory, self.multiple) {
                        (Some((title, _)), _, _) => title.as_str(),
                        (None, true, _) => "Ordner hochladen",
                        (None, false, true) => "Dateien hochladen",
                        (None, false, false) => "Datei hochladen",
                    };
                    let detail = match &self.purpose {
                        Some((_, detail)) => detail.clone(),
                        None => format!("angefragt von der Seite in diesem Tab ({host})"),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(what).strong().size(14.0));
                        ui.label(RichText::new(detail).size(11.5).color(theme::text_dim()));
                    });
                    ui.add_space(6.0);
                    if let Some(paths) = self.confirm.clone() {
                        self.confirm_ui(ui, &paths, &mut outcome);
                    } else {
                        ui.add_space(6.0);
                        // Werkzeugleiste: Zurück, Hoch, Pfad, Filter.
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    !self.back.is_empty(),
                                    egui::Button::new(icon::CARET_LEFT),
                                )
                                .on_hover_text("Zurück")
                                .clicked()
                                && let Some(prev) = self.back.pop()
                            {
                                self.selected.clear();
                                self.filter.clear();
                                self.load(prev);
                            }
                            let parent = self.dir.parent().map(Path::to_path_buf);
                            if ui
                                .add_enabled(parent.is_some(), egui::Button::new(icon::ARROW_UP))
                                .on_hover_text("Übergeordneter Ordner")
                                .clicked()
                            {
                                go_to = parent;
                            }
                            ui.label(
                                RichText::new(format!(
                                    "{} {}",
                                    icon::FOLDER,
                                    display_dir(&self.dir)
                                ))
                                .color(theme::text()),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.filter)
                                            .hint_text(format!(
                                                "{} Filtern",
                                                icon::MAGNIFYING_GLASS
                                            ))
                                            .desired_width(160.0),
                                    );
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.separator();
                        let body = height - 140.0;
                        let size = egui::vec2(ui.available_width(), body);
                        ui.allocate_ui_with_layout(
                            size,
                            egui::Layout::left_to_right(egui::Align::Min),
                            |ui| {
                                ui.set_max_height(body);
                                // Orte wie in der Seitenleiste des Explorers.
                                ui.vertical(|ui| {
                                    ui.set_width(150.0);
                                    ui.set_min_height(body);
                                    ui.label(
                                        RichText::new("Orte").size(11.0).color(theme::text_dim()),
                                    );
                                    for (glyph, name, dir) in explorer::places() {
                                        let current = dir == self.dir;
                                        if ui
                                            .selectable_label(current, format!("{glyph}  {name}"))
                                            .clicked()
                                        {
                                            go_to = Some(dir);
                                        }
                                    }
                                });
                                ui.separator();
                                ui.vertical(|ui| {
                                    ui.set_min_height(body);
                                    self.list_ui(
                                        ui,
                                        body,
                                        command,
                                        shift,
                                        &mut go_to,
                                        &mut outcome,
                                    );
                                });
                            },
                        );
                        ui.separator();
                        // Fuß: Zusammenfassung, Abbrechen, Öffnen.
                        ui.horizontal(|ui| {
                            let summary = match self.selected.len() {
                                _ if self.error_note.is_some() => {
                                    self.error_note.clone().unwrap_or_default()
                                }
                                0 if self.directory => {
                                    "Ordner markieren, der hochgeladen werden soll".to_owned()
                                }
                                0 => self.accept_text(),
                                1 => self.selected[0]
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default(),
                                n => format!("{n} ausgewählt"),
                            };
                            ui.label(RichText::new(summary).size(12.0).color(theme::text_dim()));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let choice = self.choice();
                                    let open = ui.add_enabled(
                                        choice.is_some(),
                                        egui::Button::new(
                                            RichText::new("Öffnen").color(egui::Color32::WHITE),
                                        )
                                        .fill(theme::rust())
                                        .min_size(egui::vec2(80.0, 26.0)),
                                    );
                                    if open.clicked()
                                        && let Some(paths) = choice
                                    {
                                        outcome = self.finish(paths);
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new("Abbrechen")
                                                .min_size(egui::vec2(80.0, 26.0)),
                                        )
                                        .clicked()
                                    {
                                        outcome = PickerOutcome::Cancel;
                                    }
                                },
                            );
                        });
                    }
                });
            });

        // Tastatur: Pfeile bewegen die Auswahl, Enter öffnet, Escape bricht ab.
        let (up, down, enter, escape) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        // Nur wenn kein Textfeld (Filter, Adressleiste …) die Tastatur hat:
        // sonst bestätigte ein Enter dort ungewollt den Upload.
        // Und nur in der aktiven Hälfte der geteilten Ansicht.
        let keyboard_free = keyboard && !field_had_focus && ctx.memory(|m| m.focused()).is_none();
        let (up, down, enter, escape) = (
            up && keyboard_free,
            down && keyboard_free,
            enter && keyboard_free,
            escape && keyboard,
        );
        if (up || down) && self.confirm.is_none() {
            let visible = self.visible();
            let current = self
                .selected
                .last()
                .and_then(|p| visible.iter().position(|i| self.entries[*i].path == *p));
            let next = match (current, down) {
                (None, _) => 0,
                (Some(c), true) => (c + 1).min(visible.len().saturating_sub(1)),
                (Some(c), false) => c.saturating_sub(1),
            };
            if let Some(&index) = visible.get(next) {
                self.click(index, false, false);
            }
        }
        if escape && self.confirm.is_some() {
            self.confirm = None;
        } else if escape {
            outcome = PickerOutcome::Cancel;
        } else if enter && matches!(outcome, PickerOutcome::Open) {
            if let Some(paths) = self.confirm.clone() {
                outcome = self.finish(paths);
            } else if let Some(folder) = self.selected_folder() {
                go_to = Some(folder);
            } else if let Some(paths) = self.choice() {
                outcome = self.finish(paths);
            }
        }
        if let Some(dir) = go_to
            && matches!(outcome, PickerOutcome::Open)
        {
            self.navigate(dir);
        }
        outcome
    }

    fn list_ui(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        command: bool,
        shift: bool,
        go_to: &mut Option<PathBuf>,
        outcome: &mut PickerOutcome,
    ) {
        if self.loading.is_some() && self.entries.is_empty() {
            ui.label(RichText::new("Lädt…").color(theme::text_dim()));
            return;
        }
        if let Some(err) = &self.error {
            ui.label(
                RichText::new(format!("Kann nicht geöffnet werden: {err}")).color(theme::amber()),
            );
            return;
        }
        let visible = self.visible();
        if visible.is_empty() {
            ui.label(RichText::new("Keine Einträge").color(theme::text_dim()));
            return;
        }
        let mut clicked = None;
        let mut double = None;
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, false])
            .show_rows(ui, 24.0, visible.len(), |ui, range| {
                for &index in &visible[range] {
                    let entry = &self.entries[index];
                    let enabled = self.selectable(entry);
                    let selected = self.selected.contains(&entry.path);
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 24.0),
                        egui::Sense::click(),
                    );
                    if selected {
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(5), theme::rust());
                    } else if response.hovered() {
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(5), theme::hover());
                    }
                    let color = if selected {
                        egui::Color32::WHITE
                    } else if enabled {
                        theme::text()
                    } else {
                        theme::text_dim().gamma_multiply(0.55)
                    };
                    let glyph = if entry.is_dir() {
                        icon::FOLDER
                    } else {
                        icon::FILE
                    };
                    let glyph_color = if entry.is_dir() && !selected {
                        theme::rust()
                    } else {
                        color
                    };
                    let painter = ui.painter();
                    painter.text(
                        rect.left_center() + egui::vec2(8.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        glyph,
                        egui::FontId::proportional(14.0),
                        glyph_color,
                    );
                    painter.text(
                        rect.left_center() + egui::vec2(30.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        &entry.name,
                        egui::FontId::proportional(13.0),
                        color,
                    );
                    if entry.kind == Kind::File {
                        painter.text(
                            rect.right_center() - egui::vec2(10.0, 0.0),
                            egui::Align2::RIGHT_CENTER,
                            explorer::format_size(entry.size),
                            egui::FontId::proportional(11.5),
                            if selected { color } else { theme::text_dim() },
                        );
                    }
                    if response.double_clicked() {
                        double = Some(index);
                    } else if response.clicked() && enabled {
                        clicked = Some(index);
                    }
                }
            });
        if let Some(index) = clicked {
            self.click(index, command, shift);
        }
        if let Some(index) = double {
            let entry = &self.entries[index];
            if entry.is_dir() {
                *go_to = Some(entry.path.clone());
            } else if self.returnable(entry) {
                let path = entry.path.clone();
                *outcome = self.finish(vec![path]);
            }
        }
    }

    /// Rückfrage vor dem Hochladen ganzer Ordner.
    fn confirm_ui(&mut self, ui: &mut egui::Ui, paths: &[PathBuf], outcome: &mut PickerOutcome) {
        ui.add_space(8.0);
        for path in paths {
            ui.label(
                RichText::new(format!("{} {}", icon::FOLDER, display_dir(path)))
                    .strong()
                    .size(14.0),
            );
        }
        ui.add_space(6.0);
        ui.label(
            "Der Ordner wird mit allen Unterordnern übergeben, auch mit versteckten \
             Dateien. Die Seite kann alles darin lesen.",
        );
        let sensitive = paths.iter().any(|p| {
            p.parent().is_none() || dirs::home_dir().is_some_and(|h| h == *p || h.starts_with(p))
        });
        if sensitive {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "{} Das ist dein Benutzerordner oder liegt darüber.",
                    icon::WARNING
                ))
                .color(theme::amber()),
            );
        }
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Hochladen").color(egui::Color32::WHITE))
                        .fill(theme::rust())
                        .min_size(egui::vec2(90.0, 26.0)),
                )
                .clicked()
            {
                *outcome = self.finish(paths.to_vec());
            }
            if ui
                .add(egui::Button::new("Zurück").min_size(egui::vec2(80.0, 26.0)))
                .clicked()
            {
                self.confirm = None;
            }
        });
    }

    fn accept_text(&self) -> String {
        if self.accept.is_empty() {
            "Datei wählen".to_owned()
        } else {
            let list: Vec<String> = self.accept.iter().map(|e| format!(".{e}")).collect();
            format!("Erlaubt: {}", list.join(", "))
        }
    }
}

/// Rahmen wie bei den übrigen Popups über der Seite.
fn popup_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::chrome())
        .stroke(egui::Stroke::new(1.0, theme::hairline()))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(14.0)
        .shadow(egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: egui::Color32::from_black_alpha(100),
        })
}

/// Endungen aus Servos Filter: klein, ohne führenden Punkt, ohne Leere.
fn normalize_accept(patterns: &[String]) -> Vec<String> {
    let mut out: Vec<String> = patterns
        .iter()
        .map(|p| p.trim().trim_start_matches('.').to_lowercase())
        .filter(|p| !p.is_empty() && p != "*")
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Passt der Dateiname zum Filter der Seite?
fn accepts(name: &str, accept: &[String]) -> bool {
    if accept.is_empty() {
        return true;
    }
    let lower = name.to_lowercase();
    accept.iter().any(|ext| {
        lower
            .strip_suffix(ext.as_str())
            .is_some_and(|stem| stem.ends_with('.') && stem.len() > 1)
    })
}

/// Ordner zuerst, sonst natürlich nach Namen.
fn sort_entries(entries: &mut [Item]) {
    entries.sort_by(|a, b| {
        b.is_dir()
            .cmp(&a.is_dir())
            .then_with(|| explorer::natural_cmp(&a.name, &b.name))
    });
}

/// Indizes der Einträge, deren Name den Filtertext enthält.
fn visible_entries(entries: &[Item], filter: &str) -> Vec<usize> {
    let needle = filter.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| needle.is_empty() || e.name.to_lowercase().contains(&needle))
        .map(|(i, _)| i)
        .collect()
}

/// Ordner für die Anzeige, mit `~` für den Benutzerordner.
fn display_dir(dir: &Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = dir.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", rest.display())
        };
    }
    dir.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool) -> Item {
        Item {
            name: name.to_owned(),
            path: PathBuf::from("/x").join(name),
            kind: if is_dir { Kind::Dir } else { Kind::File },
            size: 0,
        }
    }

    #[test]
    fn filter_der_seite_nach_endung() {
        let accept = normalize_accept(&[".PNG".into(), "jpg".into(), "".into(), "jpg".into()]);
        assert_eq!(accept, vec!["jpg", "png"]);
        assert!(accepts("Urlaub.JPG", &accept));
        assert!(accepts("a.png", &accept));
        assert!(!accepts("notizen.txt", &accept));
        // Nur die Endung zählt, nicht ein Name, der so heißt.
        assert!(!accepts("png", &accept));
        assert!(!accepts("bildpng", &accept));
        assert!(accepts("egal.xyz", &[]));
    }

    #[test]
    fn ordner_zuerst_und_natuerlich_sortiert() {
        let mut entries = vec![
            entry("b10.txt", false),
            entry("b2.txt", false),
            entry("Zeug", true),
            entry("alt", true),
        ];
        sort_entries(&mut entries);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["alt", "Zeug", "b2.txt", "b10.txt"]);
        assert_eq!(visible_entries(&entries, "B1"), vec![3]);
    }

    #[test]
    fn mehrfachauswahl_mit_shift_und_cmd() {
        let mut state = FilePickerState {
            dir: PathBuf::from("/x"),
            entries: vec![
                entry("ordner", true),
                entry("a.png", false),
                entry("b.txt", false),
                entry("c.png", false),
            ],
            loading: None,
            error: None,
            selected: Vec::new(),
            anchor: None,
            filter: String::new(),
            accept: vec!["png".into()],
            multiple: true,
            directory: false,
            back: Vec::new(),
            confirm: None,
            error_note: None,
            purpose: None,
        };
        state.click(1, false, false);
        state.click(3, false, true);
        // b.txt passt nicht zum Filter und bleibt draußen.
        assert_eq!(
            state.selected,
            vec![PathBuf::from("/x/a.png"), PathBuf::from("/x/c.png")]
        );
        state.click(1, true, false);
        assert_eq!(state.choice(), Some(vec![PathBuf::from("/x/c.png")]));
        // Ein markierter Ordner ist keine Datei zum Hochladen.
        state.click(0, false, false);
        assert_eq!(state.choice(), None);
        assert_eq!(state.selected_folder(), Some(PathBuf::from("/x/ordner")));
        // Weggefilterte Dateien zählen nicht mit.
        state.click(1, false, false);
        state.click(3, true, false);
        state.filter = "c.".into();
        assert_eq!(state.choice(), Some(vec![PathBuf::from("/x/c.png")]));
        // Geräte, FIFOs und kaputte Links sind nie wählbar.
        state.entries[2].kind = Kind::Other;
        state.accept.clear();
        assert!(!state.selectable(&state.entries[2]));
    }

    #[test]
    fn symlink_auf_ordner_ist_keine_datei() {
        let dir = std::env::temp_dir().join(format!("rusty-picker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("geheim")).unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("geheim"), dir.join("link.txt")).unwrap();
        assert_eq!(kind_of(&dir.join("a.txt")).0, Kind::File);
        assert_eq!(kind_of(&dir.join("geheim")).0, Kind::Dir);
        #[cfg(unix)]
        assert_eq!(kind_of(&dir.join("link.txt")).0, Kind::Dir);
        assert_eq!(kind_of(&dir.join("fehlt")).0, Kind::Other);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

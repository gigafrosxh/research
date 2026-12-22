//! Datei-Explorer.
//!
//! Grundregel nach dem Vorbild von rustyfiles: Die Oberfläche wartet nie auf
//! die Festplatte. Ordner werden in einem eigenen Thread gelesen und das
//! Ergebnis per Kanal abgeholt.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Instant, SystemTime};

use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular as icon;

use crate::fileops::{self, Clip};
use crate::{git, tags, theme};

/// Ein Eintrag in einem Ordner.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    /// Git-Status wie bei `git status --short`, z. B. `M`, `A` oder `?`.
    pub git: Option<char>,
}

/// Ergebnis eines Lesevorgangs im Hintergrund.
struct Listing {
    path: PathBuf,
    entries: Result<Vec<Entry>, String>,
    branch: Option<String>,
    took_ms: u128,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Size,
    Modified,
}

/// Ein Tab mit einem Ordner.
pub struct ExplorerTab {
    pub path: PathBuf,
    entries: Vec<Entry>,
    error: Option<String>,
    branch: Option<String>,
    loading: Option<Receiver<Listing>>,
    took_ms: u128,
    /// Ausgewählter Eintrag, als Pfad gemerkt, damit Sortieren und Filtern
    /// die Auswahl nicht auf eine andere Datei verschieben.
    selected: Option<PathBuf>,
    /// Weitere ausgewählte Einträge (Cmd- oder Shift-Klick).
    extra: HashSet<PathBuf>,
    /// Ausgangspunkt für Shift-Klick.
    anchor: Option<PathBuf>,
    filter: String,
    /// Filter durchsucht auch alle Unterordner.
    deep: bool,
    /// Berechnete Ordnergrößen („Größe berechnen“).
    dir_sizes: crate::dir_size::DirSizes,
    deep_search: Option<crate::deep_search::DeepSearch>,
    /// Ausgewählter Treffer der Unterordner-Suche.
    deep_selected: Option<PathBuf>,
    /// Filterfeld soll den Fokus bekommen (Cmd+F).
    filter_focus: bool,
    /// Hatte das Filterfeld im letzten Bild den Fokus?
    filter_had_focus: bool,
    pub(crate) show_hidden: bool,
    sort_by: SortBy,
    sort_desc: bool,
    history: Vec<PathBuf>,
    future: Vec<PathBuf>,
    preview: Option<Preview>,
    /// Tastatur auswerten? In der geteilten Ansicht nur die aktive Hälfte,
    /// sonst löschte Entf in beiden Explorern.
    pub keyboard: bool,
    /// Zähler der Vorschau-Aufträge dieses Tabs; nur der neueste wird
    /// fertig gelesen. Pro Tab, damit eine Vorschau in einem anderen Tab
    /// diese nicht abbricht.
    preview_generation: std::sync::Arc<AtomicU64>,
    /// Eintrag, der gerade umbenannt wird, mit dem bisher getippten Namen.
    renaming: Option<Renaming>,
    /// Laufende Dateioperation im Hintergrund.
    op: Option<Receiver<OpResult>>,
    /// Nach dem nächsten Einlesen auswählen (z. B. der neue Ordner).
    pending_select: Option<PathBuf>,
    /// Nach dem nächsten Einlesen den ausgewählten Eintrag umbenennen.
    pending_rename: bool,
    /// Meldung der letzten Operation, mit Zeitpunkt; `true` = Fehler.
    message: Option<(String, bool, Instant)>,
    /// Raster statt Liste.
    pub(crate) grid: bool,
    /// Spalten im Raster beim letzten Zeichnen (für Pfeil hoch/runter).
    grid_columns: usize,
    thumbs: Thumbnails,
}

/// Miniaturen für das Raster: im Hintergrund erzeugt, im Speicher gemerkt.
/// Schlüssel einer Miniatur: Pfad und Änderungszeit. Ein ersetztes Bild
/// bekommt so eine neue Miniatur statt der alten.
type ThumbKey = (PathBuf, Option<SystemTime>);

struct Thumbnails {
    textures: std::collections::HashMap<ThumbKey, Option<egui::TextureHandle>>,
    requests: Option<mpsc::Sender<ThumbKey>>,
    results: Option<Receiver<(ThumbKey, Option<egui::ColorImage>)>>,
}

/// Kantenlänge einer Miniatur in Pixeln.
const THUMB_PX: u32 = 160;
/// So viele Miniaturen bleiben höchstens im Speicher.
const THUMB_LIMIT: usize = 400;

impl Thumbnails {
    fn new() -> Self {
        Self {
            textures: std::collections::HashMap::new(),
            requests: None,
            results: None,
        }
    }

    /// Miniatur für `path`, falls fertig; sonst wird sie angefordert.
    fn get(&mut self, ctx: &egui::Context, entry: &Entry) -> Option<egui::TextureHandle> {
        self.poll(ctx);
        let key = (entry.path.clone(), entry.modified);
        if let Some(t) = self.textures.get(&key) {
            return t.clone();
        }
        if self.textures.len() >= THUMB_LIMIT {
            self.textures.clear();
        }
        // Platzhalter, damit nicht jedes Bild erneut anfragt.
        self.textures.insert(key.clone(), None);
        let tx = self.requests.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<ThumbKey>();
            let (done_tx, done_rx) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                for key in rx {
                    let image = thumbnail(&key.0);
                    if done_tx.send((key, image)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
            self.results = Some(done_rx);
            tx
        });
        let _ = tx.send(key);
        None
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.results else { return };
        for (key, image) in rx.try_iter() {
            // Nur angefragte Miniaturen übernehmen: Wurde der Speicher
            // inzwischen geleert, fällt ein spätes Ergebnis weg, statt die
            // Grenze zu umgehen.
            let Some(slot) = self.textures.get_mut(&key) else {
                continue;
            };
            *slot = image.map(|img| {
                ctx.load_texture(
                    format!("thumb:{}", key.0.display()),
                    img,
                    egui::TextureOptions::LINEAR,
                )
            });
        }
    }
}

/// Kleines Vorschaubild; `None` bei Fehlern oder zu großen Bildern.
fn thumbnail(path: &Path) -> Option<egui::ColorImage> {
    let meta = std::fs::metadata(path).ok()?;
    // Nur normale Dateien: Eine Pipe namens „bild.png“ würde beim Lesen
    // den Thread und damit alle weiteren Miniaturen blockieren.
    if !meta.is_file() || meta.len() > PREVIEW_IMAGE_LIMIT {
        return None;
    }
    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let (w, h) = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if u64::from(w) * u64::from(h) > PREVIEW_MAX_PIXELS {
        return None;
    }
    let rgba = reader
        .decode()
        .ok()?
        .thumbnail(THUMB_PX, THUMB_PX)
        .to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

struct Renaming {
    path: PathBuf,
    name: String,
    focus: bool,
}

/// Ergebnis einer Dateioperation.
struct OpResult {
    result: Result<String, String>,
    select: Option<PathBuf>,
    rename: bool,
}

/// Wie lange eine Meldung sichtbar bleibt.
const MESSAGE_SECS: u64 = 6;

/// Inhalt des Vorschau-Panels (Leertaste, wie Quick Look).
struct Preview {
    entry: Entry,
    /// `None`, solange die Datei noch im Hintergrund gelesen wird.
    text: Option<Result<PreviewData, String>>,
    pending: Option<Receiver<Result<PreviewData, String>>>,
    /// Textur eines Bildes, sobald es auf der Grafikkarte liegt.
    texture: Option<egui::TextureHandle>,
    /// Gefärbter Quelltext, zusammen mit der Textfarbe, für die er gebaut
    /// wurde (wechselt das Design, wird neu gefärbt).
    code: Option<(egui::Color32, egui::text::LayoutJob)>,
    /// Markdown-Blöcke, falls die Datei Markdown ist.
    markdown: Option<Vec<crate::highlight::Block>>,
    /// Markdown als Quelltext statt formatiert zeigen.
    raw: bool,
}

/// Gelesener Inhalt für die Vorschau.
enum PreviewData {
    Text(String),
    /// Verkleinertes Bild und Originalgröße in Pixeln.
    Image(egui::ColorImage, [u32; 2]),
}

/// Längste Kante eines Vorschaubilds in Pixeln.
const PREVIEW_PX: u32 = 1024;
/// Bilder mit mehr Pixeln werden nicht dekodiert (etwa 50 Megapixel).
const PREVIEW_MAX_PIXELS: u64 = 50_000_000;
/// Größere Bilddateien werden nicht für die Vorschau dekodiert.
const PREVIEW_IMAGE_LIMIT: u64 = 64 * 1024 * 1024;

impl ExplorerTab {
    pub fn new(ctx: &egui::Context, path: PathBuf) -> Self {
        let mut tab = Self {
            path: path.clone(),
            entries: Vec::new(),
            error: None,
            branch: None,
            loading: None,
            took_ms: 0,
            selected: None,
            extra: HashSet::new(),
            anchor: None,
            filter: String::new(),
            deep: false,
            dir_sizes: Default::default(),
            deep_search: None,
            deep_selected: None,
            filter_focus: false,
            filter_had_focus: false,
            show_hidden: false,
            sort_by: SortBy::Name,
            sort_desc: false,
            history: Vec::new(),
            future: Vec::new(),
            preview: None,
            keyboard: true,
            preview_generation: std::sync::Arc::new(AtomicU64::new(0)),
            renaming: None,
            op: None,
            pending_select: None,
            pending_rename: false,
            message: None,
            grid: false,
            grid_columns: 1,
            thumbs: Thumbnails::new(),
        };
        tab.load(ctx, path);
        tab
    }

    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Öffnet den Ordner einer Datei und wählt die Datei aus.
    pub fn reveal(&mut self, ctx: &egui::Context, file: PathBuf) {
        if let Some(parent) = file.parent() {
            self.navigate(ctx, parent.to_path_buf());
            self.pending_select = Some(file);
        }
    }

    /// Wählt `file` aus, sobald der laufende Ladevorgang fertig ist.
    pub fn select_when_loaded(&mut self, file: PathBuf) {
        self.pending_select = Some(file);
    }

    /// Wechselt in einen Ordner und merkt sich den alten für „Zurück“.
    pub fn navigate(&mut self, ctx: &egui::Context, path: PathBuf) {
        if path != self.path {
            self.history.push(self.path.clone());
            self.future.clear();
        }
        self.load(ctx, path);
    }

    pub fn back(&mut self, ctx: &egui::Context) {
        if let Some(prev) = self.history.pop() {
            self.future.push(self.path.clone());
            self.load(ctx, prev);
        }
    }

    pub fn forward(&mut self, ctx: &egui::Context) {
        if let Some(next) = self.future.pop() {
            self.history.push(self.path.clone());
            self.load(ctx, next);
        }
    }

    pub fn up(&mut self, ctx: &egui::Context) {
        if let Some(parent) = self.path.parent().map(Path::to_path_buf) {
            self.navigate(ctx, parent);
        }
    }

    pub fn reload(&mut self, ctx: &egui::Context) {
        self.load(ctx, self.path.clone());
    }

    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.future.is_empty()
    }

    /// Berechnete Größe eines Ordners, „…“ solange noch gerechnet wird.
    /// Mit `detail` samt Anzahl der Dateien (für die Vorschau).
    fn dir_size_text(&self, dir: &Path, detail: bool) -> Option<String> {
        let p = self.dir_sizes.get(dir)?;
        let size = if detail {
            format!("{} in {} Dateien", format_size(p.bytes()), p.files())
        } else {
            format_size(p.bytes())
        };
        Some(if !p.done() {
            format!("{size} …")
        } else if p.skipped() > 0 {
            format!("{size} (unvollständig)")
        } else {
            size
        })
    }

    /// Cmd+F: Filterfeld fokussieren; ist es schon fokussiert, schaltet
    /// ein zweites Cmd+F die Suche in Unterordnern um.
    pub fn focus_filter(&mut self) {
        if self.filter_had_focus {
            self.deep = !self.deep;
        }
        self.filter_focus = true;
    }

    /// Zeigt die Liste gerade Treffer aus Unterordnern?
    fn deep_active(&self) -> bool {
        self.deep && !self.filter.trim().is_empty()
    }

    /// Treffer der Suche in Unterordnern, mit Ordner relativ zum aktuellen.
    fn deep_view(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let query = self.filter.trim().to_owned();
        if !self
            .deep_search
            .as_ref()
            .is_some_and(|s| s.is_for(&self.path, &query, self.show_hidden))
        {
            self.deep_selected = None;
            self.deep_search = Some(crate::deep_search::DeepSearch::start(
                &ctx,
                &self.path,
                &query,
                self.show_hidden,
            ));
        }
        let Some(search) = &mut self.deep_search else {
            return;
        };
        search.poll();
        if search.hits.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                let text = if search.done {
                    "Keine Treffer in diesem Ordner und seinen Unterordnern"
                } else {
                    "Sucht in Unterordnern…"
                };
                ui.label(RichText::new(text).color(theme::text_dim()));
            });
            return;
        }
        let mut open = None;
        let mut reveal = None;
        let root = self.path.clone();
        let row_height = 30.0;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, row_height, search.hits.len(), |ui, range| {
                for i in range {
                    let entry = &search.hits[i];
                    let selected = self.deep_selected.as_ref() == Some(&entry.path);
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Sense::click(),
                    );
                    if selected {
                        ui.painter()
                            .rect_filled(rect, 6.0, theme::rust().gamma_multiply(0.22));
                    } else if response.hovered() {
                        ui.painter().rect_filled(rect, 6.0, theme::hover());
                    }
                    let (glyph, color) = file_icon(entry);
                    let painter = ui.painter();
                    painter.text(
                        egui::pos2(rect.left() + 20.0, rect.center().y),
                        egui::Align2::CENTER_CENTER,
                        glyph,
                        egui::FontId::proportional(17.0),
                        color,
                    );
                    let name = painter.layout_no_wrap(
                        entry.name.clone(),
                        egui::FontId::proportional(14.0),
                        theme::text(),
                    );
                    let name_width = name.size().x;
                    painter.galley(
                        egui::pos2(rect.left() + 38.0, rect.center().y - name.size().y / 2.0),
                        name,
                        theme::text(),
                    );
                    // Ordner, in dem der Treffer liegt, relativ zum aktuellen.
                    let folder = entry
                        .path
                        .parent()
                        .and_then(|p| p.strip_prefix(&root).ok())
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    painter.text(
                        egui::pos2(rect.left() + 52.0 + name_width, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        folder,
                        egui::FontId::proportional(12.5),
                        theme::text_dim(),
                    );
                    if response.clicked() {
                        self.deep_selected = Some(entry.path.clone());
                    }
                    if response.double_clicked() {
                        open = Some(entry.clone());
                    }
                    response.context_menu(|ui| {
                        if ui.button("Öffnen").clicked() {
                            open = Some(entry.clone());
                            ui.close();
                        }
                        if ui.button("Im Ordner zeigen").clicked() {
                            reveal = Some(entry.path.clone());
                            ui.close();
                        }
                        if ui.button("Pfad kopieren").clicked() {
                            ui.ctx().copy_text(entry.path.display().to_string());
                            ui.close();
                        }
                    });
                }
            });
        if let Some(entry) = open {
            if entry.is_dir {
                self.leave_deep();
                self.navigate(&ctx, entry.path);
            } else if let Err(err) = open::that_detached(&entry.path) {
                self.flash(&format!("{}: {err}", entry.path.display()), true);
            }
        }
        if let Some(path) = reveal
            && let Some(parent) = path.parent()
        {
            self.leave_deep();
            self.navigate(&ctx, parent.to_path_buf());
            self.select_only(path);
        }
    }

    /// Unterordner-Suche verlassen und den Filter leeren.
    fn leave_deep(&mut self) {
        self.deep = false;
        self.filter.clear();
        self.deep_search = None;
        self.deep_selected = None;
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        // Auch beim Neuladen: Inhalt und damit Größen und Suchtreffer
        // können sich geändert haben.
        self.dir_sizes.cancel_all();
        self.deep_search = None;
        self.deep_selected = None;
        self.path = path.clone();
        self.selected = None;
        self.extra.clear();
        self.anchor = None;
        self.renaming = None;
        // Alte Einträge sofort verwerfen: Sie gehören nicht zum neuen Ordner.
        self.entries.clear();
        self.error = None;
        self.close_preview();
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let mut entries = read_dir(&path);
            let branch = match &mut entries {
                Ok(list) => git::annotate(&path, list),
                Err(_) => None,
            };
            let _ = tx.send(Listing {
                path,
                entries,
                branch,
                took_ms: start.elapsed().as_millis(),
            });
            ctx.request_repaint();
        });
        self.loading = Some(rx);
    }

    fn poll(&mut self) {
        let Some(rx) = &self.loading else { return };
        if let Ok(listing) = rx.try_recv() {
            self.loading = None;
            if listing.path != self.path {
                return;
            }
            self.took_ms = listing.took_ms;
            self.branch = listing.branch;
            match listing.entries {
                Ok(entries) => {
                    self.entries = entries;
                    self.error = None;
                }
                Err(err) => {
                    self.entries.clear();
                    self.error = Some(err);
                }
            }
            self.sort();
            if let Some(select) = self.pending_select.take() {
                if self.pending_rename {
                    self.start_rename(&select);
                }
                self.select_only(select);
            }
            self.pending_rename = false;
        }
    }

    /// Startet eine Dateioperation im Hintergrund. `f` liefert eine Meldung
    /// und optional den Pfad, der danach ausgewählt werden soll.
    fn run_op<F>(&mut self, ctx: &egui::Context, rename_after: bool, f: F)
    where
        F: FnOnce() -> Result<(String, Option<PathBuf>), String> + Send + 'static,
    {
        if self.op.is_some() {
            self.flash("Bitte warten, bis die laufende Aktion fertig ist", true);
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (result, select) = match f() {
                Ok((msg, select)) => (Ok(msg), select),
                Err(err) => (Err(err), None),
            };
            let _ = tx.send(OpResult {
                result,
                select,
                rename: rename_after,
            });
            ctx.request_repaint();
        });
        self.op = Some(rx);
    }

    fn poll_op(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.op else { return };
        let Ok(done) = rx.try_recv() else { return };
        self.op = None;
        match done.result {
            Ok(msg) => self.flash(&msg, false),
            Err(err) => self.flash(&err, true),
        }
        self.pending_select = done.select;
        self.pending_rename = done.rename;
        let path = self.path.clone();
        self.load(ctx, path);
    }

    fn flash(&mut self, text: &str, error: bool) {
        self.message = Some((text.to_owned(), error, Instant::now()));
    }

    fn start_rename(&mut self, path: &Path) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.renaming = Some(Renaming {
            path: path.to_path_buf(),
            name,
            focus: true,
        });
    }

    fn commit_rename(&mut self, ctx: &egui::Context) {
        let Some(r) = self.renaming.take() else {
            return;
        };
        if r.path
            .file_name()
            .map(|n| n.to_string_lossy() == r.name.trim())
            == Some(true)
        {
            return;
        }
        self.run_op(ctx, false, move || {
            let target = fileops::rename(&r.path, &r.name)?;
            Ok((format!("Umbenannt in „{}“", r.name.trim()), Some(target)))
        });
    }

    fn new_folder(&mut self, ctx: &egui::Context) {
        let dir = self.path.clone();
        self.run_op(ctx, true, move || {
            let path = fileops::new_folder(&dir).map_err(|e| e.to_string())?;
            Ok(("Neuer Ordner angelegt".to_owned(), Some(path)))
        });
    }

    fn copy_selected(&mut self, ctx: &egui::Context, cut: bool) {
        let paths = self.targets();
        if paths.is_empty() {
            return;
        }
        // Pfade auch in die System-Zwischenablage, damit Cmd+V ein
        // Einfügen-Ereignis auslöst und die Pfade woanders nutzbar sind.
        let text: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        ctx.copy_text(text.join("\n"));
        let what = describe(&paths);
        fileops::set_clip(Clip { paths, cut });
        let verb = if cut { "Ausgeschnitten" } else { "Kopiert" };
        self.flash(&format!("{verb}: {what}"), false);
    }

    fn paste(&mut self, ctx: &egui::Context) {
        let Some(clip) = fileops::clip() else {
            self.flash("Nichts zum Einfügen", true);
            return;
        };
        if self.op.is_some() {
            self.flash("Bitte warten, bis die laufende Aktion fertig ist", true);
            return;
        }
        let dest = self.path.clone();
        if clip.cut {
            fileops::clear_clip();
        }
        self.run_op(ctx, false, move || {
            let done = fileops::paste(&clip.paths, &dest, clip.cut)?;
            let verb = if clip.cut { "Verschoben" } else { "Eingefügt" };
            let msg = match done.as_slice() {
                [one] => format!(
                    "{verb}: „{}“",
                    one.file_name().unwrap_or_default().to_string_lossy()
                ),
                many => format!("{verb}: {} Objekte", many.len()),
            };
            Ok((msg, done.into_iter().next()))
        });
    }

    /// Dupliziert die Auswahl neben sich und wählt die erste Kopie aus.
    fn duplicate_selected(&mut self, ctx: &egui::Context) {
        let targets = self.targets();
        if targets.is_empty() {
            return;
        }
        self.run_op(ctx, false, move || {
            let done = fileops::duplicate(&targets)?;
            let note = match done.len() {
                1 => "Dupliziert".to_owned(),
                n => format!("{n} Einträge dupliziert"),
            };
            Ok((note, done.into_iter().next()))
        });
    }

    fn trash_selected(&mut self, ctx: &egui::Context) {
        let paths = self.targets();
        if paths.is_empty() {
            return;
        }
        let what = describe(&paths);
        let verb = if paths.len() == 1 { "liegt" } else { "liegen" };
        self.run_op(ctx, false, move || {
            fileops::move_to_trash(&paths)?;
            Ok((format!("{what} {verb} im Papierkorb"), None))
        });
    }

    /// Ist der Eintrag ausgewählt (als Haupt- oder Zusatzauswahl)?
    fn is_selected(&self, path: &Path) -> bool {
        self.selected.as_deref() == Some(path) || self.extra.contains(path)
    }

    /// Alle ausgewählten Pfade in der Reihenfolge der Liste, aber nur
    /// sichtbare: Was ein Filter oder „Versteckte ausblenden“ verdeckt, darf
    /// nicht unbemerkt mit in den Papierkorb wandern.
    fn targets(&self) -> Vec<PathBuf> {
        self.visible()
            .into_iter()
            .map(|i| &self.entries[i].path)
            .filter(|p| self.is_selected(p))
            .cloned()
            .collect()
    }

    /// Nur diesen Eintrag auswählen.
    fn select_only(&mut self, path: PathBuf) {
        self.extra.clear();
        self.anchor = Some(path.clone());
        self.selected = Some(path);
    }

    /// Cmd-Klick: Eintrag zur Auswahl hinzufügen oder herausnehmen.
    fn toggle_selected(&mut self, path: PathBuf) {
        if self.selected.as_ref() == Some(&path) {
            let next = self.extra.iter().next().cloned();
            if let Some(n) = &next {
                self.extra.remove(n);
            }
            self.selected = next;
        } else if !self.extra.remove(&path) {
            if let Some(old) = self.selected.take() {
                self.extra.insert(old);
            }
            self.anchor = Some(path.clone());
            self.selected = Some(path);
        }
    }

    /// Shift-Klick: alles vom Ausgangspunkt bis zu diesem Eintrag.
    fn select_range(&mut self, visible: &[usize], path: PathBuf) {
        let anchor = self.anchor.clone().or_else(|| self.selected.clone());
        let pos = |p: &Path| visible.iter().position(|&i| self.entries[i].path == p);
        let (Some(a), Some(b)) = (anchor.as_deref().and_then(pos), pos(&path)) else {
            self.select_only(path);
            return;
        };
        let (from, to) = if a <= b { (a, b) } else { (b, a) };
        self.extra = visible[from..=to]
            .iter()
            .map(|&i| self.entries[i].path.clone())
            .filter(|p| *p != path)
            .collect();
        self.selected = Some(path);
    }

    fn sort(&mut self) {
        let by = self.sort_by;
        let desc = self.sort_desc;
        self.entries.sort_by(|a, b| {
            // Ordner immer zuerst, wie im Finder mit „Ordner oben“.
            let dirs = b.is_dir.cmp(&a.is_dir);
            if dirs != Ordering::Equal {
                return dirs;
            }
            let ord = match by {
                SortBy::Name => natural_cmp(&a.name, &b.name),
                SortBy::Size => a.size.cmp(&b.size),
                SortBy::Modified => a.modified.cmp(&b.modified),
            };
            if desc { ord.reverse() } else { ord }
        });
    }

    fn visible(&self) -> Vec<usize> {
        let needle = self.filter.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.show_hidden || !e.hidden)
            .filter(|(_, e)| needle.is_empty() || e.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    /// Zeigt den Ordner mit Kopfzeile, Tabelle und optionaler Vorschau.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        self.poll();
        let ctx = ui.ctx().clone();
        self.poll_op(&ctx);
        let mut new_folder = false;
        let mut paste = false;

        // Kopfzeile: Ordnername, Git-Branch, Filter und Ansichten.
        let mut toggle_preview = false;
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 24,
                right: 16,
                top: 14,
                bottom: 10,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(self.title()).size(24.0).strong());
                    if let Some(branch) = &self.branch {
                        egui::Frame::new()
                            .stroke(egui::Stroke::new(1.0, theme::hairline()))
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("{}  {branch}", icon::GIT_BRANCH))
                                        .small()
                                        .color(theme::text_dim()),
                                );
                            });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (glyph, hint) = if self.grid {
                            (icon::LIST, "Als Liste anzeigen")
                        } else {
                            (icon::SQUARES_FOUR, "Als Raster anzeigen")
                        };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(glyph).size(17.0))
                                    .min_size(egui::vec2(30.0, 28.0)),
                            )
                            .on_hover_text(hint)
                            .clicked()
                        {
                            self.grid = !self.grid;
                        }
                        let preview = ui
                            .add(
                                egui::Button::new(RichText::new(icon::SQUARE_HALF).size(17.0))
                                    .selected(self.preview.is_some())
                                    .min_size(egui::vec2(30.0, 28.0)),
                            )
                            .on_hover_text("Vorschau (Leertaste)");
                        if preview.clicked() {
                            toggle_preview = true;
                        }
                        let clip = fileops::clip();
                        let paste_hint = match &clip {
                            Some(c) if c.cut => "Hierher verschieben (Cmd+V)",
                            Some(_) => "Hier einfügen (Cmd+V)",
                            None => "Einfügen: zuerst etwas kopieren",
                        };
                        if ui
                            .add_enabled(
                                clip.is_some(),
                                egui::Button::new(RichText::new(icon::CLIPBOARD_TEXT).size(17.0))
                                    .min_size(egui::vec2(30.0, 28.0)),
                            )
                            .on_hover_text(theme::keys(paste_hint))
                            .clicked()
                        {
                            paste = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new(icon::FOLDER_PLUS).size(17.0))
                                    .min_size(egui::vec2(30.0, 28.0)),
                            )
                            .on_hover_text(theme::keys("Neuer Ordner (⌘⇧N)"))
                            .clicked()
                        {
                            new_folder = true;
                        }
                        ui.add(
                            egui::Button::new(RichText::new(icon::EYE_SLASH).size(17.0))
                                .selected(self.show_hidden)
                                .min_size(egui::vec2(30.0, 28.0)),
                        )
                        .on_hover_text("Versteckte Dateien anzeigen")
                        .clicked()
                        .then(|| self.show_hidden = !self.show_hidden);
                        if ui
                            .add(
                                egui::Button::new(RichText::new(icon::TREE_STRUCTURE).size(17.0))
                                    .selected(self.deep)
                                    .min_size(egui::vec2(30.0, 28.0)),
                            )
                            .on_hover_text(theme::keys("Auch Unterordner durchsuchen (⌘F zweimal)"))
                            .clicked()
                        {
                            self.deep = !self.deep;
                        }
                        let hint = if self.deep {
                            "Unterordner durchsuchen"
                        } else {
                            "Filtern"
                        };
                        let filter = ui.add(
                            egui::TextEdit::singleline(&mut self.filter)
                                .hint_text(format!("{}  {hint}", icon::MAGNIFYING_GLASS))
                                .desired_width(180.0),
                        );
                        if std::mem::take(&mut self.filter_focus) {
                            filter.request_focus();
                        }
                        if filter.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            self.filter.clear();
                            self.deep = false;
                        }
                        self.filter_had_focus = filter.has_focus();
                    });
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    self.breadcrumbs(ui);
                    // Meldung in derselben Zeile, damit die Tabelle nicht
                    // springt, wenn sie erscheint oder verschwindet.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.message_banner(ui);
                    });
                });
            });

        let visible = self.visible();
        let mut open: Option<usize> = None;
        let mut select_all = false;

        // Tastatur: Pfeile wählen, Enter öffnet, Leertaste zeigt Vorschau.
        // Nicht in der Unterordner-Suche: Dort gilt eine eigene Auswahl, und
        // Löschen oder Umbenennen träfe sonst die alte Auswahl im Ordner.
        if self.keyboard && !ctx.egui_wants_keyboard_input() && !self.deep_active() {
            ui.input(|i| {
                let current = self.selected_index(&visible);
                let mut next = None;
                // Im Raster springen hoch/runter um eine Zeile.
                let row = if self.grid {
                    self.grid_columns.max(1) as isize
                } else {
                    1
                };
                if i.key_pressed(egui::Key::ArrowDown) {
                    next = next_in(&visible, current, row);
                }
                if i.key_pressed(egui::Key::ArrowUp) && !i.modifiers.command {
                    next = next_in(&visible, current, -row);
                }
                if self.grid && i.key_pressed(egui::Key::ArrowRight) {
                    next = next_in(&visible, current, 1);
                }
                if self.grid && i.key_pressed(egui::Key::ArrowLeft) {
                    next = next_in(&visible, current, -1);
                }
                if let Some(n) = next {
                    let path = self.entries[n].path.clone();
                    if i.modifiers.shift {
                        // Shift+Pfeil erweitert die Auswahl vom
                        // Ausgangspunkt bis hierher (im Raster ganze Zeilen).
                        self.select_range(&visible, path);
                    } else {
                        self.select_only(path);
                    }
                }
                if i.modifiers.command && i.key_pressed(egui::Key::A) {
                    select_all = true;
                }
                if i.key_pressed(egui::Key::Escape) {
                    self.extra.clear();
                }
                if i.key_pressed(egui::Key::Enter) {
                    open = current;
                }
                if i.key_pressed(egui::Key::Space) {
                    toggle_preview = true;
                }
                if i.modifiers.command && i.key_pressed(egui::Key::ArrowUp) {
                    self.selected = None;
                    self.extra.clear();
                }
            });
            if select_all {
                self.extra = visible
                    .iter()
                    .map(|&i| self.entries[i].path.clone())
                    .collect();
                if let Some(first) = self
                    .selected
                    .clone()
                    .or_else(|| self.extra.iter().next().cloned())
                {
                    self.extra.remove(&first);
                    self.selected = Some(first);
                }
            }
            // Dateioperationen per Tastatur. Cmd+C/X/V kommen bei egui als
            // eigene Ereignisse an, nicht als Tastendruck.
            let (mut copy, mut cut, mut trash, mut rename) = (false, false, false, false);
            ui.input(|i| {
                for event in &i.events {
                    match event {
                        egui::Event::Copy => copy = true,
                        egui::Event::Cut => cut = true,
                        egui::Event::Paste(_) => paste = true,
                        _ => {}
                    }
                }
                let delete = i.key_pressed(egui::Key::Delete)
                    || (i.modifiers.command && i.key_pressed(egui::Key::Backspace));
                trash = delete;
                rename = i.key_pressed(egui::Key::F2);
                if i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::N) {
                    new_folder = true;
                }
            });
            if copy || cut {
                self.copy_selected(&ctx, cut);
            }
            if trash {
                self.trash_selected(&ctx);
            }
            // Nur sichtbare Einträge: ein weggefilterter bleibt unberührt.
            if rename && let Some(i) = self.selected_index(&visible) {
                let path = self.entries[i].path.clone();
                self.start_rename(&path);
            }
        }
        if new_folder {
            self.new_folder(&ctx);
        }
        if paste {
            self.paste(&ctx);
        }

        let preview_open = self.preview.is_some();
        if preview_open {
            egui::Panel::right("explorer-preview")
                .resizable(true)
                .default_size(320.0)
                .frame(egui::Frame::new().fill(theme::sidebar()).inner_margin(12.0))
                .show(ui, |ui| self.preview_ui(ui));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                if let Some(err) = &self.error {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Ordner kann nicht gelesen werden").strong());
                        ui.label(RichText::new(err).color(theme::text_dim()));
                    });
                    return;
                }
                if self.deep_active() {
                    self.deep_view(ui);
                    return;
                }
                let mut menu = None;
                if self.grid {
                    self.grid_view(ui, &visible, &mut open, &mut menu);
                } else {
                    self.table(ui, &visible, &mut open, &mut menu);
                }
                if let Some(item) = menu {
                    self.menu_action(&ctx, item, &mut open, &visible);
                }
            });

        if let Some(entry) = open.and_then(|i| self.entries.get(i)).cloned() {
            if entry.is_dir {
                self.navigate(&ctx, entry.path);
            } else if let Err(err) = open::that_detached(&entry.path) {
                self.error = Some(format!("{}: {err}", entry.path.display()));
            }
        }
        if toggle_preview {
            self.toggle_preview(&visible);
        } else if self
            .preview
            .as_ref()
            .is_some_and(|p| self.selected.as_ref().is_some_and(|s| *s != p.entry.path))
        {
            // Offene Vorschau folgt der Auswahl.
            self.preview = None;
            self.toggle_preview(&visible);
        }
        self.poll_preview(&ctx);
    }

    pub fn status_text(&self) -> String {
        if self.deep_active()
            && let Some(search) = &self.deep_search
        {
            let n = search.hits.len();
            return if !search.done {
                format!("{n} Treffer in Unterordnern · sucht…")
            } else if search.truncated {
                format!("{n} Treffer in Unterordnern (Suche begrenzt)")
            } else {
                format!("{n} Treffer in Unterordnern")
            };
        }
        let visible = self.visible().len();
        if self.op.is_some() {
            "Arbeitet…".to_owned()
        } else if self.loading.is_some() {
            "Lädt…".to_owned()
        } else {
            let chosen = self.extra.len() + usize::from(self.selected.is_some());
            if chosen > 1 {
                format!("{chosen} von {visible} Objekten ausgewählt")
            } else {
                format!("{visible} Objekte · gelesen in {} ms", self.took_ms)
            }
        }
    }

    fn breadcrumbs(&mut self, ui: &mut egui::Ui) {
        let mut target = None;
        let parts: Vec<PathBuf> = self.path.ancestors().map(Path::to_path_buf).collect();
        for (i, part) in parts.iter().rev().enumerate() {
            let name = part
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| part.display().to_string());
            if i > 0 {
                ui.label(
                    RichText::new(icon::CARET_RIGHT)
                        .small()
                        .color(theme::text_dim()),
                );
            }
            let is_last = i + 1 == parts.len();
            let text = if is_last {
                RichText::new(name).strong()
            } else {
                RichText::new(name).color(theme::text_dim())
            };
            if ui.add(egui::Button::new(text).frame(false)).clicked() {
                target = Some(part.clone());
            }
        }
        if let Some(target) = target {
            let ctx = ui.ctx().clone();
            self.navigate(&ctx, target);
        }
    }

    fn table(
        &mut self,
        ui: &mut egui::Ui,
        visible: &[usize],
        open: &mut Option<usize>,
        menu: &mut Option<MenuItem>,
    ) {
        let mut commit_rename = false;
        let mut cancel_rename = false;
        let row_height = 34.0;
        let mut resort = None;
        TableBuilder::new(ui)
            .striped(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::remainder().at_least(220.0).clip(true))
            .column(Column::exact(100.0))
            .column(Column::exact(150.0))
            .column(Column::exact(56.0))
            .header(22.0, |mut header| {
                for (label, by) in [
                    ("Name", Some(SortBy::Name)),
                    ("Größe", Some(SortBy::Size)),
                    ("Geändert", Some(SortBy::Modified)),
                    ("Git", None),
                ] {
                    header.col(|ui| {
                        let mut text = label.to_owned();
                        if by == Some(self.sort_by) {
                            text.push(' ');
                            text.push_str(if self.sort_desc {
                                icon::ARROW_DOWN
                            } else {
                                icon::ARROW_UP
                            });
                        }
                        let button =
                            egui::Button::new(RichText::new(text).color(theme::text_dim()).small())
                                .frame(false);
                        if ui.add(button).clicked()
                            && let Some(by) = by
                        {
                            resort = Some(by);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(row_height, visible.len(), |mut row| {
                    let index = visible[row.index()];
                    let entry = &self.entries[index];
                    row.set_selected(self.is_selected(&entry.path));
                    let renaming = self.renaming.as_mut().filter(|r| r.path == entry.path);
                    row.col(|ui| {
                        let (glyph, color) = file_icon(entry);
                        ui.add_space(6.0);
                        ui.label(RichText::new(glyph).size(18.0).color(color));
                        if let Some(r) = renaming {
                            let width = ui.available_width() - 8.0;
                            match rename_edit(ui, r, width) {
                                Some(true) => commit_rename = true,
                                Some(false) => cancel_rename = true,
                                None => {}
                            }
                        } else {
                            let name = if entry.hidden {
                                RichText::new(&entry.name).color(theme::text_dim())
                            } else {
                                RichText::new(&entry.name).size(14.0)
                            };
                            ui.add(egui::Label::new(name).truncate().selectable(false));
                            for tag in tags::of(&entry.path) {
                                let (dot, _) = ui.allocate_exact_size(
                                    egui::vec2(10.0, 10.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .circle_filled(dot.center(), 4.5, tags::color(&tag));
                            }
                        }
                    });
                    row.col(|ui| {
                        let text = if entry.is_dir {
                            self.dir_size_text(&entry.path, false)
                                .unwrap_or_else(|| "–".to_owned())
                        } else {
                            format_size(entry.size)
                        };
                        ui.label(RichText::new(text).color(theme::text_dim()));
                    });
                    row.col(|ui| {
                        ui.label(
                            RichText::new(format_time(entry.modified)).color(theme::text_dim()),
                        );
                    });
                    row.col(|ui| {
                        let (text, color) = match entry.git {
                            Some('M') => ("M", theme::amber()),
                            Some('A') => ("A", theme::green()),
                            Some('D') => ("D", Color32::from_rgb(0xEF, 0x55, 0x50)),
                            Some('?') => ("?", Color32::from_rgb(0x7A, 0x9C, 0xF0)),
                            Some('R') => ("R", theme::violet()),
                            Some(_) => ("•", theme::amber()),
                            None => ("–", theme::text_dim()),
                        };
                        ui.label(RichText::new(text).monospace().strong().color(color));
                    });
                    let response = row.response();
                    self.entry_response(&response, visible, index, open, menu);
                });
            });
        if cancel_rename {
            self.renaming = None;
        } else if commit_rename {
            let ctx = ui.ctx().clone();
            self.commit_rename(&ctx);
        }
        if let Some(by) = resort {
            if self.sort_by == by {
                self.sort_desc = !self.sort_desc;
            } else {
                self.sort_by = by;
                self.sort_desc = false;
            }
            self.sort();
        }
    }

    /// Klicks auf einen Eintrag (Liste und Raster): Auswahl mit Cmd/Shift,
    /// Doppelklick öffnet, Rechtsklick zeigt das Kontextmenü.
    fn entry_response(
        &mut self,
        response: &egui::Response,
        visible: &[usize],
        index: usize,
        open: &mut Option<usize>,
        menu: &mut Option<MenuItem>,
    ) {
        let path = self.entries[index].path.clone();
        if response.clicked() {
            let modifiers = response.ctx.input(|i| i.modifiers);
            if modifiers.command {
                self.toggle_selected(path);
            } else if modifiers.shift {
                self.select_range(visible, path);
            } else {
                self.select_only(path);
            }
        } else if response.secondary_clicked() && !self.is_selected(&path) {
            // Rechtsklick in eine Auswahl behält sie, wie im Finder.
            self.select_only(path);
        }
        if response.double_clicked() {
            *open = Some(index);
        }
        response.context_menu(|ui| {
            if let Some(item) = context_menu(ui, &self.entries[index].path) {
                *menu = Some(item);
                ui.close();
            }
        });
    }

    /// Rasteransicht: große Symbole, Bilder als Miniaturen.
    fn grid_view(
        &mut self,
        ui: &mut egui::Ui,
        visible: &[usize],
        open: &mut Option<usize>,
        menu: &mut Option<MenuItem>,
    ) {
        const CELL: egui::Vec2 = egui::vec2(116.0, 118.0);
        let width = ui.available_width() - 32.0;
        let columns = ((width / CELL.x) as usize).max(1);
        self.grid_columns = columns;
        let rows = visible.len().div_ceil(columns);
        let ctx = ui.ctx().clone();
        let mut rename_done = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, CELL.y, rows, |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for col in 0..columns {
                            let Some(&index) = visible.get(row * columns + col) else {
                                break;
                            };
                            let (rect, response) =
                                ui.allocate_exact_size(CELL, egui::Sense::click());
                            let entry = &self.entries[index];
                            let selected = self.is_selected(&entry.path);
                            let painter = ui.painter();
                            let cell = rect.shrink(4.0);
                            if selected {
                                painter.rect_filled(
                                    cell,
                                    egui::CornerRadius::same(10),
                                    theme::rust().gamma_multiply(0.22),
                                );
                            } else if response.hovered() {
                                painter.rect_filled(
                                    cell,
                                    egui::CornerRadius::same(10),
                                    theme::hover(),
                                );
                            }
                            let icon_rect = egui::Rect::from_center_size(
                                egui::pos2(cell.center().x, cell.top() + 40.0),
                                egui::vec2(72.0, 64.0),
                            );
                            let thumb = (!entry.is_dir && is_image(&entry.path))
                                .then(|| self.thumbs.get(&ctx, entry))
                                .flatten();
                            let entry = &self.entries[index];
                            let painter = ui.painter();
                            if let Some(texture) = thumb {
                                let size = texture.resolution_vec2();
                                let scale = (icon_rect.width() / size.x)
                                    .min(icon_rect.height() / size.y)
                                    .min(1.0);
                                let image_rect =
                                    egui::Rect::from_center_size(icon_rect.center(), size * scale);
                                egui::Image::new((texture.id(), image_rect.size()))
                                    .corner_radius(egui::CornerRadius::same(4))
                                    .paint_at(ui, image_rect);
                            } else {
                                let (glyph, color) = file_icon(entry);
                                painter.text(
                                    icon_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    glyph,
                                    egui::FontId::proportional(44.0),
                                    color,
                                );
                            }
                            // Umbenennen: Eingabefeld statt des Namens.
                            if let Some(r) = self.renaming.as_mut().filter(|r| r.path == entry.path)
                            {
                                let name_rect = egui::Rect::from_min_size(
                                    egui::pos2(cell.left() + 2.0, cell.top() + 76.0),
                                    egui::vec2(cell.width() - 4.0, 24.0),
                                );
                                let done = ui
                                    .scope_builder(
                                        egui::UiBuilder::new().max_rect(name_rect),
                                        |ui| rename_edit(ui, r, name_rect.width()),
                                    )
                                    .inner;
                                if done.is_some() {
                                    rename_done = done;
                                }
                                self.entry_response(&response, visible, index, open, menu);
                                continue;
                            }
                            let entry = &self.entries[index];
                            // Name unter dem Symbol, höchstens zwei Zeilen.
                            let color = if entry.hidden {
                                theme::text_dim()
                            } else {
                                theme::text()
                            };
                            let mut job = egui::text::LayoutJob::simple(
                                entry.name.clone(),
                                egui::FontId::proportional(12.5),
                                color,
                                cell.width() - 8.0,
                            );
                            job.wrap.max_rows = 2;
                            job.halign = egui::Align::Center;
                            let galley = ui.painter().layout_job(job);
                            ui.painter().galley(
                                egui::pos2(cell.center().x, cell.top() + 78.0),
                                galley,
                                color,
                            );
                            // Tags als Punkte oben rechts.
                            for (n, tag) in tags::of(&entry.path).iter().enumerate() {
                                ui.painter().circle_filled(
                                    egui::pos2(
                                        cell.right() - 10.0 - n as f32 * 11.0,
                                        cell.top() + 10.0,
                                    ),
                                    4.5,
                                    tags::color(tag),
                                );
                            }
                            let response = response.on_hover_text(&self.entries[index].name);
                            self.entry_response(&response, visible, index, open, menu);
                        }
                    });
                }
            });
        match rename_done {
            Some(true) => self.commit_rename(&ctx),
            Some(false) => self.renaming = None,
            None => {}
        }
    }

    fn menu_action(
        &mut self,
        ctx: &egui::Context,
        item: MenuItem,
        open: &mut Option<usize>,
        visible: &[usize],
    ) {
        match item {
            MenuItem::Open => *open = self.selected_index(visible),
            MenuItem::Rename => {
                if let Some(path) = self.selected.clone() {
                    self.start_rename(&path);
                }
            }
            MenuItem::Copy => self.copy_selected(ctx, false),
            MenuItem::Cut => self.copy_selected(ctx, true),
            MenuItem::Paste => self.paste(ctx),
            MenuItem::CopyPath => {
                if let Some(path) = &self.selected {
                    ctx.copy_text(path.display().to_string());
                    self.flash("Pfad kopiert", false);
                }
            }
            MenuItem::DirSize => {
                for path in self.targets() {
                    if path.is_dir() {
                        self.dir_sizes.start(ctx, &path);
                    }
                }
            }
            MenuItem::Extract => {
                if let Some(path) = self.selected.clone() {
                    self.run_op(ctx, false, move || {
                        let out = crate::archive::extract(&path)?;
                        let name = out
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        Ok((format!("Entpackt nach „{name}“"), Some(out)))
                    });
                }
            }
            MenuItem::NewFolder => self.new_folder(ctx),
            MenuItem::Duplicate => self.duplicate_selected(ctx),
            MenuItem::Compress => {
                let targets = self.targets();
                if targets.is_empty() {
                    return;
                }
                self.run_op(ctx, false, move || {
                    let (out, skipped) = crate::archive::compress(&targets)?;
                    let name = out
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let note = match skipped {
                        0 => format!("„{name}“ erstellt"),
                        n => format!("„{name}“ erstellt, {n} Verknüpfungen übersprungen"),
                    };
                    Ok((note, Some(out)))
                });
            }
            MenuItem::Tag(tag) => {
                // Alle Ausgewählten bekommen den neuen Zustand des
                // angeklickten Eintrags.
                let Some(main) = self.selected.clone() else {
                    return;
                };
                let on = tags::of(&main).iter().any(|t| t == tag);
                tags::set_many(&self.targets(), tag, !on);
            }
            MenuItem::Trash => self.trash_selected(ctx),
        }
    }

    /// Kurze Meldung unter dem Pfad, verschwindet nach ein paar Sekunden.
    fn message_banner(&mut self, ui: &mut egui::Ui) {
        let Some((text, error, at)) = &self.message else {
            return;
        };
        let age = at.elapsed();
        if age.as_secs() >= MESSAGE_SECS {
            self.message = None;
            return;
        }
        let color = if *error {
            theme::rust()
        } else {
            theme::green()
        };
        let glyph = if *error {
            icon::WARNING
        } else {
            icon::CHECK_CIRCLE
        };
        ui.add(egui::Label::new(RichText::new(format!("{glyph}  {text}")).color(color)).truncate());
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(MESSAGE_SECS) - age);
    }

    fn selected_index(&self, visible: &[usize]) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        visible
            .iter()
            .copied()
            .find(|&i| &self.entries[i].path == selected)
    }

    fn toggle_preview(&mut self, visible: &[usize]) {
        if self.preview.is_some() {
            self.close_preview();
            return;
        }
        let Some(entry) = self
            .selected_index(visible)
            .map(|i| self.entries[i].clone())
        else {
            return;
        };
        if entry.is_dir {
            self.preview = Some(Preview {
                text: Some(Ok(PreviewData::Text(format!(
                    "Ordner: {}",
                    entry.path.display()
                )))),
                pending: None,
                texture: None,
                code: None,
                markdown: None,
                raw: false,
                entry,
            });
            return;
        }
        // Lesen im Hintergrund: Netzlaufwerke oder Pipes dürfen das Fenster
        // nicht einfrieren.
        let (tx, rx) = mpsc::channel();
        let path = entry.path.clone();
        // Jede neue Vorschau macht ältere überflüssig: Ihre Threads brechen
        // vor dem teuren Dekodieren ab, statt Speicher zu belegen.
        let counter = self.preview_generation.clone();
        let generation = counter.fetch_add(1, AtomicOrdering::Relaxed) + 1;
        std::thread::spawn(move || {
            let wanted = || counter.load(AtomicOrdering::Relaxed) == generation;
            if wanted() {
                let _ = tx.send(read_preview(&path, &wanted));
            }
        });
        self.preview = Some(Preview {
            entry,
            text: None,
            pending: Some(rx),
            texture: None,
            code: None,
            markdown: None,
            raw: false,
        });
    }

    /// Schließt die Vorschau; laufende Arbeit dafür bricht ab.
    fn close_preview(&mut self) {
        self.preview = None;
        self.preview_generation
            .fetch_add(1, AtomicOrdering::Relaxed);
    }

    fn poll_preview(&mut self, ctx: &egui::Context) {
        if let Some(preview) = &mut self.preview
            && let Some(rx) = &preview.pending
        {
            let data = match rx.try_recv() {
                Ok(data) => data,
                Err(mpsc::TryRecvError::Empty) => return,
                // Thread ohne Ergebnis beendet: nicht endlos laden.
                Err(mpsc::TryRecvError::Disconnected) => Err("Vorschau nicht verfügbar".to_owned()),
            };
            if let Ok(PreviewData::Image(image, _)) = &data {
                preview.texture = Some(ctx.load_texture(
                    format!("preview:{}", preview.entry.path.display()),
                    image.clone(),
                    egui::TextureOptions::LINEAR,
                ));
            }
            if let Ok(PreviewData::Text(text)) = &data
                && crate::highlight::is_markdown(&preview.entry.path)
            {
                preview.markdown = Some(crate::highlight::markdown_blocks(text));
            }
            preview.text = Some(data);
            preview.pending = None;
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        // Färben nur einmal, nicht in jedem Bild.
        if let Some(preview) = &mut self.preview
            && let Some(Ok(PreviewData::Text(text))) = &preview.text
            && preview
                .code
                .as_ref()
                .is_none_or(|(c, _)| *c != theme::text())
        {
            let lang = crate::highlight::lang_for(&preview.entry.path);
            let job = crate::highlight::code_job(text, lang, 12.0);
            preview.code = Some((theme::text(), job));
        }
        let Some(preview) = &self.preview else { return };
        let entry = &preview.entry;
        ui.label(RichText::new("Vorschau").color(theme::text_dim()));
        ui.add_space(6.0);
        if let Some(texture) = &preview.texture {
            // Bild statt Symbol, auf die Breite des Panels eingepasst.
            let size = texture.resolution_vec2();
            let max = egui::vec2(ui.available_width(), 360.0);
            let scale = (max.x / size.x).min(max.y / size.y).min(1.0);
            ui.add(
                egui::Image::new((texture.id(), size * scale))
                    .corner_radius(egui::CornerRadius::same(6)),
            );
            ui.add_space(4.0);
        } else {
            let (glyph, color) = file_icon(entry);
            ui.label(RichText::new(glyph).size(48.0).color(color));
        }
        ui.label(RichText::new(&entry.name).strong().size(17.0));
        let size = if entry.is_dir {
            self.dir_size_text(&entry.path, true)
                .map(|s| format!(" · {s}"))
                .unwrap_or_default()
        } else {
            format!(" · {}", format_size(entry.size))
        };
        ui.label(RichText::new(format!("{}{size}", kind(entry))).color(theme::text_dim()));
        ui.add_space(8.0);
        ui.separator();
        ui.label(RichText::new("Informationen").strong());
        egui::Grid::new("preview-info")
            .num_columns(2)
            .spacing([16.0, 4.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Geändert").color(theme::text_dim()));
                ui.label(format_time(entry.modified));
                ui.end_row();
                ui.label(RichText::new("Ort").color(theme::text_dim()));
                ui.add(
                    egui::Label::new(
                        entry
                            .path
                            .parent()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                    )
                    .truncate(),
                );
                ui.end_row();
                if let Some(Ok(PreviewData::Image(_, [w, h]))) = &preview.text {
                    ui.label(RichText::new("Abmessungen").color(theme::text_dim()));
                    ui.label(format!("{w} × {h} Pixel"));
                    ui.end_row();
                }
                if let Some(g) = entry.git {
                    ui.label(RichText::new("Git").color(theme::text_dim()));
                    ui.label(git::describe(g));
                    ui.end_row();
                }
                if let Some(lang) = crate::highlight::lang_for(&entry.path)
                    && matches!(preview.text, Some(Ok(PreviewData::Text(_))))
                {
                    ui.label(RichText::new("Sprache").color(theme::text_dim()));
                    ui.label(lang.name);
                    ui.end_row();
                }
            });
        let mut toggle_raw = false;
        if preview.markdown.is_some() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Markdown").color(theme::text_dim()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if preview.raw {
                        "Formatiert"
                    } else {
                        "Quelltext"
                    };
                    toggle_raw = ui.small_button(label).clicked();
                });
            });
        }
        ui.separator();
        // Markdown bricht in der Panelbreite um, Quelltext scrollt seitlich.
        let wrap_width = ui.available_width();
        egui::ScrollArea::both().show(ui, |ui| match &preview.text {
            None => {
                ui.spinner();
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(50));
            }
            Some(Ok(PreviewData::Text(text))) => match (&preview.markdown, &preview.code) {
                (Some(blocks), _) if !preview.raw => {
                    ui.set_max_width(wrap_width);
                    crate::highlight::markdown_ui(ui, blocks);
                }
                (_, Some((_, job))) => {
                    ui.add(egui::Label::new(job.clone()).selectable(true).extend());
                }
                _ => {
                    ui.add(egui::Label::new(RichText::new(text).monospace()).selectable(true));
                }
            },
            Some(Ok(PreviewData::Image(..))) => {}
            Some(Err(err)) => {
                ui.label(RichText::new(err).color(theme::text_dim()));
            }
        });
        if toggle_raw && let Some(preview) = &mut self.preview {
            preview.raw = !preview.raw;
        }
    }
}

/// Einträge des Kontextmenüs einer Zeile.
#[derive(Clone, Copy)]
enum MenuItem {
    Open,
    Rename,
    Copy,
    Cut,
    Paste,
    CopyPath,
    Extract,
    DirSize,
    NewFolder,
    Duplicate,
    Compress,
    Trash,
    Tag(&'static str),
}

fn context_menu(ui: &mut egui::Ui, path: &Path) -> Option<MenuItem> {
    let clip = fileops::clip();
    let mut chosen = None;
    let mut item = |ui: &mut egui::Ui, glyph: &str, text: &str, keys: &str, value: MenuItem| {
        let label = if keys.is_empty() {
            format!("{glyph}  {text}")
        } else {
            format!("{glyph}  {text}    {}", theme::keys(keys))
        };
        if ui.button(label).clicked() {
            chosen = Some(value);
        }
    };
    item(ui, icon::ARROW_SQUARE_OUT, "Öffnen", "", MenuItem::Open);
    item(
        ui,
        icon::PENCIL_SIMPLE,
        "Umbenennen",
        "F2",
        MenuItem::Rename,
    );
    ui.separator();
    item(ui, icon::COPY, "Kopieren", "⌘C", MenuItem::Copy);
    item(ui, icon::SCISSORS, "Ausschneiden", "⌘X", MenuItem::Cut);
    if clip.is_some() {
        item(
            ui,
            icon::CLIPBOARD_TEXT,
            "Hier einfügen",
            "⌘V",
            MenuItem::Paste,
        );
    }
    item(
        ui,
        icon::LINK_SIMPLE,
        "Pfad kopieren",
        "",
        MenuItem::CopyPath,
    );
    item(
        ui,
        icon::COPY_SIMPLE,
        "Duplizieren",
        "",
        MenuItem::Duplicate,
    );
    if crate::archive::is_zip(path) {
        item(ui, icon::FILE_ZIP, "Entpacken", "", MenuItem::Extract);
    } else {
        item(ui, icon::FILE_ZIP, "Komprimieren", "", MenuItem::Compress);
    }
    if path.is_dir() {
        item(
            ui,
            icon::CHART_PIE_SLICE,
            "Größe berechnen",
            "",
            MenuItem::DirSize,
        );
    }
    ui.separator();
    // Tags als farbige Punkte; ein Klick setzt oder entfernt den Tag.
    let current = tags::of(path);
    let mut tag_choice = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Tags").color(theme::text_dim()));
        for (name, color) in tags::all() {
            let on = current.iter().any(|t| t == name);
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
            ui.painter().circle_filled(rect.center(), 7.0, color);
            if on {
                ui.painter().circle_stroke(
                    rect.center(),
                    10.0,
                    egui::Stroke::new(1.5, theme::text()),
                );
            }
            if response.on_hover_text(name).clicked() {
                tag_choice = Some(MenuItem::Tag(name));
            }
        }
    });
    ui.separator();
    item(
        ui,
        icon::FOLDER_PLUS,
        "Neuer Ordner",
        "⌘⇧N",
        MenuItem::NewFolder,
    );
    item(ui, icon::TRASH, "In den Papierkorb", "⌘⌫", MenuItem::Trash);
    chosen.or(tag_choice)
}

/// Anzahl Zeichen vor der Endung (`bericht.pdf` → 7). Versteckte Dateien
/// wie `.zshrc` und Namen ohne Endung werden ganz markiert.
/// Eingabefeld zum Umbenennen (Liste und Raster). `Some(true)`: Name
/// übernehmen, `Some(false)`: abbrechen (Escape).
fn rename_edit(ui: &mut egui::Ui, r: &mut Renaming, width: f32) -> Option<bool> {
    let mut output = egui::TextEdit::singleline(&mut r.name)
        .desired_width(width)
        .show(ui);
    let edit = output.response.clone();
    if r.focus {
        // Wie im Finder: Name ohne Endung markieren.
        edit.request_focus();
        let stem = stem_len(&r.name);
        output
            .state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(stem),
            )));
        output.state.store(ui.ctx(), edit.id);
        r.focus = false;
    }
    if edit.lost_focus() {
        return Some(!ui.input(|i| i.key_pressed(egui::Key::Escape)));
    }
    None
}

fn stem_len(name: &str) -> usize {
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].chars().count(),
        _ => name.chars().count(),
    }
}

fn next_in(visible: &[usize], current: Option<usize>, step: isize) -> Option<usize> {
    if visible.is_empty() {
        return None;
    }
    let pos = current.and_then(|c| visible.iter().position(|&v| v == c));
    let next = match pos {
        None => 0,
        Some(p) => (p as isize + step).clamp(0, visible.len() as isize - 1) as usize,
    };
    Some(visible[next])
}

/// Liest einen Ordner. Läuft im Hintergrund-Thread.
pub fn read_dir(path: &Path) -> Result<Vec<Entry>, String> {
    let iter = std::fs::read_dir(path).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for item in iter.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let meta = item.metadata().ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        out.push(Entry {
            hidden: name.starts_with('.'),
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            path: item.path(),
            name,
            is_dir,
            git: None,
        });
    }
    Ok(out)
}

/// Dateiendungen, die als Bild vorgeschaut werden.
fn is_image(path: &Path) -> bool {
    matches!(
        extension(&path.to_string_lossy()).as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

/// Bild lesen und auf höchstens [`PREVIEW_PX`] verkleinern.
fn read_image(path: &Path, size: u64, wanted: &dyn Fn() -> bool) -> Result<PreviewData, String> {
    if size > PREVIEW_IMAGE_LIMIT {
        return Err(format!(
            "Bild zu groß für die Vorschau ({}).",
            format_size(size)
        ));
    }
    let reader = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?;
    // Riesige Bilder (z. B. 30 000 × 30 000) nicht dekodieren: Das kostet
    // Gigabytes Speicher. Die Größe steht im Dateikopf.
    let (w, h) = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| format!("Bild kann nicht gelesen werden: {e}"))?;
    if u64::from(w) * u64::from(h) > PREVIEW_MAX_PIXELS {
        return Err(format!("Bild zu groß für die Vorschau ({w} × {h} Pixel)."));
    }
    if !wanted() {
        return Err("Abgebrochen".into());
    }
    let image = reader
        .decode()
        .map_err(|e| format!("Bild kann nicht gelesen werden: {e}"))?;
    let original = [image.width(), image.height()];
    let image = if image.width() > PREVIEW_PX || image.height() > PREVIEW_PX {
        image.thumbnail(PREVIEW_PX, PREVIEW_PX)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let pixels = [rgba.width() as usize, rgba.height() as usize];
    Ok(PreviewData::Image(
        egui::ColorImage::from_rgba_unmultiplied(pixels, rgba.as_raw()),
        original,
    ))
}

fn read_preview(path: &Path, wanted: &dyn Fn() -> bool) -> Result<PreviewData, String> {
    use std::io::Read;
    const LIMIT: usize = 64 * 1024;
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Keine Vorschau: keine normale Datei.".to_owned());
    }
    if is_image(path) {
        return read_image(path, meta.len(), wanted);
    }
    if crate::archive::is_zip(path) {
        return crate::archive::listing(path, wanted).map(PreviewData::Text);
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; LIMIT];
    let n = file.read(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(n);
    if buf.contains(&0) {
        return Err("Keine Vorschau für dieses Dateiformat.".to_owned());
    }
    Ok(PreviewData::Text(
        String::from_utf8_lossy(&buf).into_owned(),
    ))
}

/// „„name““ für einen Pfad, „3 Objekte“ für mehrere.
fn describe(paths: &[PathBuf]) -> String {
    match paths {
        [one] => format!(
            "„{}“",
            one.file_name().unwrap_or_default().to_string_lossy()
        ),
        many => format!("{} Objekte", many.len()),
    }
}

/// Vergleicht Namen so, dass „Datei 2“ vor „Datei 10“ kommt.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        n.push(c);
                        it.next();
                    }
                    n
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let ord = na
                    .trim_start_matches('0')
                    .len()
                    .cmp(&nb.trim_start_matches('0').len())
                    .then_with(|| na.trim_start_matches('0').cmp(nb.trim_start_matches('0')));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit]).replace('.', ",")
    }
}

pub(crate) fn format_time(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return "–".to_owned();
    };
    let Ok(age) = SystemTime::now().duration_since(time) else {
        return "gerade eben".to_owned();
    };
    let secs = age.as_secs();
    match secs {
        0..=59 => "gerade eben".to_owned(),
        60..=3599 => format!("vor {} Min.", secs / 60),
        3600..=86_399 => format!("vor {} Std.", secs / 3600),
        86_400..=172_799 => "gestern".to_owned(),
        172_800..=2_591_999 => format!("vor {} Tagen", secs / 86_400),
        2_592_000..=5_183_999 => "vor 1 Monat".to_owned(),
        5_184_000..=31_535_999 => format!("vor {} Monaten", secs / 2_592_000),
        31_536_000..=63_071_999 => "vor 1 Jahr".to_owned(),
        _ => format!("vor {} Jahren", secs / 31_536_000),
    }
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn kind(entry: &Entry) -> String {
    if entry.is_dir {
        return "Ordner".to_owned();
    }
    match extension(&entry.name).as_str() {
        "" => "Datei".to_owned(),
        "rs" => "Rust-Quelltext".to_owned(),
        "md" => "Markdown".to_owned(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" => "Bild".to_owned(),
        "zip" | "7z" | "rar" | "tar" | "gz" | "zst" | "iso" => "Archiv".to_owned(),
        "pdf" => "PDF-Dokument".to_owned(),
        ext => format!("{}-Datei", ext.to_uppercase()),
    }
}

fn file_icon(entry: &Entry) -> (&'static str, Color32) {
    if entry.is_dir {
        return (icon::FOLDER_SIMPLE, theme::rust());
    }
    let blue = Color32::from_rgb(0x7A, 0x9C, 0xF0);
    match extension(&entry.name).as_str() {
        "rs" => (icon::GEAR_SIX, theme::rust()),
        "toml" | "json" | "yaml" | "yml" | "lock" => (icon::FILE_CODE, theme::rust_deep()),
        "md" | "txt" => (icon::FILE_TEXT, blue),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "svg" => {
            (icon::FILE_IMAGE, theme::violet())
        }
        "zip" | "7z" | "rar" | "tar" | "gz" | "zst" | "iso" => (icon::FILE_ZIP, theme::amber()),
        "mp3" | "wav" | "flac" | "m4a" => (icon::MUSIC_NOTE, theme::green()),
        "mp4" | "mov" | "mkv" => (icon::FILM_STRIP, theme::green()),
        "pdf" => (icon::FILE_PDF, Color32::from_rgb(0xEF, 0x55, 0x50)),
        "js" | "ts" | "py" | "java" | "c" | "cpp" | "h" | "html" | "css" | "sh" => {
            (icon::FILE_CODE, blue)
        }
        _ => (icon::FILE, theme::text_dim()),
    }
}

/// Orte für die Seitenleiste, ähnlich der Finder-Seitenleiste.
pub fn places() -> Vec<(&'static str, &'static str, PathBuf)> {
    let mut out = Vec::new();
    let mut push = |icon, name, dir: Option<PathBuf>| {
        if let Some(dir) = dir.filter(|d| d.exists()) {
            out.push((icon, name, dir));
        }
    };
    push(icon::HOUSE, "Benutzerordner", dirs::home_dir());
    push(icon::DESKTOP, "Schreibtisch", dirs::desktop_dir());
    push(icon::FILE_TEXT, "Dokumente", dirs::document_dir());
    push(icon::DOWNLOAD_SIMPLE, "Downloads", dirs::download_dir());
    push(icon::IMAGE, "Bilder", dirs::picture_dir());
    #[cfg(target_os = "macos")]
    push(
        icon::APP_WINDOW,
        "Programme",
        Some(PathBuf::from("/Applications")),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bildvorschau_verkleinert() {
        let dir = std::env::temp_dir().join(format!("rusty-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Bild.PNG");
        image::RgbaImage::from_pixel(2048, 512, image::Rgba([200, 80, 20, 255]))
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        assert!(is_image(&path));
        assert!(!is_image(Path::new("notiz.txt")));
        match read_preview(&path, &|| true) {
            Ok(PreviewData::Image(img, original)) => {
                assert_eq!(original, [2048, 512]);
                assert_eq!(img.resolution(), [1024, 256]);
            }
            _ => panic!("Bild erwartet"),
        }
        // Kaputte Bilddatei: Fehlermeldung statt Absturz.
        let broken = dir.join("kaputt.jpg");
        std::fs::write(&broken, b"kein bild").unwrap();
        assert!(read_preview(&broken, &|| true).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn auswahl_beschreiben() {
        assert_eq!(describe(&[PathBuf::from("/a/b.txt")]), "„b.txt“");
        assert_eq!(
            describe(&[PathBuf::from("/a"), PathBuf::from("/b")]),
            "2 Objekte"
        );
    }

    #[test]
    fn natuerliche_sortierung() {
        let mut names = vec!["Datei 10", "datei 2", "Datei 1", "a"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["a", "Datei 1", "datei 2", "Datei 10"]);
    }

    #[test]
    fn groessen_lesbar() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1_500), "1,5 KB");
        assert_eq!(format_size(2_000_000), "2,0 MB");
    }

    #[test]
    fn ordner_lesen() {
        let dir = std::env::temp_dir().join(format!("rusty-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("unterordner")).unwrap();
        std::fs::write(dir.join("a.txt"), "hallo").unwrap();
        let entries = read_dir(&dir).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|e| e.is_dir && e.name == "unterordner"));
        assert!(entries.iter().any(|e| !e.is_dir && e.size == 5));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

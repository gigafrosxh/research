//! Suche und Index-Verwaltung in der Oberfläche.
//!
//! Die eigentliche Suchmaschine steckt im Crate `rusty-search`. Hier sind
//! die Suchergebnisseite mit Sofortantwort und die Seite „Suchindex“, auf der
//! man den Crawler startet und anhält.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_phosphor::regular as icon;
use rusty_search::{CrawlConfig, CrawlEvent, Results, SearchIndex, StopHandle};
use url::Url;

use crate::local_files::{self, FileHit};
use crate::theme;

/// Treffer pro Seite.
const PAGE_SIZE: usize = 10;

/// Gemeinsamer Zugriff auf den Index für alle Tabs.
#[derive(Clone)]
pub struct SearchService {
    index: Option<Arc<SearchIndex>>,
    error: Option<String>,
}

impl SearchService {
    pub fn open() -> Self {
        match SearchIndex::open(&SearchIndex::default_dir()) {
            Ok(index) => Self {
                index: Some(Arc::new(index)),
                error: None,
            },
            Err(e) => Self {
                index: None,
                error: Some(e.to_string()),
            },
        }
    }

    pub fn len(&self) -> u64 {
        self.index.as_ref().map(|i| i.len()).unwrap_or(0)
    }
}

/// Nimmt besuchte Seiten im Hintergrund in den eigenen Index auf (#20).
///
/// Die Seite wird dafür ein zweites Mal abgerufen, ohne Cookies und mit
/// denselben Regeln wie beim Crawlen: robots.txt, noindex, keine lokalen
/// oder privaten Adressen. So landen keine Inhalte hinter einem Login im
/// Index. Abrufe laufen nacheinander in einem Thread; dieselbe Adresse
/// wird höchstens einmal pro Stunde geholt.
/// Aufträge an den Thread des Besuchsindex.
enum VisitJob {
    /// Seite abrufen und indexieren, wenn sie noch zur aktuellen Runde
    /// gehört (siehe [`VisitIndexer::forget_pending`]).
    Index(Url, u64),
    /// Diese Adressen aus dem Index entfernen.
    Remove(Vec<String>),
}

pub struct VisitIndexer {
    tx: mpsc::Sender<VisitJob>,
    /// Indexierte Seiten: (besuchte Adresse, Adresse im Index).
    done: Receiver<(String, String)>,
    /// Runde: wartende Abrufe älterer Runden fallen weg.
    round: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Beim Verwerfen gesetzt: wartende Abrufe fallen weg (z. B. nach
    /// „Verlauf löschen“ oder Abschalten in den Einstellungen).
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for VisitIndexer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl VisitIndexer {
    pub fn new(service: &SearchService) -> Option<Self> {
        let index = service.index.clone()?;
        use std::sync::atomic::Ordering;
        let (tx, rx) = mpsc::channel::<VisitJob>();
        let (done_tx, done) = mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let round = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let thread_stop = stop.clone();
        let thread_round = round.clone();
        std::thread::spawn(move || {
            let mut recent: std::collections::HashMap<String, std::time::Instant> =
                std::collections::HashMap::new();
            // Seiten, die noch aus dem Index müssen. Ist der Index gerade
            // belegt (der Crawler hält ihn), bleiben sie hier und werden
            // später erneut versucht, statt verloren zu gehen.
            let mut to_remove: Vec<String> = Vec::new();
            let flush = |to_remove: &mut Vec<String>| {
                if to_remove.is_empty() {
                    return;
                }
                let Ok(mut writer) = index.writer() else {
                    return;
                };
                for u in to_remove.iter() {
                    writer.remove(u);
                }
                match writer.commit() {
                    Ok(_) => {
                        to_remove.clear();
                        index.refresh();
                    }
                    Err(e) => eprintln!("Rusty: Seiten nicht aus dem Index entfernt: {e}"),
                }
            };
            loop {
                let job = match rx.recv_timeout(std::time::Duration::from_secs(10)) {
                    Ok(job) => job,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        flush(&mut to_remove);
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        // Rusty schließt den Indexer: Offenes noch versuchen.
                        flush(&mut to_remove);
                        break;
                    }
                };
                let (url, job_round) = match job {
                    VisitJob::Remove(urls) => {
                        // Gelöschte Seiten dürfen beim nächsten Besuch
                        // gleich wieder aufgenommen werden.
                        recent.retain(|k, _| !urls.contains(k));
                        to_remove.extend(urls);
                        flush(&mut to_remove);
                        continue;
                    }
                    VisitJob::Index(url, r) => (url, r),
                };
                // Nicht abbrechen: Später eingereihte Löschaufträge müssen
                // noch laufen, nur Abrufe fallen weg.
                if thread_stop.load(Ordering::Relaxed) {
                    continue;
                }
                if job_round != thread_round.load(Ordering::Relaxed) {
                    continue;
                }
                let key = url.to_string();
                if recent
                    .get(&key)
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(3600))
                {
                    continue;
                }
                if recent.len() > 2000 {
                    recent.retain(|_, t| t.elapsed() < std::time::Duration::from_secs(3600));
                }
                if rusty_search::crawler::is_private_url(&url) {
                    continue;
                }
                // Schon im Index (z. B. bewusst gecrawlt): nicht als
                // „aus dem Verlauf“ vermerken, sonst nähme „Verlauf
                // löschen“ sie mit.
                if index.contains(url.as_str()) {
                    continue;
                }
                let config = CrawlConfig {
                    seeds: vec![url],
                    max_pages: 1,
                    max_depth: 0,
                    same_host: true,
                    delay: std::time::Duration::ZERO,
                    timeout: std::time::Duration::from_secs(10),
                    private_seeds: false,
                    skip_existing: true,
                };
                let mut indexed = None;
                let result = rusty_search::crawl(&config, &index, &StopHandle::default(), |e| {
                    if let rusty_search::crawler::CrawlEvent::Indexed { url, .. } = e {
                        indexed = Some(url);
                    }
                });
                // Erst nach einem Abruf eine Stunde Pause für diese Adresse.
                // Scheitert er (z. B. weil der Crawler gerade den Index
                // belegt), darf der nächste Besuch es erneut versuchen.
                if result.is_ok() {
                    recent.insert(key.clone(), std::time::Instant::now());
                }
                if let Some(indexed) = indexed {
                    // Während des Abrufs wurde der Verlauf gelöscht oder der
                    // Besuchsindex abgeschaltet: Seite gleich wieder raus.
                    let cancelled = thread_stop.load(Ordering::Relaxed)
                        || job_round != thread_round.load(Ordering::Relaxed);
                    if cancelled || done_tx.send((key, indexed.clone())).is_err() {
                        to_remove.push(indexed);
                        flush(&mut to_remove);
                    }
                }
            }
        });
        Some(Self {
            tx,
            done,
            round,
            stop,
        })
    }

    pub fn submit(&self, url: &str) {
        if let Ok(url) = Url::parse(url)
            && should_index_visit(&url)
        {
            let round = self.round.load(std::sync::atomic::Ordering::Relaxed);
            let _ = self.tx.send(VisitJob::Index(url, round));
        }
    }

    /// Wartende Abrufe verwerfen (nach „Verlauf löschen“).
    pub fn forget_pending(&self) {
        self.round
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Seiten aus dem Suchindex entfernen, im Hintergrund.
    pub fn remove(&self, urls: Vec<String>) {
        if !urls.is_empty() {
            let _ = self.tx.send(VisitJob::Remove(urls));
        }
    }

    /// Fertig indexierte Seiten: (besuchte Adresse, Adresse im Index).
    pub fn finished(&self) -> Vec<(String, String)> {
        self.done.try_iter().collect()
    }
}

/// Suchwörter für die Hervorhebung: klein, ohne Operatoren und Anführungszeichen.
fn query_terms(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .filter(|w| !matches!(*w, "AND" | "OR" | "NOT"))
        .map(str::to_lowercase)
        .collect()
}

/// Byte-Bereiche in `text`, an denen ein Suchwort steht (ohne Rücksicht
/// auf Groß-/Kleinschreibung), sortiert und ohne Überlappung.
fn highlight_ranges(text: &str, terms: &[String]) -> Vec<(usize, usize)> {
    // Kleinschreibung zeichenweise, damit die Byte-Positionen zum Original
    // passen (ß, İ usw. ändern sonst die Länge).
    let mut lower = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        let l: String = c.to_lowercase().collect();
        let l = if l.len() == c.len_utf8() {
            l
        } else {
            c.to_string()
        };
        for _ in 0..l.len() {
            map.push(i);
        }
        lower.push_str(&l);
    }
    map.push(text.len());
    let mut ranges = Vec::new();
    for term in terms {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(term.as_str()) {
            let start = from + pos;
            let end = start + term.len();
            ranges.push((map[start], map[end]));
            from = end;
        }
    }
    ranges.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in ranges {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    merged
}

/// Text mit hervorgehobenen Suchwörtern (fett, Akzentfarbe, Hintergrund).
fn highlighted(text: &str, terms: &[String], size: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let normal = egui::TextFormat {
        font_id: egui::FontId::proportional(size),
        color,
        ..Default::default()
    };
    let strong = egui::TextFormat {
        color: theme::rust(),
        background: theme::rust().gamma_multiply(0.15),
        ..normal.clone()
    };
    let mut at = 0;
    for (s, e) in highlight_ranges(text, terms) {
        job.append(&text[at..s], 0.0, normal.clone());
        job.append(&text[s..e], 0.0, strong.clone());
        at = e;
    }
    job.append(&text[at..], 0.0, normal);
    job
}

/// Darf eine besuchte Seite erneut abgerufen und indexiert werden?
/// Adressen mit Zugangsdaten oder Parametern bleiben draußen: Bei Links wie
/// `…/reset?token=…` ist die Adresse selbst der Schlüssel, und ein zweiter
/// Abruf kann Einmal-Links verbrauchen.
pub fn should_index_visit(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
}

/// Was die Ergebnisseite dem Fenster mitteilt.
pub enum SearchAction {
    Open(String),
    OpenIndexPage,
    /// Neue Suche, z. B. aus dem Suchfeld der Ergebnisseite.
    Searched(String),
}

/// Wo gesucht wird.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Web,
    Files,
}

/// Ein Tab mit Suchergebnissen.
pub struct SearchTab {
    pub query: String,
    input: String,
    scope: Scope,
    page: usize,
    results: Result<Results, String>,
    /// Laufende Suche im Hintergrund; ihr Ergebnis ersetzt `results`.
    results_pending: Option<Receiver<Result<Results, String>>>,
    files: Option<Vec<FileHit>>,
    files_pending: Option<Receiver<Vec<FileHit>>>,
    /// Bricht die laufende Dateisuche ab, sobald sie nicht mehr gebraucht
    /// wird (neue Suche oder Tab geschlossen).
    files_cancel: Option<local_files::Cancel>,
}

impl SearchTab {
    pub fn new(service: &SearchService, query: String) -> Self {
        let mut tab = Self {
            input: query.clone(),
            query,
            scope: Scope::Web,
            page: 0,
            results: Ok(Results::default()),
            results_pending: None,
            files: None,
            files_pending: None,
            files_cancel: None,
        };
        tab.run(service);
        tab
    }

    /// Startet eine neue Suche mit `query`.
    fn search(&mut self, service: &SearchService, query: String) {
        self.query = query;
        self.page = 0;
        self.files = None;
        self.files_pending = None;
        self.files_cancel = None;
        self.run(service);
        if self.scope == Scope::Files {
            self.start_file_search();
        }
    }

    fn start_file_search(&mut self) {
        if self.files.is_some() || self.files_pending.is_some() {
            return;
        }
        let root = dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/"));
        let (rx, cancel) =
            local_files::search_async(root, self.query.clone(), local_files::Limits::default());
        self.files_pending = Some(rx);
        self.files_cancel = Some(cancel);
    }

    /// Startet die Websuche in einem eigenen Thread, damit ein großer Index
    /// das Fenster nie anhält.
    fn run(&mut self, service: &SearchService) {
        let Some(index) = service.index.clone() else {
            self.results = Err(service
                .error
                .clone()
                .unwrap_or_else(|| "Index nicht verfügbar".into()));
            return;
        };
        let (tx, rx) = mpsc::channel();
        let query = self.query.clone();
        let offset = self.page * PAGE_SIZE;
        std::thread::spawn(move || {
            let _ = tx.send(
                index
                    .search(&query, offset, PAGE_SIZE)
                    .map_err(|e| e.to_string()),
            );
        });
        self.results_pending = Some(rx);
    }

    fn poll_results(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.results_pending else {
            return;
        };
        match rx.try_recv() {
            Ok(results) => {
                self.results = results;
                self.results_pending = None;
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(16));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.results = Err("Die Suche ist abgebrochen".into());
                self.results_pending = None;
            }
        }
    }

    pub fn status_text(&self) -> String {
        if self.scope == Scope::Files {
            return match &self.files {
                Some(f) => format!("{} Dateien im Benutzerordner gefunden", f.len()),
                None => "Durchsuche Dateien…".into(),
            };
        }
        if self.results_pending.is_some() {
            return "Suche…".into();
        }
        match &self.results {
            Ok(r) => format!("{} Treffer in {} ms · eigener Index", r.total, r.took_ms),
            Err(_) => "Suche nicht verfügbar".into(),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, service: &SearchService) -> Option<SearchAction> {
        self.poll_results(ui.ctx());
        let mut action = None;
        let mut new_page = None;
        let mut new_query = None;
        let mut new_scope = None;
        if let Some(rx) = &self.files_pending {
            if let Ok(hits) = rx.try_recv() {
                self.files = Some(hits);
                self.files_pending = None;
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(40, 28))
                .show(ui, |ui| {
                    ui.set_max_width(780.0);
                    // Kopf wie im Codex-Entwurf: Logo, Suchfeld, Knopf.
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(icon::GEAR_SIX)
                                .size(26.0)
                                .color(theme::rust()),
                        );
                        ui.label(RichText::new("Rusty").size(22.0).strong());
                        ui.add_space(10.0);
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut self.input)
                                .hint_text("Suchen")
                                .desired_width((ui.available_width() - 90.0).max(120.0))
                                .margin(egui::vec2(12.0, 8.0))
                                .font(egui::FontId::proportional(15.0)),
                        );
                        let enter =
                            field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if accent_button(ui, "Suchen").clicked() || enter {
                            let q = self.input.trim().to_owned();
                            if !q.is_empty() {
                                new_query = Some(q);
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        for (scope, glyph, label) in [
                            (Scope::Web, icon::GLOBE, "Web"),
                            (Scope::Files, icon::FOLDER_SIMPLE, "Dateien"),
                        ] {
                            let active = self.scope == scope;
                            let color = if active {
                                theme::rust()
                            } else {
                                theme::text_dim()
                            };
                            let resp = ui.add(
                                egui::Button::new(
                                    RichText::new(format!("{glyph}  {label}")).color(color),
                                )
                                .frame(false),
                            );
                            if active {
                                let r = resp.rect;
                                ui.painter().line_segment(
                                    [
                                        r.left_bottom() + egui::vec2(0.0, 3.0),
                                        r.right_bottom() + egui::vec2(0.0, 3.0),
                                    ],
                                    Stroke::new(2.0, theme::rust()),
                                );
                            }
                            if resp.clicked() && !active {
                                new_scope = Some(scope);
                            }
                        }
                    });
                    ui.separator();
                    if self.scope == Scope::Files {
                        self.files_ui(ui, &mut action);
                        return;
                    }
                    if self.results_pending.is_some()
                        && self.results.as_ref().is_ok_and(|r| r.hits.is_empty())
                    {
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Suche…").color(theme::text_dim()));
                        });
                        return;
                    }
                    let results = match &self.results {
                        Ok(r) => r,
                        Err(e) => {
                            ui.add_space(12.0);
                            card(ui, false, |ui| {
                                ui.label(RichText::new("Suche nicht verfügbar").strong());
                                ui.label(RichText::new(e).color(theme::text_dim()));
                            });
                            return;
                        }
                    };
                    let (text_query, site) = rusty_search::index::split_site(&self.query);
                    let terms = query_terms(&text_query);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} Treffer in {} ms · {} Seiten im eigenen Index",
                                results.total,
                                results.took_ms,
                                service.len()
                            ))
                            .color(theme::text_dim()),
                        );
                        if let Some(site) = &site {
                            ui.label(
                                RichText::new(format!("{}  nur {site}", icon::FUNNEL))
                                    .color(theme::rust()),
                            );
                        }
                    });
                    ui.add_space(14.0);

                    if results.hits.is_empty() {
                        card(ui, false, |ui| {
                            if service.len() == 0 {
                                ui.label(RichText::new("Der Suchindex ist noch leer").strong());
                                ui.label(
                                    RichText::new(
                                        "Rusty sucht nur in Seiten, die sein eigener Crawler \
                                         besucht hat. Bau den Index einmal auf, dann geht's los.",
                                    )
                                    .color(theme::text_dim()),
                                );
                            } else {
                                ui.label(RichText::new("Nichts gefunden").strong());
                                ui.label(
                                    RichText::new(
                                        "Versuch andere Wörter oder erweitere den Index um \
                                         neue Start-Adressen.",
                                    )
                                    .color(theme::text_dim()),
                                );
                            }
                            ui.add_space(6.0);
                            if accent_button(ui, &format!("{}  Suchindex öffnen", icon::DATABASE))
                                .clicked()
                            {
                                action = Some(SearchAction::OpenIndexPage);
                            }
                        });
                        return;
                    }

                    // Sofortantwort: der beste Treffer, hervorgehoben (Idee aus dem Gemini-Entwurf).
                    if self.page == 0
                        && let Some(best) = results.hits.first()
                    {
                        card(ui, true, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(icon::SPARKLE).color(theme::rust()));
                                ui.label(
                                    RichText::new("Sofortantwort")
                                        .strong()
                                        .color(theme::copper()),
                                );
                            });
                            ui.add_space(2.0);
                            ui.label(highlighted(&best.snippet, &terms, 15.0, theme::text()));
                            ui.add_space(4.0);
                            let link =
                                ui.link(RichText::new(format!("Quelle: {}", best.title)).small());
                            if link.clicked() {
                                action = Some(SearchAction::Open(best.url.clone()));
                            }
                        });
                        ui.add_space(16.0);
                    }

                    for hit in &results.hits {
                        let host = Url::parse(&hit.url)
                            .ok()
                            .and_then(|u| u.host_str().map(str::to_owned))
                            .unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::GLOBE).small().color(theme::text_dim()));
                            ui.label(RichText::new(host).small().color(theme::text_dim()));
                        });
                        let title = ui.add(
                            egui::Label::new(highlighted(
                                &hit.title,
                                &terms,
                                17.0,
                                theme::copper(),
                            ))
                            .sense(egui::Sense::click()),
                        );
                        if title.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if title.clicked() {
                            action = Some(SearchAction::Open(hit.url.clone()));
                        }
                        ui.label(
                            RichText::new(&hit.url)
                                .small()
                                .color(theme::green().gamma_multiply(0.8)),
                        );
                        ui.label(highlighted(&hit.snippet, &terms, 14.0, theme::text()));
                        ui.add_space(14.0);
                    }

                    let pages = results.total.div_ceil(PAGE_SIZE);
                    if pages > 1 {
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    self.page > 0,
                                    egui::Button::new(format!("{}  Zurück", icon::CARET_LEFT)),
                                )
                                .clicked()
                            {
                                new_page = Some(self.page - 1);
                            }
                            ui.label(
                                RichText::new(format!("Seite {} von {pages}", self.page + 1))
                                    .color(theme::text_dim()),
                            );
                            if ui
                                .add_enabled(
                                    self.page + 1 < pages,
                                    egui::Button::new(format!("Weiter  {}", icon::CARET_RIGHT)),
                                )
                                .clicked()
                            {
                                new_page = Some(self.page + 1);
                            }
                        });
                    }
                });
        });
        if let Some(page) = new_page {
            self.page = page;
            self.run(service);
        }
        if let Some(scope) = new_scope {
            self.scope = scope;
            if scope == Scope::Files {
                self.start_file_search();
            }
        }
        if let Some(q) = new_query {
            self.search(service, q.clone());
            action = Some(SearchAction::Searched(q));
        }
        action
    }

    fn files_ui(&self, ui: &mut egui::Ui, action: &mut Option<SearchAction>) {
        let Some(hits) = &self.files else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Durchsuche deinen Benutzerordner…").color(theme::text_dim()),
                );
            });
            return;
        };
        ui.label(
            RichText::new(format!(
                "{} Treffer für „{}“ im Benutzerordner",
                hits.len(),
                self.query
            ))
            .color(theme::text_dim()),
        );
        ui.add_space(8.0);
        if hits.is_empty() {
            ui.label("Keine Datei mit diesem Namen gefunden.");
        }
        for hit in hits {
            let name = hit
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let glyph = if hit.is_dir {
                icon::FOLDER_SIMPLE
            } else {
                icon::FILE
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).size(18.0).color(theme::rust()));
                ui.vertical(|ui| {
                    let title = ui.add(
                        egui::Label::new(RichText::new(&name).size(15.0).color(theme::copper()))
                            .sense(egui::Sense::click()),
                    );
                    if title.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if title.clicked() {
                        if hit.is_dir {
                            *action = Some(SearchAction::Open(hit.path.display().to_string()));
                        } else {
                            let _ = open::that_detached(&hit.path);
                        }
                    }
                    let parent = hit
                        .path
                        .parent()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    let folder = ui.add(
                        egui::Label::new(
                            RichText::new(parent.clone())
                                .small()
                                .color(theme::text_dim()),
                        )
                        .sense(egui::Sense::click()),
                    );
                    if folder.clicked() {
                        *action = Some(SearchAction::Open(parent));
                    }
                });
            });
            ui.add_space(6.0);
        }
    }
}

/// So viele Crawler-Meldungen behält die Seite.
const LOG_LIMIT: usize = 500;

/// Ein laufender oder beendeter Crawl.
struct CrawlRun {
    events: Receiver<CrawlEvent>,
    stop: StopHandle,
    log: VecDeque<CrawlEvent>,
    indexed: usize,
    finished: bool,
}

/// Seite „Suchindex“: Start-Adressen, Fortschritt, Start und Stopp.
pub struct IndexTab {
    seeds: String,
    max_pages: usize,
    max_depth: usize,
    same_host: bool,
    run: Option<CrawlRun>,
}

impl IndexTab {
    pub fn new() -> Self {
        Self {
            seeds: rusty_search::DEFAULT_SEEDS.join("\n"),
            max_pages: 300,
            max_depth: 3,
            same_host: true,
            run: None,
        }
    }

    pub fn is_crawling(&self) -> bool {
        self.run.as_ref().is_some_and(|r| !r.finished)
    }

    pub fn status_text(&self, service: &SearchService) -> String {
        match &self.run {
            Some(r) if !r.finished => format!("Crawler läuft · {} Seiten neu indexiert", r.indexed),
            _ => format!("{} Seiten im Index", service.len()),
        }
    }

    fn start(&mut self, ctx: &egui::Context, service: &SearchService) {
        let Some(index) = service.index.clone() else {
            return;
        };
        let seeds: Vec<Url> = self
            .seeds
            .lines()
            .filter_map(rusty_search::parse_seed)
            .collect();
        if seeds.is_empty() {
            return;
        }
        let config = CrawlConfig {
            seeds,
            max_pages: self.max_pages,
            max_depth: self.max_depth,
            same_host: self.same_host,
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let stop = StopHandle::default();
        let thread_stop = stop.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let event_tx = tx.clone();
            let event_ctx = ctx.clone();
            // Auch eine Panic im Crawler soll die Seite nicht bei „Läuft“
            // hängen lassen.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                rusty_search::crawl(&config, &index, &thread_stop, |event| {
                    let _ = event_tx.send(event);
                    event_ctx.request_repaint();
                })
            }));
            let error = match result {
                Ok(Ok(_)) => None,
                Ok(Err(e)) => Some(format!("Index-Fehler: {e}")),
                Err(_) => Some("Der Crawler ist abgestürzt".to_owned()),
            };
            if let Some(error) = error {
                let _ = tx.send(CrawlEvent::Failed {
                    url: String::new(),
                    error,
                });
                let _ = tx.send(CrawlEvent::Finished {
                    indexed: 0,
                    stopped: true,
                });
            }
            ctx.request_repaint();
        });
        self.run = Some(CrawlRun {
            events: rx,
            stop,
            log: VecDeque::new(),
            indexed: 0,
            finished: false,
        });
    }

    /// Holt neue Meldungen des Crawlers ab. Wird jedes Bild aufgerufen,
    /// auch wenn der Tab gerade nicht sichtbar ist, damit sich nichts staut.
    pub fn poll(&mut self) {
        let Some(run) = &mut self.run else { return };
        loop {
            match run.events.try_recv() {
                Ok(event) => {
                    match &event {
                        CrawlEvent::Indexed { count, .. } => run.indexed = *count,
                        CrawlEvent::Finished { .. } => run.finished = true,
                        _ => {}
                    }
                    run.log.push_back(event);
                    if run.log.len() > LOG_LIMIT {
                        run.log.pop_front();
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Thread ist weg, ohne „fertig“ zu melden.
                    run.finished = true;
                    break;
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, service: &SearchService) {
        self.poll();
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(40, 28))
                .show(ui, |ui| {
                    ui.set_max_width(820.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::DATABASE).size(24.0).color(theme::rust()));
                        ui.label(RichText::new("Suchindex").size(24.0).strong());
                    });
                    ui.label(
                        RichText::new(format!(
                            "{} Seiten · gespeichert unter {}",
                            service.len(),
                            SearchIndex::default_dir().display()
                        ))
                        .color(theme::text_dim()),
                    );
                    ui.add_space(14.0);

                    card(ui, false, |ui| {
                        ui.label(RichText::new("Start-Adressen").strong());
                        ui.label(
                            RichText::new("Eine pro Zeile. Der Crawler folgt Links von dort aus.")
                                .small()
                                .color(theme::text_dim()),
                        );
                        ui.add_enabled(
                            !self.is_crawling(),
                            egui::TextEdit::multiline(&mut self.seeds)
                                .desired_rows(5)
                                .desired_width(f32::INFINITY)
                                .font(egui::TextStyle::Monospace),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("Höchstens");
                            ui.add_enabled(
                                !self.is_crawling(),
                                egui::DragValue::new(&mut self.max_pages).range(1..=100_000).suffix(" Seiten"),
                            );
                            ui.label("· Tiefe");
                            ui.add_enabled(!self.is_crawling(), egui::DragValue::new(&mut self.max_depth).range(0..=10));
                            ui.add_enabled(
                                !self.is_crawling(),
                                egui::Checkbox::new(&mut self.same_host, "nur auf denselben Websites bleiben"),
                            );
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if self.is_crawling() {
                                if ui.button(format!("{}  Anhalten", icon::PAUSE)).clicked()
                                    && let Some(run) = &self.run {
                                        run.stop.stop();
                                    }
                                ui.spinner();
                            } else if accent_button(ui, &format!("{}  Crawler starten", icon::PLAY)).clicked() {
                                self.start(&ctx, service);
                            }
                            ui.label(
                                RichText::new(
                                    "Beachtet robots.txt, wartet pro Website mindestens 1 s zwischen Abrufen.",
                                )
                                .small()
                                .color(theme::text_dim()),
                            );
                        });
                    });

                    if let Some(run) = &self.run {
                        ui.add_space(14.0);
                        ui.label(
                            RichText::new(if run.finished {
                                format!("Fertig · {} Seiten indexiert", run.indexed)
                            } else {
                                format!("Läuft · {} Seiten indexiert", run.indexed)
                            })
                            .strong(),
                        );
                        if self.max_pages > 0 {
                            ui.add(
                                egui::ProgressBar::new((run.indexed as f32 / self.max_pages as f32).min(1.0))
                                    .fill(theme::rust())
                                    .desired_height(6.0),
                            );
                        }
                        ui.add_space(6.0);
                        for event in run.log.iter().rev().take(60) {
                            let (glyph, color, text) = match event {
                                CrawlEvent::Indexed { url, title, .. } => {
                                    (icon::CHECK, theme::green(), format!("{title} – {url}"))
                                }
                                CrawlEvent::Skipped { url, reason } => {
                                    (icon::MINUS, theme::text_dim(), format!("{url} ({reason})"))
                                }
                                CrawlEvent::Failed { url, error } => {
                                    (icon::WARNING, theme::amber(), format!("{url} ({error})"))
                                }
                                CrawlEvent::Finished { indexed, stopped } => (
                                    icon::FLAG_CHECKERED,
                                    theme::rust(),
                                    if *stopped {
                                        format!("Angehalten nach {indexed} Seiten")
                                    } else {
                                        format!("Fertig: {indexed} Seiten")
                                    },
                                ),
                            };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(glyph).color(color));
                                ui.add(egui::Label::new(RichText::new(text).small()).truncate());
                            });
                        }
                    }
                });
        });
        if self.is_crawling() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}

impl Drop for IndexTab {
    fn drop(&mut self) {
        if let Some(run) = &self.run {
            run.stop.stop();
        }
    }
}

pub(crate) fn card(ui: &mut egui::Ui, accent: bool, add: impl FnOnce(&mut egui::Ui)) {
    let (fill, stroke) = if accent {
        (
            theme::rust().gamma_multiply(0.10),
            theme::rust_deep().gamma_multiply(0.6),
        )
    } else {
        (theme::chrome(), theme::hairline())
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(18.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

pub(crate) fn accent_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
            .fill(theme::rust_deep())
            .corner_radius(CornerRadius::same(8))
            .min_size(egui::vec2(0.0, 30.0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hervorhebung() {
        let terms = query_terms("Rust AND buch");
        assert_eq!(terms, ["rust", "buch"]);
        let text = "Das RUST-Buch über Rust";
        let r = highlight_ranges(text, &terms);
        let parts: Vec<&str> = r.iter().map(|&(s, e)| &text[s..e]).collect();
        assert_eq!(parts, ["RUST", "Buch", "Rust"]);
        // Umlaute und ß verschieben keine Positionen.
        let text = "Straße über Rust";
        let r = highlight_ranges(text, &["rust".into()]);
        assert_eq!(&text[r[0].0..r[0].1], "Rust");
    }

    #[test]
    fn geheime_adressen_nicht_indexieren() {
        let ok = |s: &str| should_index_visit(&Url::parse(s).unwrap());
        assert!(ok("https://www.rust-lang.org/learn"));
        assert!(!ok("https://example.com/reset?token=abc"));
        assert!(!ok("https://nutzer:geheim@example.com/"));
        assert!(!ok("file:///etc/passwd"));
    }
}

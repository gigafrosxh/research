//! Downloads: Servo 0.9 lädt keine Dateien herunter, also tut Rusty das
//! selbst. Jeder Download läuft in einem eigenen Thread, schreibt zuerst in
//! eine `.part`-Datei im Download-Ordner und benennt sie erst nach dem
//! vollständigen Laden um.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;
use url::Url;

use crate::theme;

/// Wer den Download angestoßen hat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Der Nutzer selbst (Kontextmenü, Adressleiste, "Speichern").
    User,
    /// Ein echter Klick des Nutzers auf einen Link der Seite (über das
    /// Nutzerskript mit geheimem Token nachgewiesen). Begrenzt.
    Click,
    /// Die Seite ohne nachweisbaren Klick (Skript, Frame, Weiterleitung):
    /// wartet immer auf Bestätigung.
    Page,
}

/// So viele Klick-Downloads sind in [`CLICK_WINDOW`] ohne Rückfrage erlaubt.
const CLICK_LIMIT: usize = 3;
const CLICK_WINDOW: Duration = Duration::from_secs(10);
/// Höchstens so viele Einträge merkt sich die Liste (laufende zählen nie).
const MAX_ITEMS: usize = 200;
/// Höchstens so viele Downloads warten gleichzeitig auf Bestätigung,
/// insgesamt und je Seite.
const MAX_CONFIRM: usize = 20;
const MAX_CONFIRM_PER_PAGE: usize = 5;
/// So lange sind die Knöpfe nach einer Änderung der Liste gesperrt.
const ARM_DELAY: Duration = Duration::from_millis(600);
/// Ohne neue Daten so lange, dann gilt der Download als hängend.
const IDLE_LIMIT: Duration = Duration::from_secs(90);
/// Noch zu schreibende Bytes aller laufenden Downloads mit bekannter
/// Größe. Ein Mutex statt eines Zählers: freien Platz prüfen und
/// reservieren geschieht so in einem Schritt.
static RESERVED: Mutex<u64> = Mutex::new(0);

/// Platz, den ein Download noch braucht. Geschriebene Bytes verringern
/// ihn (sie stecken dann schon im freien Platz), der Rest wird frei, wenn
/// der Download endet, auch bei Fehlern.
struct Reservation(u64);

impl Reservation {
    /// Prüft unter der Sperre, ob `total` neben den anderen Downloads in
    /// `free` passt, und reserviert es. `Err` mit dem freien Platz, wenn
    /// nicht; `Ok((reservation, knapp))` sonst.
    fn take(total: u64, free: impl FnOnce() -> Option<u64>) -> Result<(Self, bool), u64> {
        let mut reserved = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
        // Freien Platz erst unter der Sperre lesen: so sieht kein zweiter
        // Download denselben Platz als frei, den dieser gleich verplant.
        let Some(free) = free() else {
            return Ok((Self(0), false));
        };
        let needed = total.saturating_add(*reserved);
        if needed.saturating_add(MIN_FREE) > free {
            return Err(free);
        }
        *reserved = reserved.saturating_add(total);
        Ok((Self(total), needed.saturating_add(RESERVE) > free))
    }

    /// `n` Bytes sind geschrieben.
    fn written(&mut self, n: u64) {
        let n = n.min(self.0);
        if n > 0 {
            self.0 -= n;
            let mut reserved = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
            *reserved = reserved.saturating_sub(n);
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let rest = self.0;
        self.written(rest);
    }
}

/// Unter so viel freiem Platz warnt die Liste.
const RESERVE: u64 = 1 << 30;
/// So viel Platz muss immer frei bleiben.
const MIN_FREE: u64 = 64 << 20;
/// Größte data:-Adresse, die gespeichert wird.
const MAX_DATA_URL: usize = 64 << 20;

/// Zustand eines Downloads.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    Done,
    Failed(String),
    Cancelled,
    /// Von der Seite angestoßen: wartet auf "Speichern" oder "Verwerfen".
    Confirm,
    /// Unter der Datei-Adresse kam eine Webseite: die App zeigt sie.
    Page,
}

/// Fortschritt, den der Download-Thread schreibt.
#[derive(Clone, Debug)]
pub struct Progress {
    pub state: State,
    pub received: u64,
    pub total: Option<u64>,
    /// Name der Datei (steht fest, sobald die Antwort da ist).
    pub name: String,
    /// Fertige Datei.
    pub path: Option<PathBuf>,
    /// Teildatei, solange geschrieben wird.
    part: Option<PathBuf>,
    /// Hinweis, etwa wenn das Quarantäne-Merkmal fehlt.
    pub warning: Option<String>,
    /// Zeitpunkt der letzten Daten.
    last_data: Instant,
    /// Die Datei wird gerade fertiggestellt; Abbrechen geht nicht mehr.
    finishing: bool,
}

impl Progress {
    fn new(state: State, name: String) -> Self {
        Self {
            state,
            received: 0,
            total: None,
            name,
            path: None,
            part: None,
            warning: None,
            last_data: Instant::now(),
            finishing: false,
        }
    }
}

pub struct Download {
    pub url: Url,
    suggested: Option<String>,
    /// Nur wegen der Endung in der Adresse ein Download: Kommt eine
    /// Webseite, wird sie gezeigt statt gespeichert.
    by_extension: bool,
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
    /// Auslösende Web-Ansicht und ihre Adresse damals.
    source: Option<(u64, Url)>,
}

/// Ein laufender Thread. Getrennt von der Liste: Auch entfernte Einträge
/// werden beim Beenden noch gefunden.
struct Worker {
    handle: std::thread::JoinHandle<()>,
    progress: Arc<Mutex<Progress>>,
}

impl Download {
    pub fn progress(&self) -> Progress {
        self.progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Bricht ab. Die Liste zeigt das sofort, auch wenn der Thread noch in
    /// einem hängenden Lesevorgang steckt; er räumt seine Teildatei auf,
    /// sobald er zurückkommt.
    pub fn cancel(&self) {
        self.fail(State::Cancelled);
    }

    fn fail(&self, state: State) {
        set(&self.progress, |p| {
            // Wird die Datei schon fertiggestellt, gilt der Abbruch nicht mehr.
            if p.state == State::Running && !p.finishing {
                self.cancel.store(true, Ordering::Relaxed);
                p.state = state;
            }
        });
    }

    /// Host der Seite, die den Download wollte.
    fn page_host(&self) -> Option<&str> {
        self.source.as_ref().and_then(|(_, u)| u.host_str())
    }
}

/// Was die Liste von der App will.
pub enum Request {
    ShowInFolder(PathBuf),
}

/// Ist der Host offensichtlich lokal (localhost, private oder Link-local
/// Adressen)? Namen, die erst per DNS lokal werden, erkennt das nicht.
pub fn is_local_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local")
        }
        Some(url::Host::Ipv4(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || ip.is_private() || ip.is_link_local()
        }
        Some(url::Host::Ipv6(ip)) => {
            let seg = ip.segments()[0];
            ip.is_loopback()
                || ip.is_unspecified()
                || (seg & 0xfe00) == 0xfc00
                || (seg & 0xffc0) == 0xfe80
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_private() || v4.is_loopback() || v4.is_link_local())
        }
        None => false,
    }
}

pub struct Downloads {
    items: Vec<Download>,
    workers: Vec<Worker>,
    click_starts: VecDeque<Instant>,
    /// Wann sich die Reihenfolge zuletzt geändert hat: Knöpfe bleiben kurz
    /// gesperrt, damit ein Klick nicht einen eben eingeschobenen Eintrag
    /// trifft.
    changed_at: Instant,
    /// Verworfene Rückfragen über der Grenze.
    dropped: usize,
    pub open: bool,
    /// Gerade erst geöffnet: Der Klick, der den Download ausgelöst hat
    /// (etwa im Kontextmenü), schließt die Liste nicht gleich wieder.
    just_opened: bool,
    /// Rechteck des Knopfs, an dem die Liste hängt.
    anchor: Option<(egui::Rect, egui::Id)>,
}

impl Default for Downloads {
    fn default() -> Self {
        Self::new()
    }
}

impl Downloads {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            workers: Vec::new(),
            click_starts: VecDeque::new(),
            changed_at: Instant::now(),
            dropped: 0,
            open: false,
            just_opened: false,
            anchor: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Startet einen Download. Ohne nachgewiesenen Klick, bei vielen
    /// Klick-Downloads kurz hintereinander oder bei lokalen Adressen wartet
    /// er auf Bestätigung.
    /// Speichert ein Bildschirmfoto als PNG im Download-Ordner, im
    /// Hintergrund, und zeigt es in der Liste wie einen Download.
    pub fn save_screenshot(&mut self, ctx: &egui::Context, image: image::RgbaImage, title: &str) {
        // Nur Buchstaben, Ziffern und wenige Zeichen aus dem Titel, damit
        // aus „Was ist Rust?“ nicht „Was ist Rust_“ wird.
        let title: String = title
            .chars()
            .filter(|c| c.is_alphanumeric() || " -–.,".contains(*c))
            .take(60)
            .collect();
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let base = sanitize_name(&format!("Bildschirmfoto {title} {}", timestamp()));
        let name = format!("{}.png", base.trim_end_matches(".png"));
        let progress = Arc::new(Mutex::new(Progress::new(State::Running, name.clone())));
        let item = Download {
            url: Url::parse("about:screenshot").expect("feste Adresse"),
            suggested: Some(name.clone()),
            by_extension: false,
            progress: progress.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
            source: None,
        };
        let worker_progress = progress.clone();
        let ctx2 = ctx.clone();
        let result = std::thread::Builder::new()
            .name("rusty-screenshot".into())
            .spawn(move || {
                let outcome = write_png(&download_dir(), &name, &image);
                set(&worker_progress, |p| match outcome {
                    Ok(path) => {
                        let size = fs::metadata(&path).map_or(0, |m| m.len());
                        p.received = size;
                        p.total = Some(size);
                        p.name = file_name(&path);
                        p.path = Some(path);
                        p.state = State::Done;
                    }
                    Err(e) => p.state = State::Failed(e),
                });
                ctx2.request_repaint();
            });
        match result {
            Ok(handle) => self.workers.push(Worker { handle, progress }),
            Err(e) => set(&progress, |p| p.state = State::Failed(e.to_string())),
        }
        self.items.insert(0, item);
        self.changed_at = Instant::now();
        self.trim();
        self.open = true;
        self.just_opened = true;
    }

    pub fn start(
        &mut self,
        ctx: &egui::Context,
        url: Url,
        suggested: Option<String>,
        origin: Origin,
        by_extension: bool,
        source: Option<(u64, Url)>,
    ) {
        let confirm = match origin {
            Origin::User => false,
            Origin::Page => true,
            Origin::Click => is_local_host(&url) || !self.click_allowed(Instant::now()),
        };
        if confirm {
            // Grenze je Seite, damit eine Seite die Rückfragen anderer
            // nicht verdrängt; dazu eine Gesamtgrenze.
            let page = source.as_ref().and_then(|(_, u)| u.host_str());
            let waiting: Vec<_> = self
                .items
                .iter()
                .filter(|d| d.progress().state == State::Confirm)
                .collect();
            let same = waiting.iter().filter(|d| d.page_host() == page).count();
            if same >= MAX_CONFIRM_PER_PAGE || waiting.len() >= MAX_CONFIRM {
                self.dropped += 1;
                return;
            }
        }
        let name = suggested
            .as_deref()
            .map(sanitize_name)
            .unwrap_or_else(|| name_from_url(&url));
        let state = if confirm {
            State::Confirm
        } else {
            State::Running
        };
        let mut item = Download {
            url,
            suggested,
            by_extension,
            progress: Arc::new(Mutex::new(Progress::new(state, name))),
            cancel: Arc::new(AtomicBool::new(false)),
            source,
        };
        if !confirm && let Some(worker) = spawn(ctx, &mut item) {
            self.workers.push(worker);
        }
        self.items.insert(0, item);
        self.changed_at = Instant::now();
        self.trim();
        // Neue Downloads zeigen sich sofort.
        self.open = true;
        self.just_opened = true;
        ctx.request_repaint();
    }

    fn click_allowed(&mut self, now: Instant) -> bool {
        while self
            .click_starts
            .front()
            .is_some_and(|t| now.duration_since(*t) > CLICK_WINDOW)
        {
            self.click_starts.pop_front();
        }
        if self.click_starts.len() >= CLICK_LIMIT {
            return false;
        }
        self.click_starts.push_back(now);
        true
    }

    /// Kürzt die Liste, ohne laufende Downloads zu verlieren.
    fn trim(&mut self) {
        while self.items.len() > MAX_ITEMS {
            match self
                .items
                .iter()
                // Laufende und wartende Downloads bleiben; wartende sind
                // ohnehin begrenzt.
                .rposition(|d| !matches!(d.progress().state, State::Running | State::Confirm))
            {
                Some(i) => {
                    self.items.remove(i);
                }
                None => break,
            }
        }
    }

    /// Einmal pro Bild: hängende Downloads beenden und Adressen abholen,
    /// unter denen eine Webseite kam (die App zeigt sie an).
    pub fn tick(&mut self) -> Vec<(Url, Option<(u64, Url)>)> {
        self.workers.retain(|w| !w.handle.is_finished());
        let mut pages = Vec::new();
        self.items.retain(|d| {
            let p = d.progress();
            if p.state == State::Running && p.last_data.elapsed() > IDLE_LIMIT {
                d.fail(State::Failed(format!(
                    "keine Daten seit {} s",
                    IDLE_LIMIT.as_secs()
                )));
            }
            if p.state == State::Page {
                pages.push((d.url.clone(), d.source.clone()));
                return false;
            }
            true
        });
        pages
    }

    /// Laufende Downloads und gemeinsamer Fortschritt (falls Größen bekannt).
    pub fn running(&self) -> (usize, Option<f32>) {
        let mut count = 0;
        let (mut got, mut total, mut known) = (0u64, 0u64, true);
        for item in &self.items {
            let p = item.progress();
            if p.state == State::Running {
                count += 1;
                got += p.received;
                match p.total {
                    Some(t) if t > 0 => total += t,
                    _ => known = false,
                }
            }
        }
        let fraction = (count > 0 && known && total > 0).then(|| got as f32 / total as f32);
        (count, fraction)
    }

    /// Knopf in der Symbolleiste: zeigt den Fortschritt und öffnet die Liste.
    pub fn button(&mut self, ui: &mut egui::Ui) {
        let (count, fraction) = self.running();
        let glyph = RichText::new(icon::DOWNLOAD_SIMPLE).size(17.0);
        let glyph = if count > 0 || self.open {
            glyph.color(theme::rust())
        } else {
            glyph
        };
        let hint = match count {
            0 => "Downloads".to_owned(),
            1 => "1 Download läuft".to_owned(),
            n => format!("{n} Downloads laufen"),
        };
        let response = ui
            .add(
                egui::Button::new(glyph)
                    .min_size(egui::vec2(30.0, 28.0))
                    .frame(false),
            )
            .on_hover_text(hint);
        if count > 0 {
            // Dünner Balken unter dem Symbol; ohne bekannte Größe läuft er
            // als schmaler Abschnitt hin und her.
            let r = response.rect;
            let bar = egui::Rect::from_min_size(
                egui::pos2(r.center().x - 9.0, r.bottom() - 3.0),
                egui::vec2(18.0, 2.0),
            );
            let painter = ui.painter();
            painter.rect_filled(bar, 1.0, theme::hairline());
            let filled = match fraction {
                Some(f) => egui::Rect::from_min_size(
                    bar.min,
                    egui::vec2(bar.width() * f.clamp(0.0, 1.0), 2.0),
                ),
                None => {
                    let t = ui.input(|i| i.time) as f32;
                    let x = (t * 1.2).fract() * (bar.width() - 6.0);
                    egui::Rect::from_min_size(bar.min + egui::vec2(x, 0.0), egui::vec2(6.0, 2.0))
                }
            };
            painter.rect_filled(filled, 1.0, theme::rust());
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if response.clicked() {
            self.open = !self.open;
        }
        self.anchor = Some((response.rect, ui.scope_id().with("downloads-list")));
    }

    /// Liste der Downloads unter dem Knopf.
    pub fn popover(&mut self, ctx: &egui::Context) -> Option<Request> {
        if !self.open || self.items.is_empty() {
            self.open = false;
            return None;
        }
        let (anchor, id) = self.anchor?;
        let mut request = None;
        let mut remove = None;
        let mut retry = None;
        let mut clear = false;
        let width = 340.0;
        let at = egui::pos2(anchor.right() - width, anchor.bottom() + 6.0);
        let area = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .constrain(true)
            .show(ctx, |ui| {
                crate::web::popup_frame().show(ui, |ui| {
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Downloads").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let finished = self
                                .items
                                .iter()
                                .any(|d| d.progress().state != State::Running);
                            if ui
                                .add_enabled(finished, egui::Button::new("Liste leeren").small())
                                .clicked()
                            {
                                clear = true;
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .show(ui, |ui| {
                            let armed = self.changed_at.elapsed() >= ARM_DELAY;
                            if !armed {
                                ctx.request_repaint_after(ARM_DELAY);
                            }
                            for (i, item) in self.items.iter().enumerate() {
                                match row_ui(ui, item, armed) {
                                    Some(RowAction::Cancel) => item.cancel(),
                                    Some(RowAction::Remove) => remove = Some(i),
                                    Some(RowAction::Retry) => retry = Some(i),
                                    Some(RowAction::Open(path)) => {
                                        let _ = open::that_detached(path);
                                    }
                                    Some(RowAction::Show(path)) => {
                                        request = Some(Request::ShowInFolder(path));
                                    }
                                    None => {}
                                }
                            }
                        });
                    if self.dropped > 0 {
                        ui.label(
                            RichText::new(format!(
                                "{} weitere Anfragen von Seiten verworfen",
                                self.dropped
                            ))
                            .size(11.0)
                            .color(theme::amber()),
                        );
                    }
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("Gespeichert in {}", download_dir().display()))
                            .size(11.0)
                            .color(theme::text_dim()),
                    );
                });
            });
        let pressed_outside = crate::web::clicked_elsewhere(ctx, area.response.rect)
            && ctx
                .input(|i| i.pointer.interact_pos())
                .is_none_or(|p| !anchor.contains(p));
        let just_opened = std::mem::take(&mut self.just_opened);
        if pressed_outside && !just_opened {
            self.open = false;
        }
        if let Some(i) = remove {
            self.items.remove(i);
        }
        if let Some(i) = retry {
            let item = self.items.remove(i);
            self.start(
                ctx,
                item.url,
                item.suggested,
                Origin::User,
                item.by_extension,
                item.source,
            );
        }
        if clear {
            // Laufende und wartende bleiben.
            self.items
                .retain(|d| matches!(d.progress().state, State::Running | State::Confirm));
            self.dropped = 0;
        }
        if remove.is_some() || retry.is_some() || clear {
            self.changed_at = Instant::now();
        }
        if request.is_some() {
            self.open = false;
        }
        request
    }

    /// Beim Beenden: alles abbrechen, kurz auf die Threads warten und
    /// Teildateien von Threads, die noch hängen, selbst löschen.
    pub fn shutdown(&mut self, wait: Duration) {
        for item in &self.items {
            item.cancel();
        }
        let deadline = Instant::now() + wait;
        for worker in self.workers.drain(..) {
            while !worker.handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if worker.handle.is_finished() {
                let _ = worker.handle.join();
            } else {
                let part = worker.progress.lock().ok().and_then(|p| p.part.clone());
                if let Some(part) = part {
                    let _ = fs::remove_file(part);
                }
            }
        }
    }

    /// Schließt die Liste (etwa mit Escape, bevor die Seite es sieht).
    pub fn close(&mut self) {
        self.open = false;
    }
}

enum RowAction {
    Cancel,
    Remove,
    Retry,
    Open(PathBuf),
    Show(PathBuf),
}

fn row_ui(ui: &mut egui::Ui, item: &Download, armed: bool) -> Option<RowAction> {
    let p = item.progress();
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(icon::FILE)
                .size(18.0)
                .color(theme::text_dim()),
        );
        ui.vertical(|ui| {
            ui.set_width(220.0);
            ui.add(egui::Label::new(RichText::new(&p.name).size(13.0)).truncate())
                .on_hover_text(item.url.as_str());
            let (text, color) = match &p.state {
                State::Running => (
                    match p.total {
                        Some(t) => format!("{} von {}", size(p.received), size(t)),
                        None => size(p.received),
                    },
                    theme::text_dim(),
                ),
                State::Done => match &p.warning {
                    Some(w) => (format!("{} · {w}", size(p.received)), theme::amber()),
                    None => (size(p.received), theme::text_dim()),
                },
                State::Failed(e) => (format!("Fehlgeschlagen: {e}"), theme::amber()),
                State::Cancelled => ("Abgebrochen".to_owned(), theme::text_dim()),
                State::Confirm => {
                    let file = item.url.host_str().unwrap_or("data:");
                    let text = match item.page_host() {
                        Some(page) if page != file => {
                            format!("{page} möchte das speichern (von {file})")
                        }
                        Some(page) => format!("{page} möchte das speichern"),
                        None => format!("Von {file}. Speichern?"),
                    };
                    (text, theme::amber())
                }
                State::Page => ("Ist eine Webseite".to_owned(), theme::text_dim()),
            };
            if p.state == State::Running {
                let fraction = p
                    .total
                    .filter(|t| *t > 0)
                    .map(|t| p.received as f32 / t as f32);
                let bar = egui::ProgressBar::new(fraction.unwrap_or(0.0))
                    .desired_height(4.0)
                    .desired_width(220.0)
                    .fill(theme::rust());
                ui.add(if fraction.is_none() {
                    bar.animate(true)
                } else {
                    bar
                });
            }
            ui.add(egui::Label::new(RichText::new(text).size(11.0).color(color)).truncate());
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let small = |glyph: &str| {
                egui::Button::new(RichText::new(glyph).size(15.0))
                    .frame(false)
                    .min_size(egui::vec2(24.0, 24.0))
            };
            match (&p.state, &p.path) {
                (State::Running, _) => {
                    if ui
                        .add_enabled(armed, small(icon::X_CIRCLE))
                        .on_hover_text("Abbrechen")
                        .clicked()
                    {
                        action = Some(RowAction::Cancel);
                    }
                }
                (State::Done, Some(path)) => {
                    if ui
                        .add_enabled(armed, small(icon::FOLDER_OPEN))
                        .on_hover_text("Im Explorer zeigen")
                        .clicked()
                    {
                        action = Some(RowAction::Show(path.clone()));
                    }
                    if ui
                        .add_enabled(armed, small(icon::ARROW_SQUARE_OUT))
                        .on_hover_text("Öffnen")
                        .clicked()
                    {
                        action = Some(RowAction::Open(path.clone()));
                    }
                }
                (State::Confirm, _) => {
                    if ui
                        .add_enabled(armed, small(icon::X))
                        .on_hover_text("Verwerfen")
                        .clicked()
                    {
                        action = Some(RowAction::Remove);
                    }
                    if ui
                        .add_enabled(armed, small(icon::DOWNLOAD_SIMPLE))
                        .on_hover_text("Speichern")
                        .clicked()
                    {
                        action = Some(RowAction::Retry);
                    }
                }
                _ => {
                    if ui
                        .add_enabled(armed, small(icon::X))
                        .on_hover_text("Entfernen")
                        .clicked()
                    {
                        action = Some(RowAction::Remove);
                    }
                    if ui
                        .add_enabled(armed, small(icon::ARROW_CLOCKWISE))
                        .on_hover_text("Erneut versuchen")
                        .clicked()
                    {
                        action = Some(RowAction::Retry);
                    }
                }
            }
        });
    });
    ui.add_space(4.0);
    action
}

/// Lesbare Größe ("1,4 MB").
fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} Byte");
    }
    let mut value = bytes as f64;
    let mut unit = "Byte";
    for u in UNITS {
        if value < 1000.0 {
            break;
        }
        value /= 1000.0;
        unit = u;
    }
    format!("{value:.1} {unit}").replace('.', ",")
}

/// Der Download-Ordner des Systems (meist `~/Downloads`).
pub fn download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .unwrap_or_else(std::env::temp_dir)
}

/// Endungen, bei denen eine Navigation als Download gilt statt als Seite.
const DOWNLOAD_EXTENSIONS: &[&str] = &[
    "zip", "7z", "rar", "gz", "tgz", "bz2", "xz", "zst", "tar", "dmg", "pkg", "iso", "img", "exe",
    "msi", "deb", "rpm", "apk", "appimage", "jar", "crate", "whl", "bin",
];

/// Die Endungen als Alternativen für einen regulären Ausdruck.
pub fn extension_pattern() -> String {
    DOWNLOAD_EXTENSIONS.join("|")
}

/// Sieht die Adresse nach einer Datei aus, die man herunterlädt statt sie
/// anzuzeigen (z. B. `.zip`, `.dmg`)?
pub fn looks_like_download(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let last = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or("");
    last.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && DOWNLOAD_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
    })
}

/// Dateiname aus dem letzten Pfadteil der Adresse.
pub fn name_from_url(url: &Url) -> String {
    if url.scheme() == "data" {
        let mime = url.path().split([',', ';']).next().unwrap_or("");
        return format!("download.{}", extension_for_mime(mime));
    }
    let last = url
        .path_segments()
        .and_then(|mut s| s.next_back())
        .unwrap_or("");
    let decoded = percent_decode(last);
    let name = sanitize_name(&decoded);
    if name == "download" {
        // Kein Pfad: der Host gibt wenigstens einen Hinweis.
        if let Some(host) = url.host_str() {
            return sanitize_name(&format!("{host}.html"));
        }
    }
    name
}

fn extension_for_mime(mime: &str) -> &'static str {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "application/pdf" => "pdf",
        "application/json" => "json",
        "text/html" => "html",
        "text/csv" => "csv",
        "application/zip" => "zip",
        "" | "text/plain" => "txt",
        _ => "bin",
    }
}

fn percent_decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// Teilt Parameter einer Kopfzeile an `;`, aber nicht in Anführungszeichen.
fn split_params(header: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in header.chars() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted => escaped = true,
            '"' => {
                quoted = !quoted;
                current.push(c);
            }
            ';' if !quoted => parts.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    parts.push(current);
    parts
}

/// Liest den Dateinamen aus `Content-Disposition` (`filename*` vor
/// `filename`).
pub fn name_from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for part in split_params(header).iter().skip(1) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if key == "filename*" {
            // RFC 5987: charset'sprache'wert
            let mut it = value.splitn(3, '\'');
            let (charset, _, encoded) = (it.next(), it.next(), it.next());
            if let (Some(charset), Some(encoded)) = (charset, encoded)
                && charset.eq_ignore_ascii_case("utf-8")
            {
                extended = Some(percent_decode(encoded));
            }
        } else if key == "filename" {
            let value = value.strip_prefix('"').unwrap_or(value);
            plain = Some(value.strip_suffix('"').unwrap_or(value).to_owned());
        }
    }
    extended.or(plain).map(|n| sanitize_name(&n))
}

/// Macht aus einem Vorschlag einen sicheren Dateinamen: kein Pfad, keine
/// Steuer- oder unter Windows verbotenen Zeichen, nicht versteckt, nicht zu
/// lang.
pub fn sanitize_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        // Richtungszeichen könnten die Endung optisch verdrehen
        // ("rechnung\u{202E}fdp.exe" sieht aus wie "…exe.pdf").
        .filter(|c| !is_bidi_control(*c))
        .collect();
    let trimmed = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    let mut name = if trimmed.is_empty() {
        "download".to_owned()
    } else {
        trimmed.to_owned()
    };
    // Unter Windows reservierte Gerätenamen.
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL"];
    let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.as_bytes()[3].is_ascii_digit();
    if RESERVED.contains(&stem.as_str()) || numbered {
        name.insert(0, '_');
    }
    // Höchstens 200 Bytes; die Endung bleibt erhalten.
    if name.len() > 200 {
        let (stem, ext) = split_ext(&name);
        let keep = 200usize.saturating_sub(ext.len());
        let mut cut = keep.min(stem.len());
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        name = format!("{}{}", &stem[..cut], ext);
    }
    name
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Teilt in Stamm und Endung (mit Punkt); `.tar.gz` und Co. bleiben ganz.
/// Eine "Endung" über 20 Zeichen gilt als Teil des Namens.
fn split_ext(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for double in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(double) && name.len() > double.len() {
            let at = name.len() - double.len();
            return (&name[..at], &name[at..]);
        }
    }
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= 21 => (&name[..at], &name[at..]),
        _ => (name, ""),
    }
}

/// Erster freie Name im Ordner: "datei.zip", "datei (2).zip", …
/// Auch eine `.part`-Datei gleichen Namens belegt ihn.
pub fn unique_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let free = |n: &str| {
        let p = dir.join(n);
        let part = dir.join(format!("{n}.part"));
        (p.symlink_metadata().is_err() && part.symlink_metadata().is_err()).then_some(p)
    };
    if let Some(p) = free(name) {
        return Some(p);
    }
    let (stem, ext) = split_ext(name);
    (2..1000).find_map(|i| free(&format!("{stem} ({i}){ext}")))
}

fn spawn(ctx: &egui::Context, item: &mut Download) -> Option<Worker> {
    let ctx = ctx.clone();
    let url = item.url.clone();
    let suggested = item.suggested.clone();
    let by_extension = item.by_extension;
    let progress = item.progress.clone();
    let cancel = item.cancel.clone();
    let result = std::thread::Builder::new()
        .name("rusty-download".into())
        .spawn({
            let progress = progress.clone();
            move || {
                let outcome = run(&ctx, &url, suggested, by_extension, &progress, &cancel);
                set(&progress, |p| {
                    p.part = None;
                    // Abgebrochen oder abgelaufen: der Zustand steht schon.
                    if p.state != State::Running {
                        return;
                    }
                    p.state = match outcome {
                        Ok(Outcome::Saved(path)) => {
                            p.path = Some(path);
                            State::Done
                        }
                        Ok(Outcome::IsPage) => State::Page,
                        Err(e) => State::Failed(e),
                    };
                });
                ctx.request_repaint();
            }
        });
    match result {
        Ok(handle) => Some(Worker { handle, progress }),
        Err(e) => {
            set(&progress, |p| {
                p.state = State::Failed(format!("Kein Thread: {e}"))
            });
            None
        }
    }
}

fn set(progress: &Mutex<Progress>, f: impl FnOnce(&mut Progress)) {
    match progress.lock() {
        Ok(mut p) => f(&mut p),
        Err(e) => f(&mut e.into_inner()),
    }
}

enum Outcome {
    Saved(PathBuf),
    /// Unter der Adresse kam eine Webseite statt einer Datei.
    IsPage,
}

fn run(
    ctx: &egui::Context,
    url: &Url,
    suggested: Option<String>,
    by_extension: bool,
    progress: &Mutex<Progress>,
    cancel: &AtomicBool,
) -> Result<Outcome, String> {
    let dir = download_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Ordner {}: {e}", dir.display()))?;
    match url.scheme() {
        "data" => {
            if url.as_str().len() > MAX_DATA_URL {
                return Err("data-Adresse zu groß".into());
            }
            let data =
                data_url::DataUrl::process(url.as_str()).map_err(|_| "ungültige data-Adresse")?;
            let (bytes, _) = data.decode_to_vec().map_err(|_| "ungültige data-Adresse")?;
            let name = suggested
                .as_deref()
                .map(sanitize_name)
                .unwrap_or_else(|| name_from_url(url));
            let len = bytes.len() as u64;
            set(progress, |p| {
                p.name = name.clone();
                p.total = Some(len);
            });
            save(
                &dir,
                &name,
                Some(len),
                &mut bytes.as_slice(),
                ctx,
                progress,
                cancel,
            )
            .map(Outcome::Saved)
        }
        "http" | "https" => {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .user_agent(concat!("Rusty/", env!("CARGO_PKG_VERSION")))
                .timeout_connect(Some(Duration::from_secs(20)))
                .timeout_recv_response(Some(Duration::from_secs(60)))
                // Ohne Daten bricht ein Lesevorgang ab: Ein stummer Server
                // hält den Thread nicht ewig, und Abbrechen greift bald.
                .timeout_per_read(Some(Duration::from_secs(60)))
                .build()
                .into();
            let response = agent.get(url.as_str()).call().map_err(|e| e.to_string())?;
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            let disposition_header = header("content-disposition");
            let attachment = disposition_header.as_deref().is_some_and(|d| {
                d.trim_start()
                    .to_ascii_lowercase()
                    .starts_with("attachment")
            });
            let is_html = header("content-type")
                .is_some_and(|t| t.trim_start().to_ascii_lowercase().starts_with("text/html"));
            // Nur die Endung sprach für einen Download, aber es kam eine
            // Webseite (etwa ".../blob/main/foo.zip" oder eine Anmeldung).
            if by_extension && is_html && !attachment {
                return Ok(Outcome::IsPage);
            }
            let final_url = {
                use ureq::ResponseExt;
                Url::parse(&response.get_uri().to_string()).unwrap_or_else(|_| url.clone())
            };
            let disposition = disposition_header
                .as_deref()
                .and_then(name_from_disposition);
            // Das download-Attribut der Seite gewinnt, dann der Server,
            // dann die (umgeleitete) Adresse.
            let name = suggested
                .as_deref()
                .map(sanitize_name)
                .or(disposition)
                .unwrap_or_else(|| name_from_url(&final_url));
            let total = response.body().content_length();
            set(progress, |p| {
                p.name = name.clone();
                p.total = total;
            });
            let mut reader = response.into_body().into_reader();
            save(&dir, &name, total, &mut reader, ctx, progress, cancel).map(Outcome::Saved)
        }
        other => Err(format!("{other}: wird nicht unterstützt")),
    }
}

/// Löscht die Teildatei, wenn der Download nicht bis zum Ende kommt.
struct PartGuard(Option<PathBuf>);

impl Drop for PartGuard {
    fn drop(&mut self) {
        if let Some(part) = self.0.take() {
            let _ = fs::remove_file(part);
        }
    }
}

fn part_path(target: &Path) -> PathBuf {
    target.with_file_name(format!(
        "{}.part",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download")
    ))
}

/// Schreibt in `name.part` und benennt erst am Ende um. Bei Abbruch oder
/// Fehler bleibt nichts liegen.
fn save(
    dir: &Path,
    name: &str,
    total: Option<u64>,
    reader: &mut dyn Read,
    ctx: &egui::Context,
    progress: &Mutex<Progress>,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    // Laufende Downloads haben ihren Platz schon verplant: Ihre Größe
    // zählt mit, bis sie fertig sind (die Reservierung lebt bis zum Ende
    // dieser Funktion).
    let mut reservation = match total {
        Some(total) => match Reservation::take(total, || free_space(dir)) {
            Ok((reservation, tight)) => {
                if tight {
                    set(progress, |p| p.warning = Some("wenig freier Platz".into()));
                }
                Some(reservation)
            }
            Err(free) => return Err(format!("nicht genug Platz ({} frei)", size(free))),
        },
        _ => None,
    };
    // Ein paralleler Download kann denselben Namen gewählt haben: dann den
    // nächsten nehmen.
    let mut opened = None;
    for _ in 0..5 {
        let target = unique_path(dir, name).ok_or("kein freier Dateiname")?;
        let part = part_path(&target);
        match OpenOptions::new().write(true).create_new(true).open(&part) {
            Ok(file) => {
                opened = Some((part, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", part.display())),
        }
    }
    let (part, mut file) = opened.ok_or("kein freier Dateiname")?;
    let mut guard = PartGuard(Some(part.clone()));
    set(progress, |p| p.part = Some(part.clone()));
    // Schon die Teildatei markieren: Umbenennen behält das Merkmal.
    if let Err(e) = quarantine(&part) {
        set(progress, |p| {
            p.warning = Some(format!("ohne Quarantäne-Merkmal ({e})"))
        });
    }
    copy(
        reader,
        &mut file,
        dir,
        ctx,
        progress,
        cancel,
        reservation.as_mut(),
    )?;
    drop(file);
    // Unter der Sperre: Wer bis hier nicht abgebrochen hat, bekommt die
    // Datei; ein Abbruch danach gilt nicht mehr.
    let mut proceed = false;
    set(progress, |p| {
        if p.state == State::Running && !cancel.load(Ordering::Relaxed) {
            p.finishing = true;
            proceed = true;
        }
    });
    if !proceed {
        return Err("abgebrochen".into());
    }
    let (final_path, leftover) = finish(dir, name, &part)?;
    guard.0 = None;
    set(progress, |p| {
        p.name = file_name(&final_path);
        if leftover {
            p.warning = Some(format!("{} blieb liegen", file_name(&part)));
        }
    });
    Ok(final_path)
}

/// Gibt der Teildatei ihren endgültigen Namen, ohne eine vorhandene Datei
/// zu ersetzen: ein harter Link schlägt fehl, wenn das Ziel existiert.
/// Dateisysteme ohne harte Links (etwa exFAT) bekommen Prüfen und
/// Umbenennen.
/// Gibt zurück, ob die Teildatei nach einem harten Link liegen blieb.
fn finish(dir: &Path, name: &str, part: &Path) -> Result<(PathBuf, bool), String> {
    for _ in 0..5 {
        let target = unique_path_ignoring(dir, name, part).ok_or("kein freier Dateiname")?;
        match fs::hard_link(part, &target) {
            Ok(()) => {
                let leftover = fs::remove_file(part).is_err() && fs::remove_file(part).is_err();
                return Ok((target, leftover));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => match rename_noreplace(part, &target) {
                Ok(()) => return Ok((target, false)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            },
        }
    }
    Err("kein freier Dateiname".into())
}

/// Umbenennen, das ein vorhandenes Ziel nie ersetzt (Linux: renameat2
/// mit RENAME_NOREPLACE, macOS: renamex_np mit RENAME_EXCL). Kann das
/// Dateisystem das nicht, bleibt Prüfen und Umbenennen.
fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let (Ok(a), Ok(b)) = (
            CString::new(from.as_os_str().as_bytes()),
            CString::new(to.as_os_str().as_bytes()),
        ) else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        // SAFETY: beide Zeiger sind gültige, nullterminierte Pfade.
        #[cfg(target_os = "linux")]
        let rc = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        // SAFETY: wie oben.
        #[cfg(target_os = "macos")]
        let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::ENOTSUP) => {}
            _ => return Err(err),
        }
    }
    match to.symlink_metadata() {
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::rename(from, to),
        Err(e) => Err(e),
    }
}

/// Wie [`unique_path`], aber die eigene Teildatei belegt keinen Namen.
fn unique_path_ignoring(dir: &Path, name: &str, own_part: &Path) -> Option<PathBuf> {
    let free = |n: &str| {
        let p = dir.join(n);
        let part = dir.join(format!("{n}.part"));
        let part_free = part == own_part || part.symlink_metadata().is_err();
        (p.symlink_metadata().is_err() && part_free).then_some(p)
    };
    if let Some(p) = free(name) {
        return Some(p);
    }
    let (stem, ext) = split_ext(name);
    (2..1000).find_map(|i| free(&format!("{stem} ({i}){ext}")))
}

/// Schreibt `image` als PNG unter einem freien Namen in `dir`. Erst in
/// eine neue Datei (create_new), damit nie etwas überschrieben wird.
/// Schreibt `bytes` in eine neue Datei `name` in `dir`, ohne etwas zu
/// überschreiben (bei Namensgleichheit „name 2“ usw.).
pub fn write_new_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Erst in `name.part` schreiben und dann umbenennen: Bricht Rusty
    // mittendrin ab, liegt keine halbe Datei unter dem fertigen Namen.
    for _ in 0..5 {
        let target = unique_path(dir, name).ok_or("kein freier Dateiname")?;
        let part = part_path(&target);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&part) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        };
        // Räumt die Teildatei bei Fehlern weg. Nach Erfolg abgeschaltet:
        // Unter dem alten Namen könnte inzwischen eine fremde Teildatei
        // liegen.
        let mut guard = PartGuard(Some(part.clone()));
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| e.to_string())?;
        drop(file);
        let (path, _) = finish(dir, name, &part)?;
        guard.0 = None;
        return Ok(path);
    }
    Err("kein freier Dateiname".into())
}

fn write_png(dir: &Path, name: &str, image: &image::RgbaImage) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for _ in 0..5 {
        let path = unique_path(dir, name).ok_or("kein freier Dateiname")?;
        let file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        };
        let mut writer = std::io::BufWriter::new(file);
        let encoded = image::DynamicImage::ImageRgba8(image.clone())
            .write_to(&mut writer, image::ImageFormat::Png)
            .map_err(|e| e.to_string())
            .and_then(|()| writer.flush().map_err(|e| e.to_string()));
        if let Err(e) = encoded {
            drop(writer);
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        return Ok(path);
    }
    Err("kein freier Dateiname".into())
}

/// Ortszeit als „2026-12-22 um 08.15.03“ (wie macOS-Bildschirmfotos).
pub fn timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    format_local(now + local_offset(now))
}

/// Verschiebung der Ortszeit gegen UTC in Sekunden.
pub(crate) fn local_offset(now: i64) -> i64 {
    #[cfg(unix)]
    {
        let t = now as libc::time_t;
        // SAFETY: localtime_r schreibt nur in das übergebene tm.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return tm.tm_gmtoff as i64;
        }
    }
    let _ = now;
    0
}

/// Sekunden seit 1970 (schon in Ortszeit) als Datum und Uhrzeit.
fn format_local(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    // Algorithmus von Howard Hinnant (days_from_civil umgekehrt).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} um {:02}.{:02}.{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn copy(
    reader: &mut dyn Read,
    file: &mut File,
    dir: &Path,
    ctx: &egui::Context,
    progress: &Mutex<Progress>,
    cancel: &AtomicBool,
    mut reservation: Option<&mut Reservation>,
) -> Result<(), String> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut received = 0u64;
    let mut checked = 0u64;
    let mut last = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("abgebrochen".into());
        }
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        received += n as u64;
        if let Some(r) = reservation.as_deref_mut() {
            r.written(n as u64);
        }
        // Ein endloser Strom darf die Platte nicht füllen.
        if received - checked > 32 << 20 {
            checked = received;
            if free_space(dir).is_some_and(|free| free < MIN_FREE) {
                return Err("Platte fast voll".into());
            }
        }
        if last.elapsed() > Duration::from_millis(100) {
            set(progress, |p| {
                p.received = received;
                p.last_data = Instant::now();
            });
            ctx.request_repaint();
            last = Instant::now();
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    set(progress, |p| p.received = received);
    Ok(())
}

/// Freier Platz im Ordner (nur Unix).
#[cfg(unix)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` ist nullterminiert, `stat` ein gültiger Puffer.
    let ok = unsafe { libc::statvfs(path.as_ptr(), &mut stat) } == 0;
    #[allow(clippy::unnecessary_cast)]
    ok.then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_space(_dir: &Path) -> Option<u64> {
    None
}

/// Markiert die Datei unter macOS als aus dem Internet geladen, damit
/// Gatekeeper beim Öffnen nachfragt.
#[cfg(target_os = "macos")]
fn quarantine(path: &Path) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let value = format!("0081;{secs:x};Rusty;");
    let (Ok(path), Ok(name)) = (
        CString::new(path.as_os_str().as_bytes()),
        CString::new("com.apple.quarantine"),
    ) else {
        return Err("ungültiger Pfad".into());
    };
    // SAFETY: Beide Zeiger sind gültige, nullterminierte Zeichenketten;
    // der Wert ist ein Puffer der angegebenen Länge.
    let rc = unsafe {
        libc::setxattr(
            path.as_ptr(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

#[cfg(not(target_os = "macos"))]
fn quarantine(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservierung_schrumpft_mit_geschriebenen_bytes() {
        // Passt nicht: mehr als frei minus Mindestreserve.
        assert!(Reservation::take(10, || Some(MIN_FREE)).is_err());
        // Riesige Größenangaben laufen nicht über.
        assert!(Reservation::take(u64::MAX, || Some(1 << 40)).is_err());
        // Unbekannter freier Platz: nichts reservieren, nicht ablehnen.
        assert_eq!(Reservation::take(5, || None).unwrap().0.0, 0);
        let (mut r, _) = Reservation::take(1000, || Some(u64::MAX / 2)).unwrap();
        r.written(600);
        assert_eq!(r.0, 400);
        r.written(10_000);
        assert_eq!(r.0, 0);
    }

    #[test]
    fn namen_werden_bereinigt() {
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("..\\boot.ini"), "boot.ini");
        assert_eq!(sanitize_name(".bashrc"), "bashrc");
        assert_eq!(sanitize_name("a<b>:c?.txt"), "a_b__c_.txt");
        assert_eq!(sanitize_name("  "), "download");
        assert_eq!(sanitize_name("con.txt"), "_con.txt");
        assert_eq!(sanitize_name("COM1"), "_COM1");
        assert_eq!(sanitize_name("bericht.pdf. "), "bericht.pdf");
        let long = format!("{}.zip", "ä".repeat(150));
        let short = sanitize_name(&long);
        assert!(short.len() <= 200 && short.ends_with(".zip"));
    }

    #[test]
    fn name_aus_adresse_und_kopfzeile() {
        let url = Url::parse("https://example.org/files/R%C3%BCst%20zeug.tar.gz?x=1").unwrap();
        assert_eq!(name_from_url(&url), "Rüst zeug.tar.gz");
        let root = Url::parse("https://example.org/").unwrap();
        assert_eq!(name_from_url(&root), "example.org.html");
        let data = Url::parse("data:image/png;base64,AAAA").unwrap();
        assert_eq!(name_from_url(&data), "download.png");
        assert_eq!(
            name_from_disposition("attachment; filename=\"a b.pdf\"").as_deref(),
            Some("a b.pdf")
        );
        assert_eq!(
            name_from_disposition("attachment; filename=x.txt; filename*=UTF-8''%C3%BC.txt")
                .as_deref(),
            Some("ü.txt")
        );
        assert_eq!(
            name_from_disposition("attachment; filename=\"../../evil.sh\"").as_deref(),
            Some("evil.sh")
        );
        assert_eq!(name_from_disposition("inline"), None);
    }

    #[test]
    fn eindeutige_namen() {
        let dir = std::env::temp_dir().join(format!("rusty-dl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, "a.tar.gz").unwrap(), dir.join("a.tar.gz"));
        fs::write(dir.join("a.tar.gz"), b"x").unwrap();
        fs::write(dir.join("a (2).tar.gz.part"), b"x").unwrap();
        assert_eq!(
            unique_path(&dir, "a.tar.gz").unwrap(),
            dir.join("a (3).tar.gz")
        );
        fs::write(dir.join("README"), b"x").unwrap();
        assert_eq!(unique_path(&dir, "README").unwrap(), dir.join("README (2)"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn datei_adressen_erkennen() {
        let yes = |s: &str| looks_like_download(&Url::parse(s).unwrap());
        assert!(yes("https://example.org/rusty-0.12.0.dmg"));
        assert!(yes("https://example.org/a/b/Setup.EXE?x=1"));
        assert!(!yes("https://example.org/index.html"));
        assert!(!yes("https://example.org/.zip"));
        assert!(!yes("file:///tmp/a.zip"));
    }

    #[test]
    fn seiten_werden_begrenzt() {
        let mut d = Downloads::new();
        let now = Instant::now();
        assert!(d.click_allowed(now));
        assert!(d.click_allowed(now));
        assert!(d.click_allowed(now));
        assert!(!d.click_allowed(now));
        assert!(d.click_allowed(now + CLICK_WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn namen_mit_sonderzeichen() {
        let url = Url::parse("https://e.org/a&b%3Bc.zip").unwrap();
        assert_eq!(name_from_url(&url), "a&b;c.zip");
        assert_eq!(
            name_from_disposition("attachment; filename*=UTF-8''a%26b.zip").as_deref(),
            Some("a&b.zip")
        );
        assert_eq!(
            name_from_disposition("attachment; filename=\"Bericht; Dezember.pdf\"").as_deref(),
            Some("Bericht; Dezember.pdf")
        );
        assert_eq!(
            name_from_disposition("attachment; filename=\"sag \\\"hallo\\\".txt\"").as_deref(),
            Some("sag _hallo_.txt")
        );
        // Richtungszeichen fallen weg: die echte Endung bleibt sichtbar.
        assert_eq!(sanitize_name("rechnung\u{202E}fdp.exe"), "rechnungfdp.exe");
        // Lange "Endung" zählt zum Namen; die Grenze gilt trotzdem.
        let long = format!("a.{}", "x".repeat(300));
        let cut = sanitize_name(&long);
        assert!(cut.len() <= 200 && cut.starts_with("a."));
    }

    #[test]
    fn lokale_adressen() {
        let local = |s: &str| is_local_host(&Url::parse(s).unwrap());
        assert!(local("http://localhost:8080/a.zip"));
        assert!(local("http://192.168.1.1/a.zip"));
        assert!(local("http://10.0.0.5/a.zip"));
        assert!(local("http://169.254.1.1/a.zip"));
        assert!(local("http://[::1]/a.zip"));
        assert!(local("http://[fd00::1]/a.zip"));
        assert!(local("http://drucker.local/a.zip"));
        assert!(!local("https://example.org/a.zip"));
        assert!(!local("http://8.8.8.8/a.zip"));
    }

    #[test]
    fn bestaetigung_und_liste() {
        let ctx = egui::Context::default();
        let mut d = Downloads::new();
        // Ohne Klick wartet alles auf Bestätigung (kein Thread startet).
        for i in 0..(MAX_CONFIRM + 5) {
            let url = Url::parse(&format!("https://example.org/{i}.zip")).unwrap();
            let page = Url::parse(&format!("https://seite{}.example/", i / 5)).unwrap();
            d.start(&ctx, url, None, Origin::Page, true, Some((1, page)));
        }
        assert_eq!(d.items.len(), MAX_CONFIRM);
        assert_eq!(d.dropped, 5);
        // Eine einzelne Seite bekommt höchstens fünf Rückfragen.
        let mut one = Downloads::new();
        let page = Url::parse("https://spam.example/").unwrap();
        for i in 0..8 {
            let url = Url::parse(&format!("https://spam.example/{i}.zip")).unwrap();
            one.start(&ctx, url, None, Origin::Page, true, Some((1, page.clone())));
        }
        assert_eq!(one.items.len(), MAX_CONFIRM_PER_PAGE);
        assert!(d.items.iter().all(|i| i.progress().state == State::Confirm));
        // Lokale Ziele fragen auch nach einem Klick nach.
        let mut d = Downloads::new();
        d.start(
            &ctx,
            Url::parse("http://192.168.0.1/cfg.bin").unwrap(),
            None,
            Origin::Click,
            true,
            None,
        );
        assert_eq!(d.items[0].progress().state, State::Confirm);
    }

    #[test]
    fn liste_behaelt_laufende() {
        let mut d = Downloads::new();
        let item = |state: State| Download {
            url: Url::parse("https://example.org/a.zip").unwrap(),
            suggested: None,
            by_extension: false,
            progress: Arc::new(Mutex::new(Progress::new(state, "a.zip".into()))),
            cancel: Arc::new(AtomicBool::new(false)),
            source: None,
        };
        d.items.push(item(State::Running));
        for _ in 0..MAX_ITEMS + 10 {
            d.items.push(item(State::Done));
        }
        d.trim();
        assert_eq!(d.items.len(), MAX_ITEMS);
        assert_eq!(d.items[0].progress().state, State::Running);
        // Abbrechen zeigt sofort "Abgebrochen", auch ohne Thread.
        d.items[0].cancel();
        assert_eq!(d.items[0].progress().state, State::Cancelled);
    }

    #[test]
    fn umbenennen_ersetzt_nichts() {
        let dir = std::env::temp_dir().join(format!("rusty-dl-fin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let part = dir.join("a.txt.part");
        fs::write(&part, b"neu").unwrap();
        // Inzwischen hat jemand "a.txt" angelegt.
        fs::write(dir.join("a.txt"), b"alt").unwrap();
        let (done, leftover) = finish(&dir, "a.txt", &part).unwrap();
        assert!(!leftover);
        assert_eq!(done, dir.join("a (2).txt"));
        assert_eq!(fs::read(dir.join("a.txt")).unwrap(), b"alt");
        assert_eq!(fs::read(&done).unwrap(), b"neu");
        assert!(!part.exists());
        // Auch der Ausweichweg ersetzt nichts.
        fs::write(&part, b"x").unwrap();
        let err = rename_noreplace(&part, &dir.join("a.txt")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(dir.join("a.txt")).unwrap(), b"alt");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_adresse_wird_gespeichert() {
        let dir = std::env::temp_dir().join(format!("rusty-dl-data-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let progress = Mutex::new(Progress::new(State::Running, String::new()));
        let ctx = egui::Context::default();
        let path = save(
            &dir,
            "hallo.txt",
            Some(5),
            &mut &b"Hallo"[..],
            &ctx,
            &progress,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"Hallo");
        assert!(!dir.join("hallo.txt.part").exists());
        // Abbruch: keine Reste.
        let err = save(
            &dir,
            "weg.txt",
            None,
            &mut &b"x"[..],
            &ctx,
            &progress,
            &AtomicBool::new(true),
        );
        assert!(err.is_err());
        assert!(fs::read_dir(&dir).unwrap().count() == 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn datum_fuer_bildschirmfotos() {
        assert_eq!(format_local(0), "1970-01-01 um 00.00.00");
        // 2026-12-22 08:15:03 UTC
        assert_eq!(format_local(1_797_927_303), "2026-12-22 um 08.15.03");
        assert_eq!(format_local(951_782_400), "2000-02-29 um 00.00.00");
    }

    #[test]
    fn bildschirmfoto_wird_gespeichert() {
        let dir = std::env::temp_dir().join(format!("rusty-shot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let image = image::RgbaImage::from_pixel(4, 3, image::Rgba([200, 80, 20, 255]));
        let a = write_png(&dir, "Foto.png", &image).unwrap();
        let b = write_png(&dir, "Foto.png", &image).unwrap();
        assert_ne!(a, b);
        assert_eq!(image::open(&b).unwrap().width(), 4);
        let _ = fs::remove_dir_all(&dir);
    }
}

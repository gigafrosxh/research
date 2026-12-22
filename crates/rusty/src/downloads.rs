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
    /// Der Nutzer selbst (Kontextmenü, Adressleiste, "Trotzdem laden").
    User,
    /// Die Seite (Link mit `download`, Link auf eine Datei). Begrenzt.
    Page,
}

/// So viele Downloads darf eine Seite in [`PAGE_WINDOW`] anstoßen.
const PAGE_LIMIT: usize = 3;
const PAGE_WINDOW: Duration = Duration::from_secs(10);
/// Höchstens so viele Einträge merkt sich die Liste.
const MAX_ITEMS: usize = 200;

/// Zustand eines Downloads.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    Done,
    Failed(String),
    Cancelled,
    /// Von der Seite angestoßen, aber über der Begrenzung: wartet auf den
    /// Nutzer.
    Blocked,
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
}

pub struct Download {
    pub url: Url,
    suggested: Option<String>,
    progress: Arc<Mutex<Progress>>,
    cancel: Arc<AtomicBool>,
}

impl Download {
    pub fn progress(&self) -> Progress {
        self.progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Was die Liste von der App will.
pub enum Request {
    ShowInFolder(PathBuf),
}

pub struct Downloads {
    items: Vec<Download>,
    page_starts: VecDeque<Instant>,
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
            page_starts: VecDeque::new(),
            open: false,
            just_opened: false,
            anchor: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Startet einen Download. Seiten dürfen nur wenige in kurzer Zeit
    /// anstoßen; weitere warten als "Blockiert" auf den Nutzer.
    pub fn start(
        &mut self,
        ctx: &egui::Context,
        url: Url,
        suggested: Option<String>,
        origin: Origin,
    ) {
        let blocked = origin == Origin::Page && !self.page_allowed(Instant::now());
        let name = suggested
            .as_deref()
            .map(sanitize_name)
            .unwrap_or_else(|| name_from_url(&url));
        let progress = Arc::new(Mutex::new(Progress {
            state: if blocked {
                State::Blocked
            } else {
                State::Running
            },
            received: 0,
            total: None,
            name,
            path: None,
        }));
        let item = Download {
            url,
            suggested,
            progress,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        if !blocked {
            spawn(ctx, &item);
        }
        self.items.insert(0, item);
        self.items.truncate(MAX_ITEMS);
        // Neue Downloads zeigen sich sofort.
        self.open = true;
        self.just_opened = true;
        ctx.request_repaint();
    }

    fn page_allowed(&mut self, now: Instant) -> bool {
        while self
            .page_starts
            .front()
            .is_some_and(|t| now.duration_since(*t) > PAGE_WINDOW)
        {
            self.page_starts.pop_front();
        }
        if self.page_starts.len() >= PAGE_LIMIT {
            return false;
        }
        self.page_starts.push_back(now);
        true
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
                            for (i, item) in self.items.iter().enumerate() {
                                match row_ui(ui, item) {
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
        if (pressed_outside && !just_opened) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.open = false;
        }
        if let Some(i) = remove {
            self.items.remove(i);
        }
        if let Some(i) = retry {
            let item = self.items.remove(i);
            self.start(ctx, item.url, item.suggested, Origin::User);
        }
        if clear {
            self.items.retain(|d| d.progress().state == State::Running);
        }
        if request.is_some() {
            self.open = false;
        }
        request
    }

    /// Bricht alle laufenden Downloads ab (beim Beenden).
    pub fn cancel_all(&self) {
        for item in &self.items {
            item.cancel();
        }
    }
}

enum RowAction {
    Cancel,
    Remove,
    Retry,
    Open(PathBuf),
    Show(PathBuf),
}

fn row_ui(ui: &mut egui::Ui, item: &Download) -> Option<RowAction> {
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
                State::Done => (size(p.received), theme::text_dim()),
                State::Failed(e) => (format!("Fehlgeschlagen: {e}"), theme::amber()),
                State::Cancelled => ("Abgebrochen".to_owned(), theme::text_dim()),
                State::Blocked => (
                    "Von der Seite angestoßen, blockiert".to_owned(),
                    theme::amber(),
                ),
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
                        .add(small(icon::X_CIRCLE))
                        .on_hover_text("Abbrechen")
                        .clicked()
                    {
                        action = Some(RowAction::Cancel);
                    }
                }
                (State::Done, Some(path)) => {
                    if ui
                        .add(small(icon::FOLDER_OPEN))
                        .on_hover_text("Im Explorer zeigen")
                        .clicked()
                    {
                        action = Some(RowAction::Show(path.clone()));
                    }
                    if ui
                        .add(small(icon::ARROW_SQUARE_OUT))
                        .on_hover_text("Öffnen")
                        .clicked()
                    {
                        action = Some(RowAction::Open(path.clone()));
                    }
                }
                (State::Blocked, _) => {
                    if ui.add(small(icon::X)).on_hover_text("Verwerfen").clicked() {
                        action = Some(RowAction::Remove);
                    }
                    if ui
                        .add(small(icon::DOWNLOAD_SIMPLE))
                        .on_hover_text("Trotzdem laden")
                        .clicked()
                    {
                        action = Some(RowAction::Retry);
                    }
                }
                _ => {
                    if ui.add(small(icon::X)).on_hover_text("Entfernen").clicked() {
                        action = Some(RowAction::Remove);
                    }
                    if ui
                        .add(small(icon::ARROW_CLOCKWISE))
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
    url::form_urlencoded::parse(format!("x={}", s.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// Liest den Dateinamen aus `Content-Disposition` (`filename*` vor
/// `filename`).
pub fn name_from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for part in header.split(';').skip(1) {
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
            plain = Some(value.trim_matches('"').replace("\\\"", "\""));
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

/// Teilt in Stamm und Endung (mit Punkt); `.tar.gz` und Co. bleiben ganz.
fn split_ext(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for double in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(double) && name.len() > double.len() {
            let at = name.len() - double.len();
            return (&name[..at], &name[at..]);
        }
    }
    match name.rfind('.') {
        Some(at) if at > 0 => (&name[..at], &name[at..]),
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

fn spawn(ctx: &egui::Context, item: &Download) {
    let ctx = ctx.clone();
    let url = item.url.clone();
    let suggested = item.suggested.clone();
    let progress = item.progress.clone();
    let cancel = item.cancel.clone();
    let result = std::thread::Builder::new()
        .name("rusty-download".into())
        .spawn({
            let progress = progress.clone();
            move || {
                let outcome = run(&ctx, &url, suggested, &progress, &cancel);
                if let Ok(mut p) = progress.lock() {
                    p.state = match outcome {
                        Ok(path) => {
                            p.path = Some(path);
                            State::Done
                        }
                        Err(_) if cancel.load(Ordering::Relaxed) => State::Cancelled,
                        Err(e) => State::Failed(e),
                    };
                }
                ctx.request_repaint();
            }
        });
    if let Err(e) = result
        && let Ok(mut p) = progress.lock()
    {
        p.state = State::Failed(format!("Kein Thread: {e}"));
    }
}

fn set(progress: &Mutex<Progress>, f: impl FnOnce(&mut Progress)) {
    if let Ok(mut p) = progress.lock() {
        f(&mut p);
    }
}

fn run(
    ctx: &egui::Context,
    url: &Url,
    suggested: Option<String>,
    progress: &Mutex<Progress>,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    let dir = download_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Ordner {}: {e}", dir.display()))?;
    match url.scheme() {
        "data" => {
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
            save(&dir, &name, &mut bytes.as_slice(), ctx, progress, cancel)
        }
        "http" | "https" => {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .user_agent(concat!("Rusty/", env!("CARGO_PKG_VERSION")))
                .timeout_connect(Some(Duration::from_secs(20)))
                .timeout_recv_response(Some(Duration::from_secs(60)))
                .build()
                .into();
            let response = agent.get(url.as_str()).call().map_err(|e| e.to_string())?;
            let final_url = {
                use ureq::ResponseExt;
                Url::parse(&response.get_uri().to_string()).unwrap_or_else(|_| url.clone())
            };
            let disposition = response
                .headers()
                .get("content-disposition")
                .and_then(|v| v.to_str().ok())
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
            save(&dir, &name, &mut reader, ctx, progress, cancel)
        }
        other => Err(format!("{other}: wird nicht unterstützt")),
    }
}

/// Schreibt in `name.part` und benennt erst am Ende um. Bei Abbruch oder
/// Fehler bleibt nichts liegen.
fn save(
    dir: &Path,
    name: &str,
    reader: &mut dyn Read,
    ctx: &egui::Context,
    progress: &Mutex<Progress>,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    let target = unique_path(dir, name).ok_or("kein freier Dateiname")?;
    let part = target.with_file_name(format!(
        "{}.part",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download")
    ));
    let mut file: File = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(|e| format!("{}: {e}", part.display()))?;
    let result = copy(reader, &mut file, ctx, progress, cancel);
    drop(file);
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    // Inzwischen könnte der Name belegt sein: dann den nächsten freien.
    let final_path = if target.symlink_metadata().is_err() {
        target
    } else {
        unique_path(dir, name).ok_or("kein freier Dateiname")?
    };
    fs::rename(&part, &final_path).map_err(|e| {
        let _ = fs::remove_file(&part);
        e.to_string()
    })?;
    quarantine(&final_path);
    set(progress, |p| p.name = file_name(&final_path));
    Ok(final_path)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn copy(
    reader: &mut dyn Read,
    file: &mut File,
    ctx: &egui::Context,
    progress: &Mutex<Progress>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut received = 0u64;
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
        if last.elapsed() > Duration::from_millis(100) {
            set(progress, |p| p.received = received);
            ctx.request_repaint();
            last = Instant::now();
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    set(progress, |p| p.received = received);
    Ok(())
}

/// Markiert die Datei unter macOS als aus dem Internet geladen, damit
/// Gatekeeper beim Öffnen nachfragt.
#[cfg(target_os = "macos")]
fn quarantine(path: &Path) {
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
        return;
    };
    // SAFETY: Beide Zeiger sind gültige, nullterminierte Zeichenketten;
    // der Wert ist ein Puffer der angegebenen Länge.
    unsafe {
        libc::setxattr(
            path.as_ptr(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn quarantine(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(d.page_allowed(now));
        assert!(d.page_allowed(now));
        assert!(d.page_allowed(now));
        assert!(!d.page_allowed(now));
        assert!(d.page_allowed(now + PAGE_WINDOW + Duration::from_secs(1)));
    }

    #[test]
    fn data_adresse_wird_gespeichert() {
        let dir = std::env::temp_dir().join(format!("rusty-dl-data-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let progress = Mutex::new(Progress {
            state: State::Running,
            received: 0,
            total: None,
            name: String::new(),
            path: None,
        });
        let ctx = egui::Context::default();
        let path = save(
            &dir,
            "hallo.txt",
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
            &mut &b"x"[..],
            &ctx,
            &progress,
            &AtomicBool::new(true),
        );
        assert!(err.is_err());
        assert!(fs::read_dir(&dir).unwrap().count() == 1);
        let _ = fs::remove_dir_all(&dir);
    }
}

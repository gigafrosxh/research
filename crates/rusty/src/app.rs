//! Hauptfenster: Seitenleiste, Tabs, Werkzeugleiste und Inhalt.
//!
//! Das Layout folgt dem Codex-Entwurf in `design/codex/index.html`: Die
//! Seitenleiste reicht über die volle Höhe und trägt oben die Ampel-Knöpfe,
//! rechts davon liegen Tab-Leiste, Werkzeugleiste und Inhalt.

use std::path::PathBuf;

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_phosphor::regular as icon;

use crate::bookmarks::{self, BookmarkAction, BookmarksPage};
use crate::explorer::{self, ExplorerTab};
use crate::history::{self, History, Source, Suggestion};
use crate::palette::{Command, Palette, TabInfo, Target};
use crate::readinglist::{self, ReadingAction, ReadingPage};
use crate::search::{IndexTab, SearchAction, SearchService, SearchTab, VisitIndexer};
use crate::settings::{self, Settings, Startup};
use crate::settings_page::{self, SettingsAction};
use crate::web::{self, Engine, WebTab};
use crate::{tags, theme};

/// Was ein Tab zeigt.
enum TabKind {
    /// Startseite mit Suchfeld und Schnellzugriffen.
    Start,
    /// Eine Webseite.
    Web(Box<WebTab>),
    /// Ein Ordner im Datei-Explorer.
    Files(Box<ExplorerTab>),
    /// Ergebnisse der eigenen Suchmaschine.
    Search(Box<SearchTab>),
    /// Verwaltung des Suchindex und des Crawlers.
    Index(Box<IndexTab>),
    /// Einstellungen.
    Settings,
    /// Lesezeichen verwalten, importieren, exportieren.
    Bookmarks(Box<BookmarksPage>),
    /// Leseliste.
    Reading(Box<ReadingPage>),
    /// Browserverlauf.
    History(String),
    /// Alle Dateien und Ordner mit einem Tag.
    Tagged(String),
}

struct Tab {
    kind: TabKind,
    /// Angeheftet: schmal, links, Cmd+W schließt ihn nicht versehentlich.
    pinned: bool,
}

impl Tab {
    fn title(&self) -> String {
        match &self.kind {
            TabKind::Start => "Start".to_owned(),
            TabKind::Web(w) => w.title(),
            TabKind::Files(f) => f.title(),
            TabKind::Search(s) => format!("{} – Suche", s.query),
            TabKind::Index(_) => "Suchindex".to_owned(),
            TabKind::Settings => "Einstellungen".to_owned(),
            TabKind::History(_) => "Verlauf".to_owned(),
            TabKind::Bookmarks(_) => "Lesezeichen".to_owned(),
            TabKind::Reading(_) => "Leseliste".to_owned(),
            TabKind::Tagged(tag) => format!("Tag: {tag}"),
        }
    }

    fn icon(&self) -> (&'static str, Color32) {
        match &self.kind {
            TabKind::Start => (icon::GEAR_SIX, theme::rust()),
            TabKind::Web(_) => (icon::GLOBE, theme::text_dim()),
            TabKind::Files(_) => (icon::FOLDER_SIMPLE, theme::rust()),
            TabKind::Search(_) => (icon::MAGNIFYING_GLASS, theme::rust()),
            TabKind::Index(_) => (icon::DATABASE, theme::rust()),
            TabKind::Settings => (icon::SLIDERS_HORIZONTAL, theme::rust()),
            TabKind::History(_) => (icon::CLOCK_COUNTER_CLOCKWISE, theme::rust()),
            TabKind::Bookmarks(_) => (icon::BOOKMARKS_SIMPLE, theme::rust()),
            TabKind::Reading(_) => (icon::EYEGLASSES, theme::rust()),
            TabKind::Tagged(tag) => (icon::TAG, tags::color(tag)),
        }
    }

    /// Adresse für die gespeicherte Sitzung. Suchen bekommen eine eigene
    /// interne Adresse, damit z. B. die Suche nach „main.rs“ nach einem
    /// Neustart nicht als Website https://main.rs/ geöffnet wird.
    fn session_address(&self) -> String {
        match &self.kind {
            TabKind::Search(s) => {
                let q: String = url::form_urlencoded::byte_serialize(s.query.as_bytes()).collect();
                format!("{SEARCH_PREFIX}{q}")
            }
            _ => self.address(),
        }
    }

    fn address(&self) -> String {
        match &self.kind {
            TabKind::Start => String::new(),
            TabKind::Web(w) => w.url().to_string(),
            TabKind::Files(f) => f.path.display().to_string(),
            TabKind::Search(s) => s.query.clone(),
            TabKind::Index(_) => INDEX_ADDRESS.to_owned(),
            TabKind::Settings => SETTINGS_ADDRESS.to_owned(),
            TabKind::History(_) => HISTORY_ADDRESS.to_owned(),
            TabKind::Bookmarks(_) => BOOKMARKS_ADDRESS.to_owned(),
            TabKind::Reading(_) => READING_ADDRESS.to_owned(),
            TabKind::Tagged(tag) => format!("{TAG_PREFIX}{tag}"),
        }
    }
}

/// Interne Adresse der Seite „Suchindex“.
const INDEX_ADDRESS: &str = "rusty:index";
/// Interne Adresse der Einstellungen.
const SETTINGS_ADDRESS: &str = "rusty:settings";
/// Interne Adresse einer Suche in der gespeicherten Sitzung.
const SEARCH_PREFIX: &str = "rusty:search?q=";
/// Interne Adresse einer Tag-Übersicht, gefolgt vom Namen des Tags.
const TAG_PREFIX: &str = "rusty:tag/";
/// Interne Adresse des Verlaufs.
const HISTORY_ADDRESS: &str = "rusty:history";
/// Interne Adresse der Lesezeichen-Verwaltung.
const BOOKMARKS_ADDRESS: &str = "rusty:bookmarks";
/// Interne Adresse der Leseliste.
const READING_ADDRESS: &str = "rusty:reading";
/// So viele Lesezeichen zeigt die Seitenleiste, der Rest steht unter
/// „Alle Lesezeichen“.
const SIDEBAR_BOOKMARKS: usize = 12;
/// Höchstzahl Vorschläge unter der Adressleiste.
const SUGGESTIONS: usize = 8;

/// Feste Kennung der Adressleiste, damit andere Stellen sehen, ob gerade
/// darin getippt wird.
fn address_bar_id() -> egui::Id {
    egui::Id::unique("rusty-address-bar")
}

/// Aktionen, die nach dem Zeichnen ausgeführt werden.
enum Action {
    OpenIndex,
    OpenHistory,
    OpenBookmarks,
    Bookmarks(BookmarkAction),
    OpenReading,
    Reading(ReadingAction),
    /// Die Seite im Tab mit diesem Index für später merken.
    ReadLater(usize),
    RemoveVisit(String),
    ClearVisits,
    OpenSettings,
    ToggleBookmark,
    Settings(SettingsAction),
    Remember(String),
    NewTab,
    CloseTab(usize),
    Select(usize),
    Navigate(String),
    /// Immer als Suche behandeln, auch wenn es wie eine Adresse aussieht
    /// (z. B. „main.rs“ aus „Letzte Suchen“).
    Search(String),
    OpenFolder(PathBuf),
    OpenFolderNewTab(PathBuf),
    /// Zuletzt geschlossenen Tab wieder öffnen.
    ReopenTab,
    /// Tab von einer Stelle an eine andere schieben.
    MoveTab(usize, usize),
    /// Aktiven Tab schließen (Cmd+W); angeheftete bleiben.
    CloseActive,
    /// Alle anderen nicht angehefteten Tabs schließen.
    CloseOthers(usize),
    /// Nicht angeheftete Tabs rechts davon schließen.
    CloseRight(usize),
    /// Tab anheften (`true`) oder lösen.
    Pin(usize, bool),
    ToggleSidebar,
    SetMode(theme::Mode),
    /// Zoom ändern; `None` setzt auf 100 % zurück.
    Zoom(Option<f32>),
    OpenPalette,
    /// Cmd+F: Seitensuche im Web-Tab, Filter im Explorer.
    Find,
    /// Cmd+Shift+R: Leseansicht im Web-Tab.
    ToggleReader,
    /// Geteilte Ansicht: Tab neben dem aktiven zeigen (`None` beendet sie,
    /// `Some(None)` wählt selbst einen Nachbarn).
    Split(Option<Option<usize>>),
    /// Sichtbaren Teil der Seite als PNG speichern.
    Screenshot,
    /// Adresse bzw. Pfad des aktiven Tabs kopieren.
    CopyAddress,
    /// Host nicht mehr als Kachel auf der Startseite zeigen.
    HideSite(String),
    /// Ordner aus „Zuletzt geöffnet“ nehmen.
    ForgetFolder(String),
    /// Explorer im aktiven Tab zwischen Raster und Liste umschalten.
    ToggleGrid,
    Back,
    Forward,
    Up,
    Reload,
}

pub struct RustyApp {
    ctx: egui::Context,
    /// Servo startet erst, wenn die erste Webseite geöffnet wird. Das spart
    /// beim Start Zeit und Speicher, wenn nur Dateien oder Suche gebraucht
    /// werden.
    engine: Option<Engine>,
    search: SearchService,
    settings: Settings,
    settings_path: Option<PathBuf>,
    /// `false`, wenn die Einstellungsdatei existiert, aber nicht lesbar war:
    /// dann nie überschreiben.
    settings_writable: bool,
    /// Zuletzt erfolgreich gespeicherte Sitzung; nach einem Fehlschlag wird
    /// beim nächsten Durchlauf erneut gespeichert.
    session_saved: Option<(Vec<String>, usize, usize)>,
    /// Zuletzt angewendetes Systemdesign (für „Wie das System“).
    system_theme: Option<egui::Theme>,
    tabs: Vec<Tab>,
    active: usize,
    address: String,
    address_focus: bool,
    address_editing: bool,
    actions: Vec<Action>,
    /// Downloads dieser Sitzung.
    downloads: crate::downloads::Downloads,
    /// Popover des Tracker-Blockers offen, und wo sein Knopf sitzt.
    blocker_open: bool,
    /// Zweiter sichtbarer Tab der geteilten Ansicht (neben `active`).
    split: Option<usize>,
    /// Kurze Bestätigung in der Statusleiste („Adresse kopiert“).
    flash: Option<(String, std::time::Instant)>,
    blocker_anchor: Option<(egui::Rect, egui::Id)>,
    /// Zeitpunkt der letzten Prüfung, ob sich die offenen Tabs geändert
    /// haben (für das Sichern der Sitzung nach einem Absturz).
    session_checked: std::time::Instant,
    /// Startzeitpunkt des Programms; wird nach dem ersten Bild geleert.
    started: Option<std::time::Instant>,
    history: History,
    history_path: Option<PathBuf>,
    history_dirty: bool,
    /// Nimmt besuchte Seiten in den Suchindex auf; startet beim ersten Besuch.
    visit_indexer: Option<VisitIndexer>,
    /// Vorschläge für die aktuelle Eingabe (Eingabe, Liste).
    suggestions: (String, Vec<Suggestion>),
    /// Markierter Vorschlag (Pfeiltasten).
    suggestion_index: Option<usize>,
    /// Maus war im letzten Bild über der Vorschlagsliste: Liste offen
    /// lassen, auch wenn das Feld beim Klicken den Fokus verliert.
    suggestions_hovered: bool,
    /// Seit dem Fokussieren wurde in der Adressleiste getippt.
    address_typed: bool,
    /// Adressen zuletzt geschlossener Tabs, neueste zuletzt.
    closed: Vec<String>,
    /// Offene Befehlspalette (Cmd+K).
    palette: Option<Palette>,
    /// Index des Tabs, der gerade gezogen wird.
    tab_drag: Option<usize>,
}

/// Breite eines angehefteten Tabs (nur Symbol).
const PINNED_WIDTH: f32 = 40.0;

/// So viele geschlossene Tabs merkt sich Rusty.
const CLOSED_LIMIT: usize = 25;

/// So lange muss eine Adresse stehen, bevor sie in den Verlauf kommt.
const VISIT_SETTLE: std::time::Duration = std::time::Duration::from_secs(2);

/// Wie oft die Sitzung höchstens gesichert wird.
const SESSION_SAVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);

impl RustyApp {
    /// Erstellt das Fenster. `open` sind Adressen oder Pfade aus der
    /// Kommandozeile, die jeweils in einem eigenen Tab geöffnet werden.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: Vec<String>,
        started: std::time::Instant,
    ) -> Self {
        let settings_path = Settings::default_path();
        let (mut settings, settings_writable) = match settings_path.as_deref() {
            Some(path) => {
                let loaded = Settings::load(path);
                (loaded.settings, loaded.writable)
            }
            None => (Settings::default(), false),
        };
        theme::install_fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, settings.mode, settings.accent, settings.zoom);

        // Ist Rusty beim letzten Mal abgestürzt, werden Webseiten der Sitzung
        // nicht neu geladen: Eine Seite, die Servo zum Absturz bringt, soll
        // nicht bei jedem Start wieder zuschlagen.
        let crashed = !settings.clean_exit;
        // Kommandozeile geht vor, sonst je nach Einstellung die letzte Sitzung.
        let from_command_line = !open.is_empty();
        let (targets, active, pinned) = if from_command_line {
            (open, 0, 0)
        } else {
            match settings.startup {
                Startup::LetzteSitzung => (
                    settings.session.clone(),
                    settings.session_active,
                    settings.session_pinned,
                ),
                Startup::Startseite => (Vec::new(), 0, 0),
                Startup::Dateien => (vec!["~".to_owned()], 0, 0),
            }
        };
        // Pro Tab: (Adresse, angeheftet, war aktiv).
        let mut restore: Vec<(String, bool, bool)> = targets
            .into_iter()
            .enumerate()
            .map(|(i, t)| (t, i < pinned, i == active))
            .collect();
        let mut dropped = Vec::new();
        // Nur Seiten der alten Sitzung zurückhalten; was in der Kommandozeile
        // steht, will man jetzt sehen.
        if crashed && !from_command_line {
            restore.retain(|(t, ..)| {
                let web = t.starts_with("http://") || t.starts_with("https://");
                if web {
                    dropped.push(t.clone());
                }
                !web
            });
            if !dropped.is_empty() {
                eprintln!(
                    "Rusty: letzter Lauf nicht sauber beendet, Webseiten der Sitzung mit Cmd+Shift+T wieder öffnen"
                );
            }
        }
        // Läuft schon ein Rusty, speichert dieses Fenster nichts: Sonst
        // überschreiben sich beide Verlauf, Tags und Sitzung.
        let first = History::default_path()
            .as_deref()
            .and_then(|p| p.parent())
            .is_none_or(crate::store::claim_instance);
        let settings_writable = settings_writable && first;
        if !first {
            eprintln!("Rusty: läuft schon, dieses Fenster speichert nichts");
        }
        settings.clean_exit = false;
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            engine: None,
            search: SearchService::open(),
            settings,
            settings_path,
            settings_writable,
            session_saved: None,
            system_theme: cc.egui_ctx.system_theme(),
            tabs: vec![Tab {
                kind: TabKind::Start,
                pinned: false,
            }],
            active: 0,
            address: String::new(),
            address_focus: restore.iter().all(|(t, ..)| t.is_empty()),
            address_editing: false,
            actions: Vec::new(),
            downloads: crate::downloads::Downloads::new(),
            blocker_open: false,
            split: None,
            flash: None,
            blocker_anchor: None,
            session_checked: std::time::Instant::now(),
            started: Some(started),
            history: History::default_path()
                .as_deref()
                .map(History::load)
                .unwrap_or_default(),
            history_path: History::default_path(),
            history_dirty: false,
            visit_indexer: None,
            suggestions: (String::new(), Vec::new()),
            suggestion_index: None,
            suggestions_hovered: false,
            address_typed: false,
            // Nach einem Absturz nicht geladene Webseiten: über „Zuletzt
            // geschlossenen Tab öffnen“ einzeln zurückholen.
            closed: dropped.into_iter().rev().take(CLOSED_LIMIT).rev().collect(),
            palette: None,
            tab_drag: None,
        };
        let active = restore.iter().position(|(_, _, a)| *a).unwrap_or(0);
        let pinned: Vec<usize> = restore
            .iter()
            .enumerate()
            .filter(|(_, (_, p, _))| *p)
            .map(|(i, _)| i)
            .collect();
        for (i, (target, ..)) in restore.into_iter().enumerate() {
            if i > 0 {
                app.actions.push(Action::NewTab);
            }
            if !target.is_empty() {
                app.actions.push(Action::Navigate(target));
            }
        }
        // Angeheftete liegen vorne und behalten ihre Reihenfolge.
        for i in pinned {
            app.actions.push(Action::Pin(i, true));
        }
        // Immer auswählen: Ohne das bliebe der zuletzt geöffnete Tab aktiv.
        app.actions.push(Action::Select(active));
        // clean_exit = false sofort festhalten.
        app.write_settings();
        app
    }

    /// Zeigt die Befehlspalette, falls offen, und führt die Auswahl aus.
    fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some(palette) = &mut self.palette else {
            return;
        };
        let tabs: Vec<TabInfo> = self
            .tabs
            .iter()
            .map(|t| TabInfo {
                title: t.title(),
                address: t.address(),
                glyph: t.icon().0,
            })
            .collect();
        let Some(choice) = palette.show(ctx, &tabs, &self.settings.bookmarks, &self.history) else {
            return;
        };
        self.palette = None;
        let Some(target) = choice else {
            return;
        };
        let action = match target {
            Target::Tab(i) => Action::Select(i),
            Target::Open(address) => {
                // Lesezeichen und Verlauf in einem neuen Tab, außer der
                // aktuelle ist leer.
                if !matches!(self.tabs[self.active].kind, TabKind::Start) {
                    self.actions.push(Action::NewTab);
                }
                Action::Navigate(address)
            }
            Target::Folder(path) => Action::OpenFolderNewTab(path),
            Target::Command(c) => match c {
                Command::NewTab => Action::NewTab,
                Command::CloseTab => Action::CloseActive,
                Command::ReopenTab => Action::ReopenTab,
                Command::TogglePin => Action::Pin(self.active, !self.tabs[self.active].pinned),
                Command::Settings => Action::OpenSettings,
                Command::History => Action::OpenHistory,
                Command::Bookmarks => Action::OpenBookmarks,
                Command::ReadingList => Action::OpenReading,
                Command::ReadLater => Action::ReadLater(self.active),
                Command::Index => Action::OpenIndex,
                Command::Bookmark => Action::ToggleBookmark,
                Command::Sidebar => Action::ToggleSidebar,
                Command::Reload => Action::Reload,
                Command::Back => Action::Back,
                Command::Forward => Action::Forward,
                Command::Files => match dirs::home_dir() {
                    Some(home) => Action::OpenFolderNewTab(home),
                    None => return,
                },
                Command::ToggleGrid => Action::ToggleGrid,
                Command::Find => Action::Find,
                Command::Reader => Action::ToggleReader,
                Command::Split => Action::Split(if self.split.is_some() {
                    None
                } else {
                    Some(None)
                }),
                Command::Screenshot => Action::Screenshot,
                Command::CopyAddress => Action::CopyAddress,
                Command::Mode(m) => Action::SetMode(m),
                Command::ZoomIn => Action::Zoom(Some(0.1)),
                Command::ZoomOut => Action::Zoom(Some(-0.1)),
                Command::ZoomReset => Action::Zoom(None),
            },
        };
        self.actions.push(action);
    }

    /// Bildschirmfoto des aktiven Tabs.
    fn screenshot(&mut self, ctx: &egui::Context) {
        self.screenshot_tab(ctx, self.active);
    }

    /// Speichert den sichtbaren Teil der Webseite in Tab `i` als PNG.
    fn screenshot_tab(&mut self, ctx: &egui::Context, i: usize) {
        let Some(TabKind::Web(w)) = self.tabs.get(i).map(|t| &t.kind) else {
            self.flash = Some((
                "Bildschirmfotos gibt es nur für Webseiten".into(),
                std::time::Instant::now(),
            ));
            return;
        };
        let title = self.tabs[i].title();
        match w.snapshot() {
            Some(image) => self.downloads.save_screenshot(ctx, image, &title),
            None => {
                self.flash = Some((
                    "Bildschirmfoto nicht möglich".into(),
                    std::time::Instant::now(),
                ))
            }
        }
    }

    /// Schaltet die geteilte Ansicht. `None` beendet sie; `Some(None)`
    /// nimmt den rechten Nachbarn (oder linken, oder einen neuen Tab).
    fn set_split(&mut self, target: Option<Option<usize>>) {
        let Some(target) = target else {
            if let Some(TabKind::Web(w)) = self
                .split
                .take()
                .and_then(|s| self.tabs.get(s))
                .map(|t| &t.kind)
            {
                w.set_active(false);
            }
            return;
        };
        let other = match target {
            Some(i) if i < self.tabs.len() && i != self.active => i,
            _ if self.active + 1 < self.tabs.len() => self.active + 1,
            _ if self.active > 0 => self.active - 1,
            _ => {
                self.tabs.push(Tab {
                    kind: TabKind::Start,
                    pinned: false,
                });
                self.tabs.len() - 1
            }
        };
        if let Some(TabKind::Web(w)) = self.split.and_then(|s| self.tabs.get(s)).map(|t| &t.kind) {
            w.set_active(false);
        }
        self.split = Some(other);
        if let TabKind::Web(w) = &self.tabs[other].kind {
            w.set_shown();
        }
    }

    fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        self.tab_drag = None;
        let address = self.tabs[i].session_address();
        if !address.is_empty() {
            self.closed.retain(|a| *a != address);
            self.closed.push(address);
            if self.closed.len() > CLOSED_LIMIT {
                self.closed.remove(0);
            }
        }
        if self.tabs.len() == 1 {
            self.tabs[0] = Tab {
                kind: TabKind::Start,
                pinned: false,
            };
            self.active = 0;
            self.split = None;
            self.address.clear();
        } else {
            if let TabKind::Web(w) = &self.tabs[i].kind {
                w.set_active(false);
            }
            self.tabs.remove(i);
            self.split = match self.split {
                Some(s) if s == i => None,
                Some(s) if s > i => Some(s - 1),
                other => other,
            };
            let next = if self.active > i || self.active == self.tabs.len() {
                self.active.saturating_sub(1)
            } else {
                self.active
            };
            self.active = next;
            self.select(next);
        }
    }

    /// Anzahl angehefteter Tabs (sie stehen immer links).
    fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    /// Verschiebt einen Tab; angeheftete bleiben links, die übrigen rechts.
    /// Verschiebt einen Tab und gibt seine tatsächliche neue Stelle zurück
    /// (angeheftete Tabs bleiben links, die übrigen rechts davon).
    fn move_tab(&mut self, from: usize, to: usize) -> usize {
        if from >= self.tabs.len() {
            return from;
        }
        let pinned = self.tabs[from].pinned;
        let count = self.tabs.iter().filter(|t| t.pinned).count();
        let to = if pinned {
            to.min(count.saturating_sub(1))
        } else {
            to.max(count).min(self.tabs.len() - 1)
        };
        if from == to {
            return from;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = moved_index(self.active, from, to);
        self.split = self.split.map(|s| moved_index(s, from, to));
        to
    }

    /// Servo bei Bedarf starten.
    fn engine(&mut self) -> &Engine {
        if self.engine.is_none() {
            let engine = Engine::new(&self.ctx);
            engine
                .blocker()
                .borrow_mut()
                .set(self.settings.block_trackers, &self.settings.tracker_allow);
            self.engine = Some(engine);
        }
        self.engine.as_ref().expect("gerade gestartet")
    }

    /// Überträgt Blocker-Einstellungen auf die laufende Engine.
    fn sync_blocker(&self) {
        if let Some(engine) = &self.engine {
            engine
                .blocker()
                .borrow_mut()
                .set(self.settings.block_trackers, &self.settings.tracker_allow);
        }
    }

    /// Schreibt die Einstellungen samt aktueller Sitzung auf die Platte.
    fn save_settings(&mut self) {
        self.settings.session = self.tabs.iter().map(Tab::session_address).collect();
        self.settings.session_active = self.active;
        self.settings.session_pinned = self.pinned_count();
        self.write_settings();
    }

    fn write_settings(&mut self) {
        // Jede Änderung der Einstellungen läuft hier durch.
        self.sync_blocker();
        if !self.settings_writable {
            return;
        }
        let Some(path) = &self.settings_path else {
            return;
        };
        // Im Hintergrund: Die Datei wird mit sync_all geschrieben, das
        // kann auf langsamen Laufwerken spürbar dauern.
        match self.settings.to_bytes() {
            Ok(bytes) => {
                crate::store::save_later(path.clone(), bytes);
                self.session_saved = Some((
                    self.settings.session.clone(),
                    self.settings.session_active,
                    self.settings.session_pinned,
                ));
            }
            Err(err) => {
                eprintln!("Rusty: Einstellungen nicht gespeichert: {err}");
                self.session_saved = None;
            }
        }
    }

    fn save_history(&mut self) {
        let Some(path) = &self.history_path else {
            return;
        };
        // Letztes Schreiben gescheitert: erneut versuchen.
        if crate::store::take_failed(path) {
            self.history_dirty = true;
        }
        if !self.history_dirty {
            return;
        }
        // Schreiben im Hintergrund; der Verlauf kann 5.000 Einträge haben.
        match self.history.to_bytes() {
            Ok(bytes) => {
                crate::store::save_later(path.clone(), bytes);
                self.history_dirty = false;
            }
            Err(err) => eprintln!("Rusty: Verlauf nicht gespeichert: {err}"),
        }
    }

    /// Schreibt neue Seitenbesuche der Web-Tabs in den Verlauf.
    fn record_visits(&mut self) {
        // Fertig indexierte besuchte Seiten im Verlauf vermerken, damit
        // „Verlauf löschen“ sie auch aus dem Index nehmen kann.
        if let Some(indexer) = &self.visit_indexer {
            let mut orphans = Vec::new();
            for (visited, indexed) in indexer.finished() {
                if self.history.visits.iter().any(|v| v.url == visited) {
                    self.history_dirty |= self.history.set_indexed(&visited, &indexed);
                } else {
                    // Eintrag wurde gelöscht, während die Seite noch lud.
                    orphans.push(indexed);
                }
            }
            indexer.remove(orphans);
        }
        let now = history::now();
        let mut new_visits = Vec::new();
        for tab in &mut self.tabs {
            let TabKind::Web(w) = &mut tab.kind else {
                continue;
            };
            if w.state.loading.get() && w.recorded.is_some() {
                continue;
            }
            let url = w.url().to_string();
            let title = w.state.title.borrow().clone().unwrap_or_default();
            // Neue Adresse erst aufnehmen, wenn sie zwei Sekunden steht.
            // Seit wann diese Adresse steht; bei jedem Wechsel neu, auch
            // zurück zu einer schon erfassten Seite.
            if w.seen.as_ref().is_none_or(|(u, _)| *u != url) {
                w.seen = Some((url.clone(), std::time::Instant::now()));
            }
            let is_new = w.recorded.as_ref().is_none_or(|(u, _)| *u != url);
            if is_new
                && w.seen
                    .as_ref()
                    .is_some_and(|(_, t)| t.elapsed() < VISIT_SETTLE)
            {
                self.ctx.request_repaint_after(VISIT_SETTLE);
                continue;
            }
            match &w.recorded {
                Some((u, t)) if *u == url && *t == title => {}
                Some((u, _)) if *u == url => {
                    self.history_dirty |= self.history.set_title(&url, &title);
                    w.recorded = Some((url, title));
                }
                _ => {
                    let recorded = self.history.record(&url, &title, now);
                    self.history_dirty |= recorded;
                    if recorded && self.settings.index_visits && !crate::store::readonly() {
                        new_visits.push(url.clone());
                    }
                    w.recorded = Some((url, title));
                }
            }
        }
        // Über die Grenze weggefallene Einträge: ihre Seiten aus dem Index.
        let evicted = std::mem::take(&mut self.history.evicted);
        self.remove_from_index(evicted);
        if !new_visits.is_empty() {
            if self.visit_indexer.is_none() {
                self.visit_indexer = VisitIndexer::new(&self.search);
            }
            if let Some(indexer) = &self.visit_indexer {
                for url in &new_visits {
                    indexer.submit(url);
                }
            }
        }
    }

    /// Nimmt Seiten, die Rusty aus dem Verlauf indexiert hat, wieder aus
    /// dem Suchindex (im Hintergrund).
    fn remove_from_index(&mut self, urls: Vec<String>) {
        // Ein zweites Fenster ändert den Index nicht: Es speichert keinen
        // Verlauf, die Zuordnung zum Löschen ginge verloren.
        if urls.is_empty() || crate::store::readonly() {
            return;
        }
        if self.visit_indexer.is_none() {
            self.visit_indexer = VisitIndexer::new(&self.search);
        }
        if let Some(indexer) = &self.visit_indexer {
            indexer.remove(urls);
        }
    }

    /// Wechselt zur Lesezeichen-Verwaltung oder öffnet sie in einem neuen Tab.
    fn open_bookmarks(&mut self) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| matches!(t.kind, TabKind::Bookmarks(_)))
        {
            self.select(i);
            return;
        }
        let page = TabKind::Bookmarks(Box::default());
        if matches!(self.tabs[self.active].kind, TabKind::Start) {
            self.tabs[self.active].kind = page;
            self.address = BOOKMARKS_ADDRESS.to_owned();
            return;
        }
        self.tabs.push(Tab {
            kind: page,
            pinned: false,
        });
        let last = self.tabs.len() - 1;
        self.select(last);
    }

    /// Wechselt zur Leseliste oder öffnet sie in einem neuen Tab.
    fn open_reading(&mut self) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| matches!(t.kind, TabKind::Reading(_)))
        {
            self.select(i);
            return;
        }
        let page = TabKind::Reading(Box::default());
        if matches!(self.tabs[self.active].kind, TabKind::Start) {
            self.tabs[self.active].kind = page;
            self.address = READING_ADDRESS.to_owned();
            return;
        }
        self.tabs.push(Tab {
            kind: page,
            pinned: false,
        });
        let last = self.tabs.len() - 1;
        self.select(last);
    }

    /// Merkt die Seite im Tab `i` für später.
    fn read_later(&mut self, i: usize) {
        let Some(tab) = self.tabs.get(i) else {
            return;
        };
        if !matches!(tab.kind, TabKind::Web(_)) {
            self.flash = Some((
                "Nur Webseiten kommen auf die Leseliste".into(),
                std::time::Instant::now(),
            ));
            return;
        }
        let (title, address) = (tab.title(), tab.address());
        let note = match readinglist::add(
            &mut self.settings.reading_list,
            &title,
            &address,
            readinglist::now(),
        ) {
            readinglist::Added::Invalid => return,
            readinglist::Added::Yes => "Auf der Leseliste",
            readinglist::Added::DroppedUnread => {
                "Auf der Leseliste; sie war voll, die älteste ungelesene Seite fiel heraus"
            }
        };
        self.save_settings();
        let note = if self.settings_writable {
            note.to_owned()
        } else {
            format!("{note} (nur bis zum Beenden, Einstellungen sind schreibgeschützt)")
        };
        self.flash = Some((note, std::time::Instant::now()));
    }

    /// Führt aus, was die Lesezeichen-Seite verlangt, und sichert.
    fn bookmark_action(&mut self, action: BookmarkAction) {
        let list = &mut self.settings.bookmarks;
        let note = match action {
            BookmarkAction::Open(address) => {
                self.actions.push(Action::NewTab);
                self.actions.push(Action::Navigate(address));
                return;
            }
            BookmarkAction::Remove(i) => {
                if i >= list.len() {
                    return;
                }
                list.remove(i);
                None
            }
            BookmarkAction::Update(i, original, bookmark) => {
                // Nur das Lesezeichen ändern, das bearbeitet wurde, auch
                // wenn sich die Liste inzwischen verschoben hat.
                let at = match list.get(i) {
                    Some(b) if b.address == original => Some(i),
                    _ => list.iter().position(|b| b.address == original),
                };
                let Some(at) = at else {
                    return;
                };
                list[at] = bookmark;
                None
            }
            BookmarkAction::Move(from, to) => {
                if from >= list.len() || to >= list.len() {
                    return;
                }
                let item = list.remove(from);
                list.insert(to, item);
                None
            }
            BookmarkAction::Imported(result) => Some(match result {
                Ok(parsed) if parsed.bookmarks.is_empty() && parsed.skipped == 0 => {
                    "Keine Lesezeichen in der Datei gefunden.".to_owned()
                }
                Ok(parsed) => {
                    let total = parsed.bookmarks.len();
                    let added = bookmarks::merge(list, parsed.bookmarks);
                    let mut note = format!("{added} Lesezeichen übernommen.");
                    if total > added {
                        note.push_str(&format!(
                            "\n{} waren schon da oder über der Grenze von {}.",
                            total - added,
                            bookmarks::BOOKMARK_LIMIT
                        ));
                    }
                    if parsed.skipped > 0 {
                        note.push_str(&format!(
                            "\n{} Links übersprungen (keine Web- oder Ordner-Adresse, oder zu lang).",
                            parsed.skipped
                        ));
                    }
                    note
                }
                Err(e) => format!("Import fehlgeschlagen: {e}"),
            }),
            BookmarkAction::Export => {
                let html = bookmarks::export_html(list);
                let name = format!("Rusty Lesezeichen {}.html", crate::downloads::timestamp());
                let note = match crate::downloads::write_new_file(
                    &crate::downloads::download_dir(),
                    &name,
                    html.as_bytes(),
                ) {
                    Ok(path) => format!("Exportiert nach {}", path.display()),
                    Err(e) => format!("Export fehlgeschlagen: {e}"),
                };
                self.set_bookmarks_note(note);
                return;
            }
        };
        if let Some(note) = note {
            self.set_bookmarks_note(note);
        }
        self.save_settings();
    }

    fn set_bookmarks_note(&mut self, note: String) {
        for tab in &mut self.tabs {
            if let TabKind::Bookmarks(page) = &mut tab.kind {
                page.note = Some(note.clone());
            }
        }
    }

    /// Wechselt zum Verlauf oder öffnet ihn in einem neuen Tab.
    fn open_history(&mut self) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| matches!(t.kind, TabKind::History(_)))
        {
            self.select(i);
            return;
        }
        if matches!(self.tabs[self.active].kind, TabKind::Start) {
            self.tabs[self.active].kind = TabKind::History(String::new());
            self.address = HISTORY_ADDRESS.to_owned();
            return;
        }
        self.tabs.push(Tab {
            kind: TabKind::History(String::new()),
            pinned: false,
        });
        let last = self.tabs.len() - 1;
        self.select(last);
    }

    /// Sichert die Sitzung, wenn sich Tabs geändert haben oder das letzte
    /// Speichern fehlschlug, höchstens alle [`SESSION_SAVE_INTERVAL`].
    fn autosave_session(&mut self) {
        if self.session_checked.elapsed() < SESSION_SAVE_INTERVAL {
            return;
        }
        self.session_checked = std::time::Instant::now();
        self.save_history();
        if let Some(path) = &self.settings_path
            && crate::store::take_failed(path)
        {
            self.session_saved = None;
        }
        let session: Vec<String> = self.tabs.iter().map(Tab::session_address).collect();
        let current = Some((session, self.active, self.pinned_count()));
        if current != self.session_saved {
            self.save_settings();
        }
    }

    fn apply_theme(&self) {
        let s = &self.settings;
        theme::apply(&self.ctx, s.mode, s.accent, s.zoom);
    }

    fn select(&mut self, index: usize) {
        let index = index.min(self.tabs.len().saturating_sub(1));
        // Wählt man die andere Hälfte der geteilten Ansicht, tauschen die
        // beiden nur die Rolle; sonst ersetzt der neue Tab die aktive Hälfte.
        if self.split == Some(index) && index != self.active {
            self.split = Some(self.active);
        }
        if let Some(TabKind::Web(w)) = self.tabs.get(self.active).map(|t| &t.kind) {
            w.set_active(false);
        }
        self.active = index;
        if self.split == Some(self.active) {
            self.split = None;
        }
        if let Some(TabKind::Web(w)) = self.split.and_then(|s| self.tabs.get(s)).map(|t| &t.kind) {
            w.set_shown();
        }
        if let Some(TabKind::Web(w)) = self.tabs.get(self.active).map(|t| &t.kind) {
            w.set_active(true);
        }
        self.address = self
            .tabs
            .get(self.active)
            .map(Tab::address)
            .unwrap_or_default();
    }

    /// Startet die Downloads, die Seiten angestoßen haben, und zeigt die
    /// Download-Liste.
    fn start_downloads(&mut self, ctx: &egui::Context) {
        // Wünsche aus dem Kontextmenü einer Seite (gilt für den Tab selbst).
        for i in 0..self.tabs.len() {
            let TabKind::Web(w) = &self.tabs[i].kind else {
                continue;
            };
            for request in w.take_requests() {
                match request {
                    web::PageRequest::Screenshot => self.screenshot_tab(ctx, i),
                    web::PageRequest::CopyAddress => {
                        ctx.copy_text(self.tabs[i].address());
                        self.flash = Some(("Adresse kopiert".into(), std::time::Instant::now()));
                    }
                    web::PageRequest::ReadLater => self.actions.push(Action::ReadLater(i)),
                }
            }
        }
        for tab in &self.tabs {
            if let TabKind::Web(w) = &tab.kind {
                for request in w.take_downloads() {
                    self.downloads.start(
                        ctx,
                        request.url,
                        request.name,
                        request.origin,
                        request.by_extension,
                        request.source,
                    );
                }
            }
        }
        // Unter einer Datei-Adresse kam eine Webseite: in dem Tab zeigen,
        // der sie wollte, solange er noch auf derselben Seite steht; sonst
        // in einem neuen.
        for (url, source) in self.downloads.tick() {
            let origin_tab = source.and_then(|(id, page)| {
                self.tabs.iter().position(
                    |t| matches!(&t.kind, TabKind::Web(w) if w.id() == id && w.url() == page),
                )
            });
            if let Some(i) = origin_tab {
                // Den Tab nicht nach vorn holen: Die Antwort kann spät
                // kommen, während man längst woanders ist.
                if let TabKind::Web(w) = &self.tabs[i].kind {
                    w.load(url);
                }
            } else if let Some(w) = self.engine().open(url) {
                self.tabs.push(Tab {
                    kind: TabKind::Web(Box::new(w)),
                    pinned: false,
                });
                let last = self.tabs.len() - 1;
                self.select(last);
            }
            // Nicht überschreiben, was gerade in der Adressleiste getippt wird.
            if !ctx.memory(|m| m.has_focus(address_bar_id())) {
                self.address = self.tabs[self.active].address();
            }
        }
        if let Some(crate::downloads::Request::ShowInFolder(file)) = self.downloads.popover(ctx) {
            if let TabKind::Files(f) = &mut self.tabs[self.active].kind {
                f.reveal(ctx, file);
            } else {
                let parent = file.parent().map(PathBuf::from).unwrap_or_default();
                let mut explorer = ExplorerTab::new(ctx, parent);
                explorer.show_hidden = self.settings.show_hidden;
                explorer.select_when_loaded(file);
                self.tabs.push(Tab {
                    kind: TabKind::Files(Box::new(explorer)),
                    pinned: false,
                });
                let last = self.tabs.len() - 1;
                self.select(last);
            }
            self.address = self.tabs[self.active].address();
        }
    }

    /// Liste der blockierten Tracker unter dem Schild.
    fn blocker_popover(&mut self, ctx: &egui::Context) {
        if !self.blocker_open {
            return;
        }
        let (TabKind::Web(w), Some((anchor, id))) =
            (&self.tabs[self.active].kind, self.blocker_anchor)
        else {
            self.blocker_open = false;
            return;
        };
        let host = w.url().host_str().unwrap_or("").to_owned();
        let key = crate::blocker::site_key(&host);
        let allowed = self.settings.tracker_allow.contains(&key);
        let blocked = w.state.blocked.borrow().clone();
        let (choice, rect) = crate::blocker::popover(
            ctx,
            id,
            anchor,
            &host,
            &blocked,
            self.settings.block_trackers,
            allowed,
        );
        if let Some(crate::blocker::Choice::ToggleAllow) = choice {
            self.settings.toggle_tracker_allow(&host);
            self.write_settings();
            if let TabKind::Web(w) = &self.tabs[self.active].kind {
                w.reload();
            }
        }
        let outside = web::clicked_elsewhere(ctx, rect)
            && ctx
                .input(|i| i.pointer.interact_pos())
                .is_none_or(|p| !anchor.contains(p));
        if outside {
            self.blocker_open = false;
        }
    }

    /// Entfernt Tabs, deren Seite sich mit `window.close()` geschlossen hat.
    fn close_closed_tabs(&mut self) {
        for i in (0..self.tabs.len()).rev() {
            if matches!(&self.tabs[i].kind, TabKind::Web(w) if w.state.closed.get()) {
                self.close_tab(i);
            }
        }
    }

    /// Setzt den gemerkten Seitenzoom, sobald ein Web-Tab auf einem neuen
    /// Host landet.
    fn apply_page_zoom(&mut self) {
        for tab in &mut self.tabs {
            let TabKind::Web(w) = &mut tab.kind else {
                continue;
            };
            let host = w.url().host_str().unwrap_or_default().to_owned();
            if w.zoom_host.as_deref() != Some(host.as_str()) {
                let zoom = self.settings.page_zoom_for(&host);
                if (w.page_zoom() - zoom).abs() > 0.001 {
                    w.set_page_zoom(zoom);
                }
                w.zoom_host = Some(host);
            }
        }
    }

    /// Übernimmt Tabs, die Webseiten geöffnet haben (`window.open`,
    /// `target=_blank`, „Link in neuem Tab öffnen“). Sie kommen direkt
    /// rechts neben ihren Ursprung, hinter die angehefteten Tabs.
    fn adopt_new_tabs(&mut self) {
        for source in (0..self.tabs.len()).rev() {
            let TabKind::Web(w) = &self.tabs[source].kind else {
                continue;
            };
            let opened = w.take_new_tabs();
            let pinned = self.tabs.iter().filter(|t| t.pinned).count();
            let first = (source + 1).max(pinned);
            for (at, tab) in (first..).zip(opened) {
                tab.set_active(false);
                self.tabs.insert(
                    at,
                    Tab {
                        kind: TabKind::Web(Box::new(tab)),
                        pinned: false,
                    },
                );
                if self.active >= at {
                    self.active += 1;
                }
                if let Some(s) = &mut self.split
                    && *s >= at
                {
                    *s += 1;
                }
                // Wie in anderen Browsern: der neue Tab kommt nach vorn.
                if source == self.active {
                    self.select(at);
                }
            }
        }
    }

    /// Verarbeitet eine Eingabe aus Adressleiste oder Startseite.
    fn navigate(&mut self, ctx: &egui::Context, input: String) {
        let input = input.trim().to_owned();
        if input.is_empty() {
            return;
        }
        if input == INDEX_ADDRESS || input == "rusty://index" {
            self.open_index();
            return;
        }
        // Gespeicherte Suche aus der letzten Sitzung: suchen, aber nicht
        // erneut im Verlauf merken (sonst käme gelöschter Verlauf zurück).
        if let Some(q) = input.strip_prefix(SEARCH_PREFIX) {
            let query: String = url::form_urlencoded::parse(format!("q={q}").as_bytes())
                .map(|(_, v)| v.into_owned())
                .next()
                .unwrap_or_default();
            if !query.is_empty() {
                self.show_search(query, false);
            }
            return;
        }
        if input == SETTINGS_ADDRESS || input == "rusty://settings" {
            self.open_settings();
            return;
        }
        if input == HISTORY_ADDRESS || input == "rusty://history" {
            self.open_history();
            return;
        }
        if input == BOOKMARKS_ADDRESS || input == "rusty://bookmarks" {
            self.open_bookmarks();
            return;
        }
        if input == READING_ADDRESS || input == "rusty://reading" {
            self.open_reading();
            return;
        }
        if let Some(tag) = input.strip_prefix(TAG_PREFIX) {
            if let Some((name, _)) = tags::all().into_iter().find(|(n, _)| *n == tag) {
                if let TabKind::Web(w) = &self.tabs[self.active].kind {
                    w.set_active(false);
                }
                self.tabs[self.active].kind = TabKind::Tagged(name.to_owned());
                self.address = self.tabs[self.active].address();
            }
            return;
        }
        // Lokale Pfade öffnen den Datei-Explorer.
        if web::is_local_path(&input) {
            let expanded = expand_home(&input);
            if expanded.is_dir() {
                self.open_folder(ctx, expanded, false);
                return;
            }
            // Eine einzelne Datei zeigt Servo als file://-Seite an.
            match url::Url::from_file_path(&expanded) {
                Ok(url) => self.open_url(url),
                Err(()) => {
                    self.tabs[self.active].kind =
                        TabKind::Search(Box::new(SearchTab::new(&self.search, input)));
                }
            }
            self.address = self.tabs[self.active].address();
            return;
        }
        // Schlüsselwort wie „w Rust“: direkt zur Suche der Website.
        if let Some((url, _)) = crate::keywords::expand(&self.settings.keywords, &input) {
            self.open_url(url);
            self.address = self.tabs[self.active].address();
            return;
        }
        if let Some(url) = web::parse_address(&input) {
            // Eine Datei wie `.dmg` oder `.zip` lädt man herunter, statt
            // sie als Seite zu zeigen.
            if crate::downloads::looks_like_download(&url) {
                self.downloads
                    .start(ctx, url, None, crate::downloads::Origin::User, true, None);
                return;
            }
            self.open_url(url);
            self.address = self.tabs[self.active].address();
        } else {
            self.search(input);
        }
    }

    /// Zeigt Suchergebnisse für `query` im aktuellen Tab.
    fn search(&mut self, query: String) {
        self.show_search(query, true);
    }

    fn show_search(&mut self, query: String, remember: bool) {
        if let TabKind::Web(w) = &self.tabs[self.active].kind {
            w.set_active(false);
        }
        if remember {
            self.remember(&query);
        }
        self.tabs[self.active].kind =
            TabKind::Search(Box::new(SearchTab::new(&self.search, query)));
        self.address = self.tabs[self.active].address();
    }

    /// Lädt `url` im aktuellen Tab, als Web-Ansicht.
    fn open_url(&mut self, url: url::Url) {
        if let TabKind::Web(w) = &mut self.tabs[self.active].kind {
            w.load(url);
            return;
        }
        if let Some(w) = self.engine().open(url) {
            self.tabs[self.active].kind = TabKind::Web(Box::new(w));
        }
    }

    fn open_folder(&mut self, ctx: &egui::Context, path: PathBuf, new_tab: bool) {
        if !new_tab && let TabKind::Files(f) = &mut self.tabs[self.active].kind {
            f.navigate(ctx, path);
            self.address = self.tabs[self.active].address();
            return;
        }
        let mut explorer = ExplorerTab::new(ctx, path);
        explorer.show_hidden = self.settings.show_hidden;
        let tab = Tab {
            kind: TabKind::Files(Box::new(explorer)),
            // Ersetzt den aktiven Tab: Anheftung bleibt erhalten.
            pinned: !new_tab && self.tabs[self.active].pinned,
        };
        if new_tab {
            self.tabs.push(tab);
            let last = self.tabs.len() - 1;
            self.select(last);
        } else {
            if let TabKind::Web(w) = &self.tabs[self.active].kind {
                w.set_active(false);
            }
            self.tabs[self.active] = tab;
            self.address = self.tabs[self.active].address();
        }
    }

    /// Merkt sich eine Suchanfrage für „Letzte Suchen“.
    fn remember(&mut self, query: &str) {
        self.settings.remember(query);
    }

    /// Wechselt zu den Einstellungen oder öffnet sie in einem neuen Tab.
    fn open_settings(&mut self) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| matches!(t.kind, TabKind::Settings))
        {
            self.select(i);
            return;
        }
        if matches!(self.tabs[self.active].kind, TabKind::Start) {
            self.tabs[self.active].kind = TabKind::Settings;
            self.address = SETTINGS_ADDRESS.to_owned();
            return;
        }
        self.tabs.push(Tab {
            kind: TabKind::Settings,
            pinned: false,
        });
        let last = self.tabs.len() - 1;
        self.select(last);
    }

    /// Lesezeichen für den aktiven Tab setzen oder entfernen.
    fn toggle_bookmark(&mut self) {
        let tab = &self.tabs[self.active];
        let address = tab.address();
        if address.is_empty() {
            return;
        }
        // Nur Web-Seiten und Ordner; eine Suche nach „javascript:…“ oder
        // interne Seiten werden kein Lesezeichen.
        let known = self.settings.is_bookmarked(&address);
        if !known
            && (!bookmarks::valid_address(&address)
                || self.settings.bookmarks.len() >= bookmarks::BOOKMARK_LIMIT)
        {
            return;
        }
        self.settings.toggle_bookmark(&tab.title(), &address);
        self.save_settings();
    }

    fn settings_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::Theme => self.apply_theme(),
            SettingsAction::ShowHidden => {
                for tab in &mut self.tabs {
                    if let TabKind::Files(f) = &mut tab.kind {
                        f.show_hidden = self.settings.show_hidden;
                    }
                }
            }
            SettingsAction::Changed => {
                if !self.settings.index_visits {
                    self.visit_indexer = None;
                }
            }
            SettingsAction::ClearHistory => self.settings.history.clear(),
            // Fügt die Standard-Lesezeichen wieder hinzu, ohne eigene zu
            // löschen (nach einem großen Import wäre das ein harter Verlust).
            SettingsAction::ResetBookmarks => {
                bookmarks::merge(
                    &mut self.settings.bookmarks,
                    crate::settings::default_bookmarks(),
                );
            }
            SettingsAction::OpenBookmarks => self.actions.push(Action::OpenBookmarks),
            SettingsAction::OpenDataFolder => {
                if let Some(dir) = self.settings_path.as_ref().and_then(|p| p.parent()) {
                    let _ = std::fs::create_dir_all(dir);
                    self.actions
                        .push(Action::OpenFolderNewTab(dir.to_path_buf()));
                }
            }
        }
        self.save_settings();
    }

    /// Wechselt zur Seite „Suchindex“ oder öffnet sie in einem neuen Tab.
    fn open_index(&mut self) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| matches!(t.kind, TabKind::Index(_)))
        {
            self.select(i);
            return;
        }
        // Eine leere Startseite wiederverwenden (z. B. beim Wiederherstellen
        // der Sitzung), statt einen weiteren Tab anzuhängen.
        if matches!(self.tabs[self.active].kind, TabKind::Start) {
            self.tabs[self.active].kind = TabKind::Index(Box::new(IndexTab::new()));
            self.address = INDEX_ADDRESS.to_owned();
            return;
        }
        self.tabs.push(Tab {
            kind: TabKind::Index(Box::new(IndexTab::new())),
            pinned: false,
        });
        let last = self.tabs.len() - 1;
        self.select(last);
    }

    fn run_actions(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.actions) {
            match action {
                Action::OpenIndex => self.open_index(),
                Action::OpenHistory => self.open_history(),
                Action::OpenBookmarks => self.open_bookmarks(),
                Action::Bookmarks(a) => self.bookmark_action(a),
                Action::OpenReading => self.open_reading(),
                Action::Reading(a) => {
                    if let Some(address) = readinglist::apply(&mut self.settings.reading_list, a) {
                        self.actions.push(Action::NewTab);
                        self.actions.push(Action::Navigate(address));
                    }
                    self.save_settings();
                }
                Action::ReadLater(i) => self.read_later(i),
                Action::RemoveVisit(url) => {
                    let indexed: Vec<String> = self
                        .history
                        .visits
                        .iter()
                        .filter(|v| v.url == url)
                        .filter_map(|v| v.indexed.clone())
                        .collect();
                    self.remove_from_index(indexed);
                    self.history.remove(&url);
                    self.history_dirty = true;
                }
                Action::ClearVisits => {
                    // Wartende Abrufe verwerfen und alles, was Rusty aus dem
                    // Verlauf indexiert hat, wieder aus dem Index nehmen.
                    if let Some(indexer) = &self.visit_indexer {
                        indexer.forget_pending();
                    }
                    let indexed: Vec<String> = self
                        .history
                        .visits
                        .iter()
                        .filter_map(|v| v.indexed.clone())
                        .collect();
                    self.remove_from_index(indexed);
                    self.history.clear();
                    self.history_dirty = true;
                    self.save_history();
                }
                Action::OpenSettings => self.open_settings(),
                Action::ToggleBookmark => self.toggle_bookmark(),
                Action::Settings(a) => self.settings_action(a),
                Action::Remember(q) => self.remember(&q),
                Action::NewTab => {
                    self.tabs.push(Tab {
                        kind: TabKind::Start,
                        pinned: false,
                    });
                    let last = self.tabs.len() - 1;
                    self.select(last);
                    self.address_focus = true;
                }
                Action::CloseTab(i) if i >= self.tabs.len() => {}
                Action::CloseTab(i) => self.close_tab(i),
                Action::CloseActive => {
                    // Angeheftete Tabs schließt Cmd+W nicht, es wechselt nur
                    // zum ersten normalen Tab.
                    if self.tabs[self.active].pinned {
                        if let Some(i) = self.tabs.iter().position(|t| !t.pinned) {
                            self.select(i);
                        }
                    } else {
                        self.close_tab(self.active);
                    }
                }
                Action::CloseOthers(keep) => {
                    for i in (0..self.tabs.len()).rev() {
                        if i != keep && !self.tabs[i].pinned {
                            self.close_tab(i);
                        }
                    }
                }
                Action::CloseRight(from) => {
                    for i in (from + 1..self.tabs.len()).rev() {
                        if !self.tabs[i].pinned {
                            self.close_tab(i);
                        }
                    }
                }
                Action::Pin(i, pin) if i < self.tabs.len() && self.tabs[i].pinned != pin => {
                    let count = self.tabs.iter().filter(|t| t.pinned).count();
                    self.tabs[i].pinned = pin;
                    // Angeheftete stehen links: ans Ende der angehefteten
                    // bzw. an den Anfang der übrigen.
                    let to = if pin { count } else { count.saturating_sub(1) };
                    self.move_tab(i, to);
                }
                Action::Pin(..) => {}
                Action::Select(i) => self.select(i),
                Action::ReopenTab => {
                    if let Some(address) = self.closed.pop() {
                        self.tabs.push(Tab {
                            kind: TabKind::Start,
                            pinned: false,
                        });
                        let last = self.tabs.len() - 1;
                        self.select(last);
                        self.navigate(ctx, address);
                    }
                }
                Action::ToggleSidebar => {
                    self.settings.sidebar = !self.settings.sidebar;
                    self.save_settings();
                }
                Action::SetMode(mode) => {
                    self.settings.mode = mode;
                    self.settings_action(SettingsAction::Theme);
                }
                // Im Web-Tab zoomt Cmd +/− die Seite, sonst die Oberfläche.
                Action::Zoom(delta) if matches!(self.tabs[self.active].kind, TabKind::Web(_)) => {
                    if let TabKind::Web(w) = &mut self.tabs[self.active].kind {
                        let zoom = match delta {
                            Some(d) => settings::next_page_zoom(w.page_zoom(), d > 0.0),
                            None => 1.0,
                        };
                        w.set_page_zoom(zoom);
                        let host = w.url().host_str().unwrap_or_default().to_owned();
                        w.zoom_host = Some(host.clone());
                        self.settings.set_page_zoom(&host, zoom);
                        self.save_settings();
                    }
                }
                Action::Zoom(delta) => {
                    self.settings.zoom = match delta {
                        Some(d) => (self.settings.zoom + d).clamp(0.6, 2.0),
                        None => 1.0,
                    };
                    self.settings_action(SettingsAction::Theme);
                }
                Action::ToggleGrid => {
                    if let TabKind::Files(f) = &mut self.tabs[self.active].kind {
                        f.grid = !f.grid;
                    }
                }
                Action::OpenPalette => {
                    self.palette = match self.palette {
                        Some(_) => None,
                        None => Some(Palette::new()),
                    };
                }
                Action::HideSite(host) => {
                    if !self.settings.hidden_sites.contains(&host) {
                        self.settings.hidden_sites.push(host);
                    }
                    self.save_settings();
                }
                Action::ForgetFolder(path) => {
                    self.settings.recent_folders.retain(|p| *p != path);
                    self.save_settings();
                }
                Action::Split(target) => self.set_split(target),
                Action::Screenshot => self.screenshot(ctx),
                Action::CopyAddress => {
                    let address = self.tabs[self.active].address();
                    if !address.is_empty() {
                        ctx.copy_text(address);
                        self.flash = Some(("Adresse kopiert".into(), std::time::Instant::now()));
                    }
                }
                Action::ToggleReader => {
                    if let TabKind::Web(w) = &mut self.tabs[self.active].kind {
                        w.toggle_reader();
                    }
                }
                Action::Find => match &mut self.tabs[self.active].kind {
                    TabKind::Web(w) => w.open_find(),
                    TabKind::Files(f) => f.focus_filter(),
                    _ => {}
                },
                Action::MoveTab(from, to) => {
                    if to < self.tabs.len() {
                        let at = self.move_tab(from, to);
                        // Der gezogene Tab steht dort, wo er wirklich
                        // gelandet ist, nicht unbedingt unter dem Zeiger.
                        if self.tab_drag == Some(from) {
                            self.tab_drag = Some(at);
                        }
                    }
                }
                Action::Navigate(input) => self.navigate(ctx, input),
                Action::Search(query) => self.search(query),
                Action::OpenFolder(p) => self.open_folder(ctx, p, false),
                Action::OpenFolderNewTab(p) => self.open_folder(ctx, p, true),
                Action::Back => match &mut self.tabs[self.active].kind {
                    TabKind::Web(w) => w.back(),
                    TabKind::Files(f) => f.back(ctx),
                    _ => {}
                },
                Action::Forward => match &mut self.tabs[self.active].kind {
                    TabKind::Web(w) => w.forward(),
                    TabKind::Files(f) => f.forward(ctx),
                    _ => {}
                },
                Action::Up => {
                    if let TabKind::Files(f) = &mut self.tabs[self.active].kind {
                        f.up(ctx);
                    }
                }
                Action::Reload => match &mut self.tabs[self.active].kind {
                    TabKind::Web(w) => w.reload(),
                    TabKind::Files(f) => f.reload(ctx),
                    _ => {}
                },
            }
        }
        // Adressleiste folgt dem Tab, solange niemand darin tippt.
        if !self.address_editing {
            self.address = self.tabs[self.active].address();
        }
        // Geöffnete Ordner für „Zuletzt geöffnet“ auf der Startseite.
        // Nur verlustfrei darstellbare Pfade: Ein nicht-UTF-8-Name würde
        // beim Speichern verändert und führte später in einen anderen Ordner.
        if let TabKind::Files(f) = &self.tabs[self.active].kind
            && let Some(path) = f.path.to_str()
        {
            let path = path.to_owned();
            self.settings.remember_folder(&path);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|i| {
            let cmd = egui::Modifiers::COMMAND;
            // Erst die Variante mit Shift prüfen: consume_key lässt eine
            // zusätzliche Shift-Taste sonst durchgehen.
            if i.consume_key(cmd | egui::Modifiers::SHIFT, egui::Key::T) {
                self.actions.push(Action::ReopenTab);
            }
            if i.consume_key(cmd, egui::Key::T) {
                self.actions.push(Action::NewTab);
            }
            if i.consume_key(cmd, egui::Key::W) {
                self.actions.push(Action::CloseActive);
            }
            // Cmd+1 bis Cmd+8 springen zum Tab, Cmd+9 zum letzten.
            const NUMBERS: [egui::Key; 9] = [
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
                egui::Key::Num4,
                egui::Key::Num5,
                egui::Key::Num6,
                egui::Key::Num7,
                egui::Key::Num8,
                egui::Key::Num9,
            ];
            for (n, key) in NUMBERS.into_iter().enumerate() {
                if i.consume_key(cmd, key) {
                    let target = if n == 8 { self.tabs.len() - 1 } else { n };
                    if target < self.tabs.len() {
                        self.actions.push(Action::Select(target));
                    }
                }
            }
            // Ctrl+Tab und Ctrl+Shift+Tab wechseln reihum.
            let count = self.tabs.len();
            if i.consume_key(
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                egui::Key::Tab,
            ) {
                self.actions
                    .push(Action::Select((self.active + count - 1) % count));
            } else if i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab) {
                self.actions.push(Action::Select((self.active + 1) % count));
            }
            // Vor ⌘L: consume_key ignoriert ein zusätzliches Shift.
            if i.consume_key(cmd | egui::Modifiers::SHIFT, egui::Key::L) {
                self.actions.push(Action::ReadLater(self.active));
            }
            if i.consume_key(cmd, egui::Key::L) {
                self.address_focus = true;
            }
            if i.consume_key(cmd | egui::Modifiers::SHIFT, egui::Key::R) {
                self.actions.push(Action::ToggleReader);
            }
            if i.consume_key(cmd, egui::Key::R) {
                self.actions.push(Action::Reload);
            }
            if i.consume_key(cmd | egui::Modifiers::SHIFT, egui::Key::B) {
                self.actions.push(Action::Screenshot);
            }
            if i.consume_key(cmd | egui::Modifiers::SHIFT, egui::Key::C) {
                self.actions.push(Action::CopyAddress);
            }
            if i.consume_key(cmd, egui::Key::Backslash) {
                self.actions.push(Action::Split(if self.split.is_some() {
                    None
                } else {
                    Some(None)
                }));
            }
            if i.consume_key(cmd, egui::Key::E)
                && let Some(home) = dirs::home_dir()
            {
                self.actions.push(Action::OpenFolderNewTab(home));
            }
            if i.consume_key(cmd, egui::Key::OpenBracket) {
                self.actions.push(Action::Back);
            }
            if i.consume_key(cmd, egui::Key::CloseBracket) {
                self.actions.push(Action::Forward);
            }
            if i.consume_key(cmd, egui::Key::ArrowUp) {
                self.actions.push(Action::Up);
            }
            if i.consume_key(cmd | egui::Modifiers::SHIFT, egui::Key::S) {
                self.actions.push(Action::ToggleSidebar);
            }
            if i.consume_key(cmd, egui::Key::K)
                || i.consume_key(cmd | egui::Modifiers::SHIFT, egui::Key::P)
            {
                self.actions.push(Action::OpenPalette);
            }
            if i.consume_key(cmd, egui::Key::F) {
                self.actions.push(Action::Find);
            }
            if i.consume_key(cmd, egui::Key::Comma) {
                self.actions.push(Action::OpenSettings);
            }
            if i.consume_key(cmd, egui::Key::Y) {
                self.actions.push(Action::OpenHistory);
            }
            if i.consume_key(cmd | egui::Modifiers::ALT, egui::Key::B) {
                self.actions.push(Action::OpenBookmarks);
            }
            if i.consume_key(cmd, egui::Key::D) {
                self.actions.push(Action::ToggleBookmark);
            }
            if i.consume_key(cmd, egui::Key::Plus) || i.consume_key(cmd, egui::Key::Equals) {
                self.actions.push(Action::Zoom(Some(0.1)));
            }
            if i.consume_key(cmd, egui::Key::Minus) {
                self.actions.push(Action::Zoom(Some(-0.1)));
            }
            if i.consume_key(cmd, egui::Key::Num0) {
                self.actions.push(Action::Zoom(None));
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(230.0)
            .size_range(180.0..=320.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::sidebar())
                    .inner_margin(egui::Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| {
                // Oben: Platz für die Ampel-Knöpfe und den Seitenleisten-Schalter.
                ui.horizontal(|ui| {
                    ui.set_height(26.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, icon::SIDEBAR_SIMPLE, true, "Seitenleiste (⌘⇧S)") {
                            self.settings.sidebar = false;
                        }
                        drag_area(ui);
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(icon::GEAR_SIX)
                            .size(26.0)
                            .color(theme::rust()),
                    );
                    ui.label(RichText::new("Rusty").size(22.0).strong());
                });
                ui.add_space(14.0);

                section(ui, "Favoriten");
                let here = self.tabs[self.active].address();
                for b in self.settings.bookmarks.iter().take(SIDEBAR_BOOKMARKS) {
                    let selected = !here.is_empty() && b.address == here;
                    if sidebar_item(ui, bookmark_icon(&b.address), &b.title, selected) {
                        self.actions.push(Action::Navigate(b.address.clone()));
                    }
                }
                if !self.settings.bookmarks.is_empty() {
                    let on_page = matches!(self.tabs[self.active].kind, TabKind::Bookmarks(_));
                    let label = match self.settings.bookmarks.len() {
                        n if n > SIDEBAR_BOOKMARKS => format!("Alle {n} Lesezeichen"),
                        _ => "Lesezeichen verwalten".to_owned(),
                    };
                    if sidebar_item(ui, icon::BOOKMARKS_SIMPLE, &label, on_page) {
                        self.actions.push(Action::OpenBookmarks);
                    }
                }
                let unread = self
                    .settings
                    .reading_list
                    .iter()
                    .filter(|i| !i.read)
                    .count();
                let on_reading = matches!(self.tabs[self.active].kind, TabKind::Reading(_));
                let label = match unread {
                    0 => "Leseliste".to_owned(),
                    n => format!("Leseliste ({n})"),
                };
                if sidebar_item(ui, icon::EYEGLASSES, &label, on_reading) {
                    self.actions.push(Action::OpenReading);
                }
                if self.settings.bookmarks.is_empty() {
                    ui.label(
                        RichText::new(theme::keys(&format!(
                            "{} oder ⌘D merkt eine Seite",
                            icon::STAR
                        )))
                        .small()
                        .color(theme::text_dim()),
                    );
                }
                ui.add_space(12.0);
                section(ui, "Suche");
                let on_index = matches!(self.tabs[self.active].kind, TabKind::Index(_));
                if sidebar_item(ui, icon::DATABASE, "Suchindex", on_index) {
                    self.actions.push(Action::OpenIndex);
                }
                let on_history = matches!(self.tabs[self.active].kind, TabKind::History(_));
                if sidebar_item(ui, icon::CLOCK_COUNTER_CLOCKWISE, "Verlauf", on_history) {
                    self.actions.push(Action::OpenHistory);
                }
                if !self.settings.history.is_empty() {
                    ui.add_space(12.0);
                    section(ui, "Letzte Suchen");
                    for query in self.settings.history.iter().take(5) {
                        if sidebar_item(ui, icon::CLOCK_COUNTER_CLOCKWISE, query, false) {
                            self.actions.push(Action::Search(query.clone()));
                        }
                    }
                }
                ui.add_space(12.0);
                section(ui, "Orte");
                let current = match &self.tabs[self.active].kind {
                    TabKind::Files(f) => Some(f.path.clone()),
                    _ => None,
                };
                for (glyph, name, path) in explorer::places() {
                    let selected = current.as_ref() == Some(&path);
                    if sidebar_item(ui, glyph, name, selected) {
                        self.actions.push(Action::OpenFolder(path));
                    }
                }
                ui.add_space(12.0);
                section(ui, "Tags");
                for (name, color) in tags::all() {
                    let selected =
                        matches!(&self.tabs[self.active].kind, TabKind::Tagged(t) if t == name);
                    if tag_item(ui, color, name, selected) {
                        self.actions
                            .push(Action::Navigate(format!("{TAG_PREFIX}{name}")));
                    }
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(2.0);
                    let on_settings = matches!(self.tabs[self.active].kind, TabKind::Settings);
                    if sidebar_item(ui, icon::SLIDERS_HORIZONTAL, "Einstellungen", on_settings) {
                        self.actions.push(Action::OpenSettings);
                    }
                    ui.separator();
                });
            });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let left = if self.settings.sidebar {
            12
        } else {
            theme::TRAFFIC_LIGHT_INSET as i8
        };
        egui::Panel::top("tabs")
            .exact_size(theme::TABBAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome())
                    .inner_margin(egui::Margin {
                        left,
                        right: 10,
                        top: 6,
                        bottom: 4,
                    }),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    if !self.settings.sidebar
                        && icon_button(ui, icon::SIDEBAR_SIMPLE, true, "Seitenleiste (⌘⇧S)")
                    {
                        self.settings.sidebar = true;
                    }
                    let count = self.tabs.len();
                    let pinned = self.pinned_count();
                    let free = ui.available_width() - 70.0 - pinned as f32 * (PINNED_WIDTH + 4.0);
                    let width = (free / (count - pinned).max(1) as f32).clamp(110.0, 260.0);
                    let rects: Vec<egui::Rect> = (0..count)
                        .map(|i| {
                            let w = if self.tabs[i].pinned {
                                PINNED_WIDTH
                            } else {
                                width
                            };
                            self.tab(ui, i, w)
                        })
                        .collect();
                    self.drag_tabs(ui, &rects);
                    if icon_button(ui, icon::PLUS, true, "Neuer Tab (⌘T)") {
                        self.actions.push(Action::NewTab);
                    }
                    drag_area(ui);
                });
            });
    }

    fn tab(&mut self, ui: &mut egui::Ui, i: usize, width: f32) -> egui::Rect {
        let active = i == self.active;
        let title = self.tabs[i].title();
        let (glyph, glyph_color) = self.tabs[i].icon();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click_and_drag());
        if response.drag_started() {
            self.tab_drag = Some(i);
            self.actions.push(Action::Select(i));
        }
        let painter = ui.painter();
        let in_split = self.split == Some(i);
        let fill = if active {
            theme::active_tab()
        } else if in_split {
            theme::active_tab().gamma_multiply(0.6)
        } else if response.hovered() {
            theme::hover()
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, CornerRadius::same(8), fill);
        if active {
            painter.rect_stroke(
                rect,
                CornerRadius::same(8),
                Stroke::new(1.0, theme::hairline()),
                egui::StrokeKind::Inside,
            );
        }
        if self.tabs[i].pinned {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(15.0),
                glyph_color,
            );
            response.clone().on_hover_text(&title);
        } else {
            painter.text(
                rect.left_center() + egui::vec2(14.0, 0.0),
                egui::Align2::LEFT_CENTER,
                glyph,
                egui::FontId::proportional(15.0),
                glyph_color,
            );
        }
        let text_color = if active {
            theme::text()
        } else {
            theme::text_dim()
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            title,
            egui::FontId::proportional(13.0),
            text_color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width - 64.0);
        if !self.tabs[i].pinned {
            let galley = painter.layout_job(job);
            painter.galley(
                egui::pos2(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0),
                galley,
                text_color,
            );
        }
        // Rechtsklick: Anheften, Schließen, Andere schließen …
        let pinned = self.tabs[i].pinned;
        response.context_menu(|ui| {
            let (glyph, text) = if pinned {
                (icon::PUSH_PIN_SLASH, "Lösen")
            } else {
                (icon::PUSH_PIN, "Anheften")
            };
            if ui.button(format!("{glyph}  {text}")).clicked() {
                self.actions.push(Action::Pin(i, !pinned));
            }
            ui.separator();
            if ui.button(format!("{}  Tab schließen", icon::X)).clicked() {
                self.actions.push(Action::CloseTab(i));
            }
            if ui
                .button(format!("{}  Andere Tabs schließen", icon::X_SQUARE))
                .clicked()
            {
                self.actions.push(Action::CloseOthers(i));
            }
            if ui
                .button(format!("{}  Tabs rechts schließen", icon::ARROW_LINE_RIGHT))
                .clicked()
            {
                self.actions.push(Action::CloseRight(i));
            }
            ui.separator();
            if in_split || (active && self.split.is_some()) {
                if ui
                    .button(format!("{}  Geteilte Ansicht beenden", icon::SQUARE))
                    .clicked()
                {
                    self.actions.push(Action::Split(None));
                }
            } else if !active
                && ui
                    .button(format!("{}  Daneben anzeigen", icon::COLUMNS))
                    .clicked()
            {
                self.actions.push(Action::Split(Some(Some(i))));
            }
        });
        if pinned {
            // Angeheftet: nur das Symbol, mittig, ohne Schließen-Knopf.
            if response.clicked() {
                self.actions.push(Action::Select(i));
            }
            return rect;
        }
        let close = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 15.0, rect.center().y),
            egui::vec2(18.0, 18.0),
        );
        let close_resp = ui.interact(
            close,
            ui.scope_id().with(("close", i)),
            egui::Sense::click(),
        );
        if response.hovered() || close_resp.hovered() || active {
            let color = if close_resp.hovered() {
                theme::rust()
            } else {
                theme::text_dim()
            };
            ui.painter().text(
                close.center(),
                egui::Align2::CENTER_CENTER,
                icon::X,
                egui::FontId::proportional(12.0),
                color,
            );
        }
        if close_resp.clicked() || response.middle_clicked() {
            self.actions.push(Action::CloseTab(i));
        } else if response.clicked() {
            self.actions.push(Action::Select(i));
        }
        rect
    }

    /// Gezogenen Tab an die Stelle unter dem Zeiger schieben. Der Zustand
    /// liegt in der App, weil sich die Kennung des Tabs beim Verschieben
    /// ändert.
    fn drag_tabs(&mut self, ui: &egui::Ui, rects: &[egui::Rect]) {
        let Some(dragged) = self.tab_drag else {
            return;
        };
        let (down, pointer) = ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
        if !down {
            self.tab_drag = None;
            return;
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let Some(pointer) = pointer else {
            return;
        };
        let target = rects
            .iter()
            .position(|r| pointer.x < r.right())
            .unwrap_or(rects.len().saturating_sub(1));
        if target != dragged && dragged < rects.len() {
            self.actions.push(Action::MoveTab(dragged, target));
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("toolbar")
            .exact_size(theme::TOOLBAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome())
                    .inner_margin(egui::Margin::symmetric(14, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let (back, forward, up, loading) = match &self.tabs[self.active].kind {
                        TabKind::Web(w) => (
                            w.state.can_go_back.get(),
                            w.state.can_go_forward.get(),
                            false,
                            w.state.loading.get(),
                        ),
                        TabKind::Files(f) => (
                            f.can_go_back(),
                            f.can_go_forward(),
                            f.path.parent().is_some(),
                            false,
                        ),
                        _ => (false, false, false, false),
                    };
                    if icon_button(ui, icon::CARET_LEFT, back, "Zurück (⌘[)") {
                        self.actions.push(Action::Back);
                    }
                    if icon_button(ui, icon::CARET_RIGHT, forward, "Vor (⌘])") {
                        self.actions.push(Action::Forward);
                    }
                    if icon_button(ui, icon::ARROW_UP, up, "Übergeordneter Ordner (⌘↑)") {
                        self.actions.push(Action::Up);
                    }
                    ui.add_space(8.0);

                    let is_web = matches!(self.tabs[self.active].kind, TabKind::Web(_));
                    let reading = matches!(
                        &self.tabs[self.active].kind,
                        TabKind::Web(w) if w.reader.is_some()
                    );
                    let page_zoom = match &self.tabs[self.active].kind {
                        TabKind::Web(w) if w.reader.is_none() => w.page_zoom(),
                        _ => 1.0,
                    };
                    let zoomed = (page_zoom - 1.0).abs() > 0.001;
                    let has_downloads = !self.downloads.is_empty();
                    let right_icons = (3.0
                        + 2.0 * f32::from(u8::from(is_web))
                        + f32::from(u8::from(has_downloads)))
                        * 38.0
                        + 12.0
                        + if zoomed { 62.0 } else { 0.0 };
                    let width = (ui.available_width() - right_icons).max(160.0);
                    self.address_field(ui, width, loading);

                    let address = self.tabs[self.active].address();
                    let marked = self.settings.is_bookmarked(&address);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, icon::SLIDERS_HORIZONTAL, true, "Einstellungen (⌘,)") {
                            self.actions.push(Action::OpenSettings);
                        }
                        if icon_button(ui, icon::COPY, !address.is_empty(), "Adresse kopieren") {
                            ui.ctx().copy_text(address.clone());
                        }
                        if has_downloads {
                            self.downloads.button(ui);
                        }
                        if let TabKind::Web(w) = &self.tabs[self.active].kind {
                            let host = w.url().host_str().unwrap_or("").to_owned();
                            let active = self.settings.block_trackers
                                && !host.is_empty()
                                && !self
                                    .settings
                                    .tracker_allow
                                    .iter()
                                    .any(|h| *h == crate::blocker::site_key(&host));
                            let count: u32 = w.state.blocked.borrow().values().sum();
                            let response =
                                crate::blocker::shield_button(ui, count as usize, active);
                            if response.clicked() {
                                self.blocker_open = !self.blocker_open;
                            }
                            self.blocker_anchor =
                                Some((response.rect, ui.scope_id().with("blocker-list")));
                        }
                        if is_web {
                            let glyph = RichText::new(icon::BOOK_OPEN_TEXT).size(17.0);
                            let glyph = if reading {
                                glyph.color(theme::rust())
                            } else {
                                glyph
                            };
                            let button = egui::Button::new(glyph)
                                .min_size(egui::vec2(30.0, 28.0))
                                .frame(false);
                            if ui
                                .add(button)
                                .on_hover_text(theme::keys("Leseansicht (⌘⇧R)"))
                                .clicked()
                            {
                                self.actions.push(Action::ToggleReader);
                            }
                        }
                        if zoomed {
                            let label =
                                RichText::new(format!("{} %", (page_zoom * 100.0).round() as i32))
                                    .size(12.0)
                                    .color(theme::rust());
                            if ui
                                .add(egui::Button::new(label).min_size(egui::vec2(54.0, 24.0)))
                                .on_hover_text(theme::keys("Seitenzoom zurücksetzen (⌘0)"))
                                .clicked()
                            {
                                self.actions.push(Action::Zoom(None));
                            }
                        }
                        let (star, hint) = if marked {
                            (icon::STAR, "Lesezeichen entfernen (⌘D)")
                        } else {
                            (icon::STAR, "Lesezeichen setzen (⌘D)")
                        };
                        let star = if marked {
                            RichText::new(star).size(17.0).color(theme::rust())
                        } else {
                            RichText::new(star).size(17.0)
                        };
                        let button = egui::Button::new(star)
                            .min_size(egui::vec2(30.0, 28.0))
                            .frame(false);
                        if ui
                            .add_enabled(!address.is_empty(), button)
                            .on_hover_text(theme::keys(hint))
                            .clicked()
                        {
                            self.actions.push(Action::ToggleBookmark);
                        }
                    });
                });
            });
    }

    fn address_field(&mut self, ui: &mut egui::Ui, width: f32, loading: bool) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 32.0), egui::Sense::hover());
        ui.painter().rect(
            rect,
            CornerRadius::same(9),
            theme::field(),
            Stroke::new(1.0, theme::hairline()),
            egui::StrokeKind::Inside,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(12.0, 2.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        let (glyph, color) = match &self.tabs[self.active].kind {
            TabKind::Web(w) if w.url().scheme() == "https" => {
                (icon::LOCK_SIMPLE, theme::text_dim())
            }
            TabKind::Start => (icon::MAGNIFYING_GLASS, theme::text_dim()),
            _ => self.tabs[self.active].icon(),
        };
        ui.label(RichText::new(glyph).color(color));

        // Pfeiltasten und Escape steuern die Vorschlagsliste, bevor das
        // Textfeld sie sieht.
        let list_open = self.address_typed && !self.suggestions.1.is_empty();
        if self.address_editing && list_open {
            let count = self.suggestions.1.len();
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    self.suggestion_index =
                        Some(self.suggestion_index.map_or(0, |n| (n + 1).min(count - 1)));
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    self.suggestion_index = self.suggestion_index.and_then(|n| n.checked_sub(1));
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                    self.address_typed = false;
                    self.suggestion_index = None;
                }
            });
        }

        let edit = egui::TextEdit::singleline(&mut self.address)
            .id(address_bar_id())
            .hint_text("Suchen, Adresse oder Ordner eingeben")
            .desired_width(ui.available_width() - 34.0)
            .frame(egui::Frame::NONE)
            .font(egui::FontId::proportional(13.5));
        let mut output = edit.show(ui);
        let response = output.response.clone();
        if self.address_focus {
            response.request_focus();
            self.address_focus = false;
        }
        // Wie in jedem Browser: Beim Fokussieren ist alles markiert, damit
        // man sofort Neues tippen kann.
        if response.gained_focus() || (response.has_focus() && !self.address_editing) {
            let len = self.address.chars().count();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(len),
                )));
            output.state.store(ui.ctx(), response.id);
        }
        if response.changed() {
            self.address_typed = true;
            self.suggestion_index = None;
        }
        self.address_editing = response.has_focus();
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let picked = self
                .suggestion_index
                .and_then(|i| self.suggestions.1.get(i))
                .cloned();
            match picked {
                Some(s) => self.pick_suggestion(s),
                None => self.actions.push(Action::Navigate(self.address.clone())),
            }
            self.address_editing = false;
            self.address_typed = false;
        }
        self.suggestions_ui(ui, rect, response.has_focus());
        let reload = if loading {
            icon::X
        } else {
            icon::ARROW_CLOCKWISE
        };
        if icon_button(ui, reload, true, "Neu laden (⌘R)") {
            self.actions.push(Action::Reload);
        }
    }

    fn pick_suggestion(&mut self, s: Suggestion) {
        self.address = s.target.clone();
        self.actions.push(match s.source {
            Source::Search => Action::Search(s.target),
            _ => Action::Navigate(s.target),
        });
        self.address_typed = false;
        self.suggestion_index = None;
    }

    /// Liste mit Vorschlägen unter der Adressleiste.
    fn suggestions_ui(&mut self, ui: &mut egui::Ui, field: egui::Rect, focused: bool) {
        let open = (focused || self.suggestions_hovered)
            && self.address_typed
            && !self.address.trim().is_empty();
        if !open {
            self.suggestions_hovered = false;
            if !focused {
                self.address_typed = false;
            }
            return;
        }
        if self.suggestions.0 != self.address {
            self.suggestions = (
                self.address.clone(),
                history::suggest(
                    &self.address,
                    &self.settings.bookmarks,
                    &self.history,
                    history::now(),
                    SUGGESTIONS,
                ),
            );
        }
        let mut picked = None;
        let area = egui::Area::new(ui.scope_id().with("address-suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(field.left_bottom() + egui::vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme::chrome())
                    .stroke(Stroke::new(1.0, theme::hairline()))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(6.0)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(90),
                    })
                    .show(ui, |ui| {
                        ui.set_width(field.width() - 12.0);
                        for (i, s) in self.suggestions.1.iter().enumerate() {
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 34.0),
                                egui::Sense::click(),
                            );
                            let selected = self.suggestion_index == Some(i);
                            if selected || response.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(7),
                                    theme::rust().gamma_multiply(0.20),
                                );
                            }
                            let (glyph, label) = match s.source {
                                Source::Search => (icon::MAGNIFYING_GLASS, "Suchen"),
                                Source::Bookmark => (icon::STAR, "Lesezeichen"),
                                Source::History => (icon::CLOCK_COUNTER_CLOCKWISE, "Verlauf"),
                            };
                            let painter = ui.painter();
                            painter.text(
                                rect.left_center() + egui::vec2(10.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                glyph,
                                egui::FontId::proportional(15.0),
                                theme::rust(),
                            );
                            let title = match s.source {
                                Source::Search => format!("„{}“ mit Rusty suchen", s.title),
                                _ => s.title.clone(),
                            };
                            let width = rect.width() - 150.0;
                            let mut job = egui::text::LayoutJob::simple_singleline(
                                title,
                                egui::FontId::proportional(13.5),
                                theme::text(),
                            );
                            job.wrap = egui::text::TextWrapping::truncate_at_width(width * 0.55);
                            let title_galley = painter.layout_job(job);
                            let title_w = title_galley.size().x;
                            painter.galley(
                                egui::pos2(
                                    rect.left() + 34.0,
                                    rect.center().y - title_galley.size().y / 2.0,
                                ),
                                title_galley,
                                theme::text(),
                            );
                            if s.source != Source::Search {
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    format!("  –  {}", s.target),
                                    egui::FontId::proportional(12.5),
                                    theme::text_dim(),
                                );
                                job.wrap = egui::text::TextWrapping::truncate_at_width(
                                    (width - title_w).max(40.0),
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
                            painter.text(
                                rect.right_center() - egui::vec2(10.0, 0.0),
                                egui::Align2::RIGHT_CENTER,
                                label,
                                egui::FontId::proportional(11.5),
                                theme::text_dim(),
                            );
                            if response.clicked() {
                                picked = Some(s.clone());
                            }
                        }
                    });
            });
        self.suggestions_hovered = area.response.contains_pointer();
        if let Some(s) = picked {
            self.pick_suggestion(s);
            self.suggestions_hovered = false;
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status")
            .exact_size(26.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome())
                    .inner_margin(egui::Margin::symmetric(16, 3)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let text = match &self.tabs[self.active].kind {
                        TabKind::Files(f) => f.status_text(),
                        // Über einem Link: wohin er führt, wie in anderen Browsern.
                        TabKind::Web(w) if w.state.status.borrow().is_some() => {
                            w.state.status.borrow().clone().unwrap_or_default()
                        }
                        TabKind::Web(w) if w.state.loading.get() => "Lädt…".to_owned(),
                        TabKind::Web(_) => "Fertig".to_owned(),
                        TabKind::Search(s) => s.status_text(),
                        TabKind::Index(i) => i.status_text(&self.search),
                        TabKind::History(_) => {
                            format!("{} Seiten im Verlauf", self.history.visits.len())
                        }
                        TabKind::Bookmarks(_) => {
                            format!("{} Lesezeichen", self.settings.bookmarks.len())
                        }
                        TabKind::Reading(_) => format!(
                            "{} Seiten auf der Leseliste",
                            self.settings.reading_list.len()
                        ),
                        TabKind::Start | TabKind::Settings | TabKind::Tagged(_) => String::new(),
                    };
                    let flash = self
                        .flash
                        .as_ref()
                        .filter(|(_, at)| at.elapsed() < std::time::Duration::from_secs(3));
                    if let Some((message, at)) = flash {
                        ui.label(
                            RichText::new(format!("{}  {message}", icon::CHECK_CIRCLE))
                                .small()
                                .color(theme::green()),
                        );
                        ui.ctx().request_repaint_after(
                            std::time::Duration::from_secs(3).saturating_sub(at.elapsed()),
                        );
                    } else {
                        ui.label(RichText::new(text).small().color(theme::text_dim()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(concat!("Rusty ", env!("CARGO_PKG_VERSION"), " · Servo"))
                                .small()
                                .color(theme::text_dim()),
                        );
                        if crate::store::readonly() {
                            ui.label(
                                RichText::new(format!(
                                    "{}  Zweites Fenster: Verlauf, Tags und Sitzung werden nicht gespeichert",
                                    icon::WARNING
                                ))
                                .small()
                                .color(theme::amber()),
                            );
                        }
                        if matches!(self.tabs[self.active].kind, TabKind::Files(_)) {
                            ui.label(RichText::new("Vorschau").small().color(theme::text_dim()));
                            key_cap(ui, "Leertaste");
                        }
                    });
                });
            });
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        // Ungültig gewordene Teilung (Tab weg oder jetzt aktiv) aufheben.
        if self
            .split
            .is_some_and(|s| s >= self.tabs.len() || s == self.active)
        {
            self.split = None;
        }
        // Kacheln nur berechnen, wenn eine Startseite zu sehen ist.
        let shows_start = std::iter::once(self.active)
            .chain(self.split)
            .any(|i| matches!(self.tabs[i].kind, TabKind::Start));
        let top = if shows_start {
            self.history
                .top_sites(8, &self.settings.hidden_sites, history::now())
        } else {
            Vec::new()
        };
        let folders = self.settings.recent_folders.clone();
        let mut ratio = self.settings.split_ratio;
        let mut save_ratio = false;
        let active = self.active;
        let split = self.split;
        let mut page = Page {
            actions: &mut self.actions,
            search: &self.search,
            top: &top,
            folders: &folders,
            history: &self.history,
            settings: &mut self.settings,
            settings_path: self.settings_path.as_deref(),
        };
        let tabs = &mut self.tabs;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::bg()))
            .show(ui, |ui| {
                let Some(other) = split else {
                    page.show(ui, &mut tabs[active], true);
                    return;
                };
                // Links steht der Tab, der im Tab-Streifen weiter links steht.
                let (left, right) = (active.min(other), active.max(other));
                let rect = ui.available_rect_before_wrap();
                let x = (rect.left() + rect.width() * ratio).round();
                let gap = 3.0;
                let rects = [
                    egui::Rect::from_min_max(rect.min, egui::pos2(x - gap, rect.max.y)),
                    egui::Rect::from_min_max(egui::pos2(x + gap, rect.min.y), rect.max),
                ];
                // Trennlinie zum Ziehen.
                let divider = egui::Rect::from_min_max(
                    egui::pos2(x - gap, rect.min.y),
                    egui::pos2(x + gap, rect.max.y),
                );
                let response = ui.interact(
                    divider,
                    ui.scope_id().with("split-divider"),
                    egui::Sense::drag(),
                );
                if response.hovered() || response.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if response.dragged()
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    ratio = crate::settings::clamp_split((pos.x - rect.left()) / rect.width());
                }
                save_ratio = response.drag_stopped();
                let line = if response.hovered() || response.dragged() {
                    theme::rust()
                } else {
                    theme::hairline()
                };
                ui.painter()
                    .vline(x, rect.y_range(), Stroke::new(1.0, line));
                let (head, tail) = tabs.split_at_mut(right);
                let panes = [(left, &mut head[left]), (right, &mut tail[0])];
                for ((index, tab), pane) in panes.into_iter().zip(rects) {
                    // Nur Klicks direkt in die Hälfte, nicht in ein Popup
                    // darüber (sonst gälte etwa eine Blocker-Ausnahme für
                    // die falsche Seite).
                    let layer = ui.layer_id();
                    // Erst die Position holen, dann die Ebene prüfen:
                    // layer_id_at innerhalb von input() sperrt sich selbst.
                    let press = ui.input(|i| {
                        i.pointer
                            .any_pressed()
                            .then(|| i.pointer.interact_pos())
                            .flatten()
                    });
                    let pressed = press.is_some_and(|p| {
                        pane.contains(p) && ui.ctx().layer_id_at(p).is_none_or(|l| l == layer)
                    });
                    if pressed && index != active {
                        page.actions.push(Action::Select(index));
                    }
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(pane)
                            .id_salt(("pane", index == left)),
                        |ui| {
                            ui.set_clip_rect(pane);
                            page.show(ui, tab, index == active);
                        },
                    );
                    if index == active {
                        // Aktive Hälfte: feine Linie in Akzentfarbe oben.
                        ui.painter().hline(
                            pane.x_range(),
                            pane.top() + 1.0,
                            Stroke::new(2.0, theme::rust()),
                        );
                    }
                }
            });
        self.settings.split_ratio = ratio;
        // Erst beim Loslassen speichern, nicht in jedem Bild des Ziehens.
        if save_ratio {
            self.write_settings();
        }
    }
}

/// Was der Inhalt eines Tabs braucht, ohne die ganze App zu leihen
/// (in der geteilten Ansicht sind zwei Tabs gleichzeitig zu zeichnen).
struct Page<'a> {
    actions: &'a mut Vec<Action>,
    search: &'a SearchService,
    top: &'a [history::TopSite],
    folders: &'a [String],
    history: &'a History,
    settings: &'a mut Settings,
    settings_path: Option<&'a std::path::Path>,
}

impl Page<'_> {
    /// `active`: Diese Hälfte bekommt die Tastatur.
    fn show(&mut self, ui: &mut egui::Ui, tab: &mut Tab, active: bool) {
        let actions = &mut *self.actions;
        match &mut tab.kind {
            TabKind::Start => start_page(ui, actions, self.top, self.folders),
            TabKind::Web(w) => {
                w.keyboard = active;
                w.show(ui);
            }
            TabKind::Files(f) => {
                f.keyboard = active;
                f.show(ui);
            }
            TabKind::Search(s) => match s.show(ui, self.search) {
                Some(SearchAction::Open(url)) => actions.push(Action::Navigate(url)),
                Some(SearchAction::OpenIndexPage) => actions.push(Action::OpenIndex),
                Some(SearchAction::Searched(q)) => actions.push(Action::Remember(q)),
                None => {}
            },
            TabKind::Index(i) => i.show(ui, self.search),
            TabKind::Tagged(tag) => {
                if let Some(a) = tagged_page(ui, tag) {
                    actions.push(a);
                }
            }
            TabKind::History(filter) => {
                if let Some(a) = history_page(ui, self.history, filter) {
                    actions.push(a);
                }
            }
            TabKind::Reading(page) => {
                if let Some(a) = page.show(ui, &self.settings.reading_list) {
                    actions.push(Action::Reading(a));
                }
            }
            TabKind::Bookmarks(page) => {
                if let Some(a) = page.show(ui, &self.settings.bookmarks, active) {
                    actions.push(Action::Bookmarks(a));
                }
            }
            TabKind::Settings => {
                if let Some(a) = settings_page::show(ui, self.settings, self.settings_path) {
                    actions.push(Action::Settings(a));
                }
            }
        }
    }
}

impl eframe::App for RustyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(engine) = &self.engine {
            engine.spin();
        }
        self.shortcuts(&ctx);
        self.palette_ui(&ctx);
        // „Wie das System“: einem Wechsel des Systemdesigns sofort folgen.
        if self.settings.mode == theme::Mode::System {
            let system = ctx.system_theme();
            if system != self.system_theme {
                self.system_theme = system;
                self.apply_theme();
            }
        }
        // Crawler-Meldungen auch für unsichtbare Tabs abholen.
        for tab in &mut self.tabs {
            if let TabKind::Index(i) = &mut tab.kind {
                i.poll();
            }
        }
        if self.settings.sidebar {
            self.sidebar(ui);
        }
        self.tab_bar(ui);
        self.toolbar(ui);
        self.status_bar(ui);
        // Escape schließt offene Listen, bevor die Seite die Taste bekommt.
        if (self.downloads.open || self.blocker_open)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.downloads.close();
            self.blocker_open = false;
        }
        self.content(ui);
        // Erst die Aktionen dieses Bildes (sie zählen Tabs nach dem Stand,
        // den man gesehen hat), dann neue und geschlossene Fenster.
        self.run_actions(&ctx);
        self.adopt_new_tabs();
        self.start_downloads(&ctx);
        self.blocker_popover(&ctx);
        self.close_closed_tabs();
        self.apply_page_zoom();
        self.record_visits();
        self.autosave_session();

        // Mit RUSTY_TIMING=1 meldet Rusty, wie lange der Start gedauert hat.
        if let Some(started) = self.started.take()
            && std::env::var_os("RUSTY_TIMING").is_some()
        {
            eprintln!(
                "Rusty: erstes Bild nach {} ms (Servo {})",
                started.elapsed().as_millis(),
                if self.engine.is_some() {
                    "gestartet"
                } else {
                    "noch nicht gestartet"
                }
            );
        }

        // Titel des Fensters folgt dem aktiven Tab.
        let title = format!("{} – Rusty", self.tabs[self.active].title());
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }

    fn on_exit(&mut self) {
        // Halbe Downloads räumen ihre `.part`-Datei selbst weg.
        self.downloads.shutdown(std::time::Duration::from_secs(2));
        self.settings.clean_exit = true;
        self.save_settings();
        self.history_dirty = true;
        self.save_history();
        // Alles läuft über den Schreib-Thread, in Reihenfolge; hier warten,
        // bis er fertig ist (auch Tags, die gerade erst gesetzt wurden).
        crate::store::flush(std::time::Duration::from_secs(10));
        // Web-Ansichten vor der Engine freigeben.
        self.tabs.clear();
        self.engine.take();
    }
}

/// Neue Stelle des Tabs `index`, nachdem ein Tab von `from` nach `to`
/// verschoben wurde.
fn moved_index(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < index && index <= to {
        index - 1
    } else if to <= index && index < from {
        index + 1
    } else {
        index
    }
}

/// Freie Fläche, mit der sich das Fenster verschieben lässt (macOS-Titelleiste).
fn drag_area(ui: &mut egui::Ui) {
    let size = egui::vec2(
        ui.available_width().max(0.0),
        ui.available_height().max(1.0),
    );
    let (_, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    if response.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
}

pub(crate) fn icon_button(ui: &mut egui::Ui, glyph: &str, enabled: bool, hint: &str) -> bool {
    let button = egui::Button::new(RichText::new(glyph).size(17.0))
        .min_size(egui::vec2(30.0, 28.0))
        .frame(false);
    ui.add_enabled(enabled, button)
        .on_hover_text(theme::keys(hint))
        .clicked()
}

fn key_cap(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, theme::hairline()))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(5, 0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(theme::text_dim()));
        });
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(2.0);
    ui.label(
        RichText::new(title)
            .size(12.0)
            .strong()
            .color(theme::text_dim()),
    );
    ui.add_space(2.0);
}

/// Passendes Symbol für ein Lesezeichen.
fn bookmark_icon(address: &str) -> &'static str {
    if address.contains("github.com") {
        icon::GITHUB_LOGO
    } else if address.contains("rust-lang.org") {
        icon::CUBE
    } else if address.contains("docs.rs") {
        icon::BOOK_OPEN
    } else if web::is_local_path(address) {
        icon::FOLDER_SIMPLE
    } else if address.starts_with("rusty:") {
        icon::GEAR_SIX
    } else if web::parse_address(address).is_some() {
        icon::GLOBE
    } else {
        icon::MAGNIFYING_GLASS
    }
}

fn sidebar_item(ui: &mut egui::Ui, glyph: &str, name: &str, selected: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    let fill = if selected {
        theme::rust().gamma_multiply(0.22)
    } else if response.hovered() {
        theme::hover()
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
    ui.painter().text(
        rect.left_center() + egui::vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        glyph,
        egui::FontId::proportional(16.0),
        theme::rust(),
    );
    ui.painter().text(
        rect.left_center() + egui::vec2(36.0, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(14.0),
        if selected {
            theme::rust()
        } else {
            theme::text()
        },
    );
    response.clicked()
}

fn tag_item(ui: &mut egui::Ui, color: Color32, name: &str, selected: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
    let fill = if selected {
        theme::rust().gamma_multiply(0.22)
    } else if response.hovered() {
        theme::hover()
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
    ui.painter()
        .circle_filled(rect.left_center() + egui::vec2(15.0, 0.0), 5.0, color);
    ui.painter().text(
        rect.left_center() + egui::vec2(36.0, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(14.0),
        theme::text(),
    );
    response.clicked()
}

/// Die Seite `rusty:tag/<Name>`: alles mit diesem Tag.
fn tagged_page(ui: &mut egui::Ui, tag: &str) -> Option<Action> {
    let mut action = None;
    let paths = tags::tagged(tag);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let width = ui.available_width().min(820.0);
            let margin = ((ui.available_width() - width) / 2.0).max(16.0);
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.set_max_width(width);
                    ui.horizontal(|ui| {
                        let (dot, _) =
                            ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::hover());
                        ui.painter()
                            .circle_filled(dot.center(), 9.0, tags::color(tag));
                        ui.label(RichText::new(tag).size(26.0).strong());
                    });
                    ui.label(
                        RichText::new(format!(
                            "{} Objekte. Tags setzt du im Datei-Explorer per Rechtsklick.",
                            paths.len()
                        ))
                        .color(theme::text_dim()),
                    );
                    ui.add_space(16.0);
                    for path in &paths {
                        // Im Hintergrund geprüft: Ein getrenntes Netzlaufwerk
                        // soll das Fenster nicht einfrieren.
                        let (exists, is_dir) = tags::status(path, ui.ctx());
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 40.0),
                            egui::Sense::click(),
                        );
                        if response.hovered() {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(7), theme::hover());
                        }
                        let glyph = if is_dir {
                            icon::FOLDER_SIMPLE
                        } else {
                            icon::FILE
                        };
                        let painter = ui.painter();
                        painter.text(
                            rect.left_center() + egui::vec2(12.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            glyph,
                            egui::FontId::proportional(17.0),
                            if exists {
                                theme::rust()
                            } else {
                                theme::text_dim()
                            },
                        );
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        let name = if exists {
                            name
                        } else {
                            format!("{name} (nicht gefunden)")
                        };
                        painter.text(
                            rect.left_top() + egui::vec2(38.0, 4.0),
                            egui::Align2::LEFT_TOP,
                            name,
                            egui::FontId::proportional(14.0),
                            if exists {
                                theme::text()
                            } else {
                                theme::text_dim()
                            },
                        );
                        painter.text(
                            rect.left_top() + egui::vec2(38.0, 22.0),
                            egui::Align2::LEFT_TOP,
                            path.parent()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default(),
                            egui::FontId::proportional(12.0),
                            theme::text_dim(),
                        );
                        if response.clicked() && exists {
                            action = Some(if is_dir {
                                Action::OpenFolder(path.clone())
                            } else {
                                // Dateien im Ordner zeigen, wie „Im Finder zeigen“.
                                Action::OpenFolder(
                                    path.parent().map(PathBuf::from).unwrap_or_default(),
                                )
                            });
                        }
                    }
                    if paths.is_empty() {
                        ui.label(
                            RichText::new("Noch nichts mit diesem Tag.").color(theme::text_dim()),
                        );
                    }
                });
            });
        });
    action
}

fn start_page(
    ui: &mut egui::Ui,
    actions: &mut Vec<Action>,
    top: &[history::TopSite],
    folders: &[String],
) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.2).max(24.0));
        ui.label(
            RichText::new(icon::GEAR_SIX)
                .size(64.0)
                .color(theme::rust()),
        );
        ui.label(RichText::new("Rusty").size(36.0).strong());
        ui.label(
            RichText::new("Browser, Dateien und eigene Suche in einem Fenster")
                .color(theme::text_dim()),
        );
        ui.add_space(24.0);

        let id = ui.scope_id().with("start-search");
        let mut query = ui.data_mut(|d| d.get_temp::<String>(id).unwrap_or_default());
        let response = ui.add(
            egui::TextEdit::singleline(&mut query)
                .hint_text(format!(
                    "{}  Im Web suchen, Adresse oder Ordner",
                    icon::MAGNIFYING_GLASS
                ))
                .desired_width(560.0)
                .margin(egui::vec2(16.0, 11.0))
                .font(egui::FontId::proportional(16.0)),
        );
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            actions.push(Action::Navigate(std::mem::take(&mut query)));
        }
        ui.data_mut(|d| d.insert_temp(id, query));

        ui.add_space(28.0);
        // Meistbesuchte Seiten aus dem Verlauf, sonst feste Vorschläge.
        let fixed = [
            (icon::CUBE, "rust-lang.org", "https://www.rust-lang.org", ""),
            (icon::GLOBE, "servo.org", "https://servo.org", ""),
            (icon::FOLDER_SIMPLE, "Dateien", "~", ""),
            (icon::BOOK_OPEN, "docs.rs", "https://docs.rs", ""),
        ];
        let tiles: Vec<(&str, &str, &str, &str)> = if top.is_empty() {
            fixed.to_vec()
        } else {
            top.iter()
                .map(|s| {
                    (
                        icon::GLOBE,
                        s.host.as_str(),
                        s.url.as_str(),
                        s.title.as_str(),
                    )
                })
                .collect()
        };
        let tile_w = 128.0;
        let gap = 14.0;
        // Höchstens vier Kacheln pro Reihe.
        for row in tiles.chunks(4) {
            let total = row.len() as f32 * tile_w + (row.len() - 1) as f32 * gap;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                for &(glyph, label, target, title) in row {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(tile_w, 84.0), egui::Sense::click());
                    let fill = if response.hovered() {
                        theme::hover()
                    } else {
                        theme::chrome()
                    };
                    let stroke = if response.hovered() {
                        theme::rust_deep()
                    } else {
                        theme::hairline()
                    };
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(12),
                        fill,
                        Stroke::new(1.0, stroke),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        rect.center() - egui::vec2(0.0, 12.0),
                        egui::Align2::CENTER_CENTER,
                        glyph,
                        egui::FontId::proportional(24.0),
                        theme::rust(),
                    );
                    ui.painter().text(
                        rect.center() + egui::vec2(0.0, 18.0),
                        egui::Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(13.0),
                        theme::text(),
                    );
                    let response = if title.is_empty() {
                        response
                    } else {
                        response.on_hover_text(title)
                    };
                    if response.clicked() {
                        actions.push(Action::Navigate(target.to_owned()));
                    }
                    if !top.is_empty() {
                        response.context_menu(|ui| {
                            if ui
                                .button(format!("{}  Nicht mehr anzeigen", icon::EYE_SLASH))
                                .clicked()
                            {
                                actions.push(Action::HideSite(label.to_owned()));
                                ui.close();
                            }
                        });
                    }
                }
            });
            ui.add_space(gap);
        }

        // Zuletzt geöffnete Ordner als schmale Zeilen.
        if !folders.is_empty() {
            ui.add_space(18.0);
            ui.label(
                RichText::new("Zuletzt geöffnet")
                    .size(12.0)
                    .color(theme::text_dim()),
            );
            ui.add_space(4.0);
            let width = 4.0 * tile_w + 3.0 * gap;
            for path in folders.iter().take(6) {
                let name = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
                if response.hovered() {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(8), theme::hover());
                }
                ui.painter().text(
                    rect.left_center() + egui::vec2(12.0, 0.0),
                    egui::Align2::LEFT_CENTER,
                    icon::FOLDER_SIMPLE,
                    egui::FontId::proportional(16.0),
                    theme::rust(),
                );
                let name_galley = ui.painter().layout_no_wrap(
                    name,
                    egui::FontId::proportional(14.0),
                    theme::text(),
                );
                let name_w = name_galley.size().x;
                ui.painter().galley(
                    rect.left_center() + egui::vec2(36.0, -name_galley.size().y / 2.0),
                    name_galley,
                    theme::text(),
                );
                ui.painter().text(
                    rect.left_center() + egui::vec2(48.0 + name_w, 0.0),
                    egui::Align2::LEFT_CENTER,
                    path,
                    egui::FontId::proportional(12.0),
                    theme::text_dim(),
                );
                if response.clicked() {
                    // Direkt als Pfad öffnen, nicht über die Adressleiste
                    // (die Leerzeichen am Rand abschneiden würde).
                    actions.push(Action::OpenFolder(PathBuf::from(path)));
                }
                response.context_menu(|ui| {
                    if ui
                        .button(format!("{}  Aus der Liste nehmen", icon::X))
                        .clicked()
                    {
                        actions.push(Action::ForgetFolder(path.clone()));
                        ui.close();
                    }
                });
            }
        }
    });
}

/// Ersetzt ein führendes `~` durch den Benutzerordner.
fn expand_home(input: &str) -> PathBuf {
    if input == "~" {
        return dirs::home_dir().unwrap_or_default();
    }
    if let Some(rest) = input.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(input)
}

/// Die Seite `rusty:history`: Verlauf nach Zeitraum gruppiert, mit Filter.
fn history_page(ui: &mut egui::Ui, history: &History, filter: &mut String) -> Option<Action> {
    let mut action = None;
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
                            RichText::new(icon::CLOCK_COUNTER_CLOCKWISE)
                                .size(28.0)
                                .color(theme::rust()),
                        );
                        ui.label(RichText::new("Verlauf").size(26.0).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !history.visits.is_empty(),
                                    egui::Button::new(format!("{}  Verlauf löschen", icon::TRASH)),
                                )
                                .clicked()
                            {
                                action = Some(Action::ClearVisits);
                            }
                            ui.add(
                                egui::TextEdit::singleline(filter)
                                    .hint_text(format!("{}  Verlauf durchsuchen", icon::MAGNIFYING_GLASS))
                                    .desired_width(240.0),
                            );
                        });
                    });
                    ui.label(
                        RichText::new("Nur auf diesem Rechner gespeichert. Lokale Dateien und interne Seiten landen nicht im Verlauf.")
                            .color(theme::text_dim()),
                    );
                    ui.add_space(16.0);

                    if history.visits.is_empty() {
                        ui.label(RichText::new("Noch keine Seiten besucht.").color(theme::text_dim()));
                        return;
                    }
                    let now = history::now();
                    let mut current_group = "";
                    let mut shown = 0;
                    for visit in history.filtered(filter).take(500) {
                        let group = age_group(now.saturating_sub(visit.last));
                        if group != current_group {
                            current_group = group;
                            ui.add_space(10.0);
                            section(ui, group);
                        }
                        shown += 1;
                        let (rect, response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 40.0),
                            egui::Sense::click(),
                        );
                        if response.hovered() {
                            ui.painter().rect_filled(rect, CornerRadius::same(7), theme::hover());
                        }
                        let painter = ui.painter();
                        painter.text(
                            rect.left_center() + egui::vec2(12.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            icon::GLOBE,
                            egui::FontId::proportional(16.0),
                            theme::rust(),
                        );
                        let title = if visit.title.is_empty() { &visit.url } else { &visit.title };
                        let text_width = rect.width() - 220.0;
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            title.clone(),
                            egui::FontId::proportional(14.0),
                            theme::text(),
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
                        let galley = painter.layout_job(job);
                        painter.galley(rect.left_top() + egui::vec2(38.0, 3.0), galley, theme::text());
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            visit.url.clone(),
                            egui::FontId::proportional(12.0),
                            theme::text_dim(),
                        );
                        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
                        let galley = painter.layout_job(job);
                        painter.galley(rect.left_top() + egui::vec2(38.0, 22.0), galley, theme::text_dim());
                        let when = crate::explorer::format_time(Some(
                            std::time::UNIX_EPOCH + std::time::Duration::from_secs(visit.last),
                        ));
                        let count = if visit.count > 1 {
                            format!("{} · {}×", when, visit.count)
                        } else {
                            when
                        };
                        painter.text(
                            rect.right_center() - egui::vec2(44.0, 0.0),
                            egui::Align2::RIGHT_CENTER,
                            count,
                            egui::FontId::proportional(12.0),
                            theme::text_dim(),
                        );
                        let remove = egui::Rect::from_center_size(
                            rect.right_center() - egui::vec2(20.0, 0.0),
                            egui::vec2(24.0, 24.0),
                        );
                        let remove_resp = ui
                            .interact(remove, ui.scope_id().with(("remove", &visit.url)), egui::Sense::click())
                            .on_hover_text("Aus dem Verlauf entfernen");
                        if response.hovered() || remove_resp.hovered() {
                            ui.painter().text(
                                remove.center(),
                                egui::Align2::CENTER_CENTER,
                                icon::X,
                                egui::FontId::proportional(13.0),
                                if remove_resp.hovered() { theme::rust() } else { theme::text_dim() },
                            );
                        }
                        if remove_resp.clicked() {
                            action = Some(Action::RemoveVisit(visit.url.clone()));
                        } else if response.clicked() {
                            action = Some(Action::Navigate(visit.url.clone()));
                        }
                    }
                    if shown == 0 {
                        ui.label(RichText::new("Nichts gefunden.").color(theme::text_dim()));
                    }
                });
            });
        });
    action
}

fn age_group(age_secs: u64) -> &'static str {
    match age_secs / 86_400 {
        0 => "Letzte 24 Stunden",
        1..=6 => "Letzte 7 Tage",
        7..=29 => "Letzte 30 Tage",
        _ => "Älter",
    }
}

#[cfg(test)]
mod tests {
    use super::moved_index;

    #[test]
    fn moved_index_follows_tab() {
        // Tab 0 nach 2 schieben: [a b c] -> [b c a]
        assert_eq!(moved_index(0, 0, 2), 2);
        assert_eq!(moved_index(1, 0, 2), 0);
        assert_eq!(moved_index(2, 0, 2), 1);
        // Tab 2 nach 0: [a b c] -> [c a b]
        assert_eq!(moved_index(2, 2, 0), 0);
        assert_eq!(moved_index(0, 2, 0), 1);
        assert_eq!(moved_index(1, 2, 0), 2);
        // Unbeteiligte bleiben.
        assert_eq!(moved_index(3, 0, 1), 3);
    }
}

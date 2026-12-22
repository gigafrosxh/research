//! Hauptfenster: Seitenleiste, Tabs, Werkzeugleiste und Inhalt.
//!
//! Das Layout folgt dem Codex-Entwurf in `design/codex/index.html`: Die
//! Seitenleiste reicht über die volle Höhe und trägt oben die Ampel-Knöpfe,
//! rechts davon liegen Tab-Leiste, Werkzeugleiste und Inhalt.

use std::path::PathBuf;

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_phosphor::regular as icon;

use crate::explorer::{self, ExplorerTab};
use crate::search::{IndexTab, SearchAction, SearchService, SearchTab};
use crate::theme;
use crate::web::{self, Engine, WebTab};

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
}

struct Tab {
    kind: TabKind,
}

impl Tab {
    fn title(&self) -> String {
        match &self.kind {
            TabKind::Start => "Start".to_owned(),
            TabKind::Web(w) => w.title(),
            TabKind::Files(f) => f.title(),
            TabKind::Search(s) => format!("{} – Suche", s.query),
            TabKind::Index(_) => "Suchindex".to_owned(),
        }
    }

    fn icon(&self) -> (&'static str, Color32) {
        match &self.kind {
            TabKind::Start => (icon::GEAR_SIX, theme::RUST),
            TabKind::Web(_) => (icon::GLOBE, theme::TEXT_DIM),
            TabKind::Files(_) => (icon::FOLDER_SIMPLE, theme::RUST),
            TabKind::Search(_) => (icon::MAGNIFYING_GLASS, theme::RUST),
            TabKind::Index(_) => (icon::DATABASE, theme::RUST),
        }
    }

    fn address(&self) -> String {
        match &self.kind {
            TabKind::Start => String::new(),
            TabKind::Web(w) => w.url().to_string(),
            TabKind::Files(f) => f.path.display().to_string(),
            TabKind::Search(s) => s.query.clone(),
            TabKind::Index(_) => INDEX_ADDRESS.to_owned(),
        }
    }
}

/// Interne Adresse der Seite „Suchindex“.
const INDEX_ADDRESS: &str = "rusty:index";

/// Aktionen, die nach dem Zeichnen ausgeführt werden.
enum Action {
    OpenIndex,
    Remember(String),
    NewTab,
    CloseTab(usize),
    Select(usize),
    Navigate(String),
    OpenFolder(PathBuf),
    OpenFolderNewTab(PathBuf),
    Back,
    Forward,
    Up,
    Reload,
}

pub struct RustyApp {
    engine: Option<Engine>,
    search: SearchService,
    /// Letzte Suchanfragen, neueste zuerst.
    history: Vec<String>,
    tabs: Vec<Tab>,
    active: usize,
    address: String,
    address_focus: bool,
    address_editing: bool,
    sidebar: bool,
    actions: Vec<Action>,
}

impl RustyApp {
    /// Erstellt das Fenster. `open` sind Adressen oder Pfade aus der
    /// Kommandozeile, die jeweils in einem eigenen Tab geöffnet werden.
    pub fn new(cc: &eframe::CreationContext<'_>, open: Vec<String>) -> Self {
        theme::apply(&cc.egui_ctx);
        let mut app = Self {
            engine: Some(Engine::new(&cc.egui_ctx)),
            search: SearchService::open(),
            history: Vec::new(),
            tabs: vec![Tab {
                kind: TabKind::Start,
            }],
            active: 0,
            address: String::new(),
            address_focus: open.is_empty(),
            address_editing: false,
            sidebar: true,
            actions: Vec::new(),
        };
        for (i, target) in open.into_iter().enumerate() {
            if i > 0 {
                app.actions.push(Action::NewTab);
            }
            app.actions.push(Action::Navigate(target));
        }
        app
    }

    fn select(&mut self, index: usize) {
        if let Some(TabKind::Web(w)) = self.tabs.get(self.active).map(|t| &t.kind) {
            w.set_active(false);
        }
        self.active = index.min(self.tabs.len().saturating_sub(1));
        if let Some(TabKind::Web(w)) = self.tabs.get(self.active).map(|t| &t.kind) {
            w.set_active(true);
        }
        self.address = self
            .tabs
            .get(self.active)
            .map(Tab::address)
            .unwrap_or_default();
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
        if let Some(url) = web::parse_address(&input) {
            self.open_url(url);
        } else {
            if let TabKind::Web(w) = &self.tabs[self.active].kind {
                w.set_active(false);
            }
            self.remember(&input);
            self.tabs[self.active].kind =
                TabKind::Search(Box::new(SearchTab::new(&self.search, input)));
        }
        self.address = self.tabs[self.active].address();
    }

    /// Lädt `url` im aktuellen Tab, als Web-Ansicht.
    fn open_url(&mut self, url: url::Url) {
        let tab = &mut self.tabs[self.active];
        match &mut tab.kind {
            TabKind::Web(w) => w.load(url),
            _ => {
                if let Some(w) = self.engine.as_ref().and_then(|e| e.open(url)) {
                    tab.kind = TabKind::Web(Box::new(w));
                }
            }
        }
    }

    fn open_folder(&mut self, ctx: &egui::Context, path: PathBuf, new_tab: bool) {
        if !new_tab {
            if let TabKind::Files(f) = &mut self.tabs[self.active].kind {
                f.navigate(ctx, path);
                self.address = self.tabs[self.active].address();
                return;
            }
        }
        let tab = Tab {
            kind: TabKind::Files(Box::new(ExplorerTab::new(ctx, path))),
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
        self.history.retain(|q| q != query);
        self.history.insert(0, query.to_owned());
        self.history.truncate(8);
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
        self.tabs.push(Tab {
            kind: TabKind::Index(Box::new(IndexTab::new())),
        });
        let last = self.tabs.len() - 1;
        self.select(last);
    }

    fn run_actions(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.actions) {
            match action {
                Action::OpenIndex => self.open_index(),
                Action::Remember(q) => self.remember(&q),
                Action::NewTab => {
                    self.tabs.push(Tab {
                        kind: TabKind::Start,
                    });
                    let last = self.tabs.len() - 1;
                    self.select(last);
                    self.address_focus = true;
                }
                Action::CloseTab(i) if i >= self.tabs.len() => {}
                Action::CloseTab(i) => {
                    if self.tabs.len() == 1 {
                        self.tabs[0] = Tab {
                            kind: TabKind::Start,
                        };
                        self.active = 0;
                        self.address.clear();
                    } else {
                        if let TabKind::Web(w) = &self.tabs[i].kind {
                            w.set_active(false);
                        }
                        self.tabs.remove(i);
                        let next = if self.active > i || self.active == self.tabs.len() {
                            self.active.saturating_sub(1)
                        } else {
                            self.active
                        };
                        self.active = next;
                        self.select(next);
                    }
                }
                Action::Select(i) => self.select(i),
                Action::Navigate(input) => self.navigate(ctx, input),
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
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|i| {
            let cmd = egui::Modifiers::COMMAND;
            if i.consume_key(cmd, egui::Key::T) {
                self.actions.push(Action::NewTab);
            }
            if i.consume_key(cmd, egui::Key::W) {
                self.actions.push(Action::CloseTab(self.active));
            }
            if i.consume_key(cmd, egui::Key::L) {
                self.address_focus = true;
            }
            if i.consume_key(cmd, egui::Key::R) {
                self.actions.push(Action::Reload);
            }
            if i.consume_key(cmd, egui::Key::E) {
                if let Some(home) = dirs::home_dir() {
                    self.actions.push(Action::OpenFolderNewTab(home));
                }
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
                self.sidebar = !self.sidebar;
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
                    .fill(theme::SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| {
                // Oben: Platz für die Ampel-Knöpfe und den Seitenleisten-Schalter.
                ui.horizontal(|ui| {
                    ui.set_height(26.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, icon::SIDEBAR_SIMPLE, true, "Seitenleiste (⌘⇧S)") {
                            self.sidebar = false;
                        }
                        drag_area(ui);
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::GEAR_SIX).size(26.0).color(theme::RUST));
                    ui.label(RichText::new("Rusty").size(22.0).strong());
                });
                ui.add_space(14.0);

                section(ui, "Favoriten");
                for (glyph, name, url) in [
                    (icon::CUBE, "Rust", "https://www.rust-lang.org"),
                    (icon::BOOK_OPEN, "docs.rs", "https://docs.rs"),
                    (icon::GLOBE, "Servo", "https://servo.org"),
                    (icon::GITHUB_LOGO, "GitHub", "https://github.com"),
                ] {
                    if sidebar_item(ui, glyph, name, false) {
                        self.actions.push(Action::Navigate(url.to_owned()));
                    }
                }
                ui.add_space(12.0);
                section(ui, "Suche");
                let on_index = matches!(self.tabs[self.active].kind, TabKind::Index(_));
                if sidebar_item(ui, icon::DATABASE, "Suchindex", on_index) {
                    self.actions.push(Action::OpenIndex);
                }
                if !self.history.is_empty() {
                    ui.add_space(12.0);
                    section(ui, "Letzte Suchen");
                    for query in self.history.iter().take(5) {
                        if sidebar_item(ui, icon::CLOCK_COUNTER_CLOCKWISE, query, false) {
                            self.actions.push(Action::Navigate(query.clone()));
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
                for (color, name) in [
                    (Color32::from_rgb(0xEF, 0x55, 0x50), "Wichtig"),
                    (theme::AMBER, "Arbeit"),
                    (theme::GREEN, "Privat"),
                    (theme::VIOLET, "Design"),
                ] {
                    tag_item(ui, color, name);
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::GEAR_SIX).color(theme::TEXT_DIM));
                        ui.label(RichText::new("Einstellungen").color(theme::TEXT_DIM))
                            .on_hover_text("Kommt in Version 0.3.0");
                    });
                    ui.separator();
                });
            });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let left = if self.sidebar {
            12
        } else {
            theme::TRAFFIC_LIGHT_INSET as i8
        };
        egui::Panel::top("tabs")
            .exact_size(theme::TABBAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(theme::CHROME)
                    .inner_margin(egui::Margin {
                        left,
                        right: 10,
                        top: 6,
                        bottom: 4,
                    }),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    if !self.sidebar
                        && icon_button(ui, icon::SIDEBAR_SIMPLE, true, "Seitenleiste (⌘⇧S)")
                    {
                        self.sidebar = true;
                    }
                    let count = self.tabs.len();
                    let width = ((ui.available_width() - 70.0) / count as f32).clamp(110.0, 260.0);
                    for i in 0..count {
                        self.tab(ui, i, width);
                    }
                    if icon_button(ui, icon::PLUS, true, "Neuer Tab (⌘T)") {
                        self.actions.push(Action::NewTab);
                    }
                    drag_area(ui);
                });
            });
    }

    fn tab(&mut self, ui: &mut egui::Ui, i: usize, width: f32) {
        let active = i == self.active;
        let title = self.tabs[i].title();
        let (glyph, glyph_color) = self.tabs[i].icon();
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
        let painter = ui.painter();
        let fill = if active {
            Color32::from_rgb(0x3A, 0x36, 0x32)
        } else if response.hovered() {
            Color32::from_rgb(0x2E, 0x2B, 0x28)
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, CornerRadius::same(8), fill);
        if active {
            painter.rect_stroke(
                rect,
                CornerRadius::same(8),
                Stroke::new(1.0, theme::HAIRLINE),
                egui::StrokeKind::Inside,
            );
        }
        painter.text(
            rect.left_center() + egui::vec2(14.0, 0.0),
            egui::Align2::LEFT_CENTER,
            glyph,
            egui::FontId::proportional(15.0),
            glyph_color,
        );
        let text_color = if active { theme::TEXT } else { theme::TEXT_DIM };
        let mut job = egui::text::LayoutJob::simple_singleline(
            title,
            egui::FontId::proportional(13.0),
            text_color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(width - 64.0);
        let galley = painter.layout_job(job);
        painter.galley(
            egui::pos2(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0),
            galley,
            text_color,
        );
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
                theme::RUST
            } else {
                theme::TEXT_DIM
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
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("toolbar")
            .exact_size(theme::TOOLBAR_HEIGHT)
            .frame(
                egui::Frame::new()
                    .fill(theme::CHROME)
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

                    let right_icons = 3.0 * 38.0 + 12.0;
                    let width = (ui.available_width() - right_icons).max(160.0);
                    self.address_field(ui, width, loading);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        icon_button(ui, icon::DOTS_THREE, true, "Mehr");
                        icon_button(ui, icon::EXPORT, true, "Teilen (kommt später)");
                        icon_button(ui, icon::STAR, true, "Lesezeichen (kommt später)");
                    });
                });
            });
    }

    fn address_field(&mut self, ui: &mut egui::Ui, width: f32, loading: bool) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 32.0), egui::Sense::hover());
        ui.painter().rect(
            rect,
            CornerRadius::same(9),
            theme::FIELD,
            Stroke::new(1.0, theme::HAIRLINE),
            egui::StrokeKind::Inside,
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(egui::vec2(12.0, 2.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut child;
        let (glyph, color) = match &self.tabs[self.active].kind {
            TabKind::Web(w) if w.url().scheme() == "https" => (icon::LOCK_SIMPLE, theme::TEXT_DIM),
            TabKind::Start => (icon::MAGNIFYING_GLASS, theme::TEXT_DIM),
            _ => self.tabs[self.active].icon(),
        };
        ui.label(RichText::new(glyph).color(color));

        let edit = egui::TextEdit::singleline(&mut self.address)
            .hint_text("Suchen, Adresse oder Ordner eingeben")
            .desired_width(ui.available_width() - 34.0)
            .frame(egui::Frame::NONE)
            .font(egui::FontId::proportional(13.5));
        let response = ui.add(edit);
        if self.address_focus {
            response.request_focus();
            self.address_focus = false;
        }
        self.address_editing = response.has_focus();
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.actions.push(Action::Navigate(self.address.clone()));
            self.address_editing = false;
        }
        let reload = if loading {
            icon::X
        } else {
            icon::ARROW_CLOCKWISE
        };
        if icon_button(ui, reload, true, "Neu laden (⌘R)") {
            self.actions.push(Action::Reload);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status")
            .exact_size(26.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::CHROME)
                    .inner_margin(egui::Margin::symmetric(16, 3)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let text = match &self.tabs[self.active].kind {
                        TabKind::Files(f) => f.status_text(),
                        TabKind::Web(w) if w.state.loading.get() => "Lädt…".to_owned(),
                        TabKind::Web(_) => "Fertig".to_owned(),
                        TabKind::Search(s) => s.status_text(),
                        TabKind::Index(i) => i.status_text(&self.search),
                        TabKind::Start => String::new(),
                    };
                    ui.label(RichText::new(text).small().color(theme::TEXT_DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(concat!("Rusty ", env!("CARGO_PKG_VERSION"), " · Servo"))
                                .small()
                                .color(theme::TEXT_DIM),
                        );
                        if matches!(self.tabs[self.active].kind, TabKind::Files(_)) {
                            ui.label(RichText::new("Vorschau").small().color(theme::TEXT_DIM));
                            key_cap(ui, "Leertaste");
                        }
                    });
                });
            });
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        let actions = &mut self.actions;
        let search = &self.search;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ui, |ui| match &mut self.tabs[self.active].kind {
                TabKind::Start => start_page(ui, actions),
                TabKind::Web(w) => w.show(ui),
                TabKind::Files(f) => f.show(ui),
                TabKind::Search(s) => match s.show(ui, search) {
                    Some(SearchAction::Open(url)) => actions.push(Action::Navigate(url)),
                    Some(SearchAction::OpenIndexPage) => actions.push(Action::OpenIndex),
                    Some(SearchAction::Searched(q)) => actions.push(Action::Remember(q)),
                    None => {}
                },
                TabKind::Index(i) => i.show(ui, search),
            });
    }
}

impl eframe::App for RustyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(engine) = &self.engine {
            engine.spin();
        }
        self.shortcuts(&ctx);
        if self.sidebar {
            self.sidebar(ui);
        }
        self.tab_bar(ui);
        self.toolbar(ui);
        self.status_bar(ui);
        self.content(ui);
        self.run_actions(&ctx);

        // Titel des Fensters folgt dem aktiven Tab.
        let title = format!("{} – Rusty", self.tabs[self.active].title());
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }

    fn on_exit(&mut self) {
        // Web-Ansichten vor der Engine freigeben.
        self.tabs.clear();
        self.engine.take();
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
        .on_hover_text(hint)
        .clicked()
}

fn key_cap(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .stroke(Stroke::new(1.0, theme::HAIRLINE))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(5, 0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(theme::TEXT_DIM));
        });
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(2.0);
    ui.label(
        RichText::new(title)
            .size(12.0)
            .strong()
            .color(theme::TEXT_DIM),
    );
    ui.add_space(2.0);
}

fn sidebar_item(ui: &mut egui::Ui, glyph: &str, name: &str, selected: bool) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    let fill = if selected {
        theme::RUST.gamma_multiply(0.22)
    } else if response.hovered() {
        Color32::from_rgb(0x2E, 0x2B, 0x28)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
    ui.painter().text(
        rect.left_center() + egui::vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        glyph,
        egui::FontId::proportional(16.0),
        theme::RUST,
    );
    ui.painter().text(
        rect.left_center() + egui::vec2(36.0, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(14.0),
        if selected { theme::RUST } else { theme::TEXT },
    );
    response.clicked()
}

fn tag_item(ui: &mut egui::Ui, color: Color32, name: &str) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::hover());
    ui.painter()
        .circle_filled(rect.left_center() + egui::vec2(15.0, 0.0), 5.0, color);
    ui.painter().text(
        rect.left_center() + egui::vec2(36.0, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(14.0),
        theme::TEXT,
    );
}

fn start_page(ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.2).max(24.0));
        ui.label(RichText::new(icon::GEAR_SIX).size(64.0).color(theme::RUST));
        ui.label(RichText::new("Rusty").size(36.0).strong());
        ui.label(
            RichText::new("Browser, Dateien und eigene Suche in einem Fenster")
                .color(theme::TEXT_DIM),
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
        let tiles = [
            (icon::CUBE, "rust-lang.org", "https://www.rust-lang.org"),
            (icon::GLOBE, "servo.org", "https://servo.org"),
            (icon::FOLDER_SIMPLE, "Dateien", "~"),
            (icon::BOOK_OPEN, "docs.rs", "https://docs.rs"),
        ];
        let tile_w = 128.0;
        let gap = 14.0;
        let total = tiles.len() as f32 * tile_w + (tiles.len() - 1) as f32 * gap;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
            for (glyph, label, target) in tiles {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(tile_w, 84.0), egui::Sense::click());
                let fill = if response.hovered() {
                    Color32::from_rgb(0x30, 0x2C, 0x29)
                } else {
                    theme::CHROME
                };
                let stroke = if response.hovered() {
                    theme::RUST_DEEP
                } else {
                    theme::HAIRLINE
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
                    theme::RUST,
                );
                ui.painter().text(
                    rect.center() + egui::vec2(0.0, 18.0),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(13.0),
                    theme::TEXT,
                );
                if response.clicked() {
                    actions.push(Action::Navigate(target.to_owned()));
                }
            }
        });
    });
}

/// Ersetzt ein führendes `~` durch den Benutzerordner.
fn expand_home(input: &str) -> PathBuf {
    if input == "~" {
        return dirs::home_dir().unwrap_or_default();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(input)
}

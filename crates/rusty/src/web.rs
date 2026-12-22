//! Web-Ansicht auf Basis der Servo-Engine.
//!
//! Jeder Web-Tab bekommt eine eigene Servo-`WebView`, die in einen
//! Software-Renderkontext zeichnet. Das fertige Bild wird ausgelesen und als
//! Textur in der egui-Oberfläche angezeigt. Das ist für den Prototyp einfach
//! und plattformunabhängig; ein direkter GPU-Pfad folgt in Issue #9.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use dpi::PhysicalSize;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use servo::{
    DeviceIntRect, DevicePoint, EventLoopWaker, InputEvent, Key, KeyState, KeyboardEvent,
    LoadStatus, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent,
    NamedKey, RenderingContext, Servo, ServoBuilder, SoftwareRenderingContext, WebView,
    WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

/// Weckt die egui-Ereignisschleife, wenn Servo Arbeit hat.
#[derive(Clone)]
struct EguiWaker(egui::Context);

impl EventLoopWaker for EguiWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        self.0.request_repaint();
    }
}

/// Eine gemeinsame Servo-Instanz für alle Tabs.
pub struct Engine {
    servo: Servo,
    ctx: egui::Context,
}

impl Engine {
    pub fn new(ctx: &egui::Context) -> Self {
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(EguiWaker(ctx.clone())))
            .build();
        servo.setup_logging();
        Self {
            servo,
            ctx: ctx.clone(),
        }
    }

    /// Lässt Servo anstehende Arbeit erledigen. Einmal pro Frame aufrufen.
    pub fn spin(&self) {
        self.servo.spin_event_loop();
    }

    /// Öffnet eine neue Web-Ansicht für `url`.
    pub fn open(&self, url: Url) -> Option<WebTab> {
        let size = PhysicalSize::new(1024, 768);
        let rendering_context = match SoftwareRenderingContext::new(size) {
            Ok(rc) => Rc::new(rc),
            Err(err) => {
                eprintln!("Rusty: Renderkontext konnte nicht erstellt werden: {err:?}");
                return None;
            }
        };
        let _ = rendering_context.make_current();

        let state = Rc::new(PageState::new(self.ctx.clone(), url.clone()));
        let webview = WebViewBuilder::new(&self.servo, rendering_context.clone())
            .url(url)
            .delegate(state.clone())
            .build();
        webview.show();
        webview.set_focused(true);

        Some(WebTab {
            webview,
            rendering_context,
            state,
            texture: None,
            size,
            recorded: None,
            seen: None,
            find: None,
            reader: None,
        })
    }
}

/// Zustand einer Seite, den Servo über den Delegate meldet.
pub struct PageState {
    ctx: egui::Context,
    pub title: RefCell<Option<String>>,
    pub url: RefCell<Url>,
    pub loading: Cell<bool>,
    pub can_go_back: Cell<bool>,
    pub can_go_forward: Cell<bool>,
    frame_ready: Cell<bool>,
}

impl PageState {
    fn new(ctx: egui::Context, url: Url) -> Self {
        Self {
            ctx,
            title: RefCell::new(None),
            url: RefCell::new(url),
            loading: Cell::new(true),
            can_go_back: Cell::new(false),
            can_go_forward: Cell::new(false),
            frame_ready: Cell::new(false),
        }
    }
}

impl WebViewDelegate for PageState {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.frame_ready.set(true);
        self.ctx.request_repaint();
    }

    fn notify_url_changed(&self, _webview: WebView, url: Url) {
        *self.url.borrow_mut() = url;
        self.ctx.request_repaint();
    }

    fn notify_page_title_changed(&self, _webview: WebView, title: Option<String>) {
        *self.title.borrow_mut() = title.filter(|t| !t.trim().is_empty());
        self.ctx.request_repaint();
    }

    fn notify_load_status_changed(&self, _webview: WebView, status: LoadStatus) {
        self.loading.set(!matches!(status, LoadStatus::Complete));
        self.ctx.request_repaint();
    }

    fn notify_history_changed(&self, _webview: WebView, entries: Vec<Url>, current: usize) {
        self.can_go_back.set(current > 0);
        self.can_go_forward.set(current + 1 < entries.len());
        self.ctx.request_repaint();
    }
}

/// Ein Tab mit einer Webseite.
pub struct WebTab {
    webview: WebView,
    rendering_context: Rc<SoftwareRenderingContext>,
    pub state: Rc<PageState>,
    texture: Option<TextureHandle>,
    size: PhysicalSize<u32>,
    /// Adresse und Titel, die zuletzt in den Verlauf geschrieben wurden.
    pub(crate) recorded: Option<(String, String)>,
    /// Zuletzt gesehene Adresse und seit wann sie steht. Erst wenn eine
    /// Adresse eine Weile bleibt, kommt sie in den Verlauf: Seiten wie
    /// Karten ändern ihre Adresse sonst bei jeder Bewegung.
    pub(crate) seen: Option<(String, std::time::Instant)>,
    /// Leiste „Auf der Seite suchen“ (Cmd+F), falls offen.
    pub find: Option<FindBar>,
    /// Leseansicht (Cmd+Shift+R), falls offen.
    pub reader: Option<ReaderState>,
}

type ArticleSlot = Rc<RefCell<Option<Result<crate::reader::Article, String>>>>;

/// Zustand der Leseansicht.
pub struct ReaderState {
    /// Adresse, für die sie geöffnet wurde; eine andere Seite schließt sie.
    url: Url,
    article: ArticleSlot,
    /// Schriftgröße für Fließtext in Punkten.
    size: f32,
}

/// Zustand der Seitensuche.
pub struct FindBar {
    pub query: String,
    /// Zuletzt an die Seite geschickte Anfrage.
    sent: String,
    /// Antwort der Seite: (aktueller Treffer, Anzahl).
    result: Rc<Cell<Option<(u32, u32)>>>,
    focus: bool,
}

impl FindBar {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            sent: String::new(),
            result: Rc::new(Cell::new(None)),
            focus: true,
        }
    }
}

/// Sucht `q` auf der Seite, markiert alle Treffer und springt zum nächsten
/// (`dir` 1), vorigen (-1) oder ersten (0). Gibt „aktuell/Anzahl“ zurück.
/// Servo hat keine eigene Seitensuche, daher als Skript in der Seite.
const FIND_SCRIPT: &str = r##"(function (q, dir) {
  const S = window.__rustyFind || (window.__rustyFind = { marks: [], idx: -1, q: "" });
  const LIMIT = 1000;
  function clear() {
    for (const m of S.marks) {
      const p = m.parentNode;
      if (!p) continue;
      p.replaceChild(document.createTextNode(m.textContent), m);
      p.normalize();
    }
    S.marks = []; S.idx = -1;
  }
  function paint(m, current) {
    m.style.background = current ? "#ff7a1a" : "#ffd27a";
    m.style.color = "#000";
  }
  if (q !== S.q) {
    clear();
    S.q = q;
    if (q && document.body) {
      const lower = q.toLowerCase();
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
        acceptNode(n) {
          const p = n.parentElement;
          if (!p || /^(SCRIPT|STYLE|NOSCRIPT|TEXTAREA)$/.test(p.tagName)) return NodeFilter.FILTER_REJECT;
          return n.nodeValue.toLowerCase().includes(lower) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        }
      });
      const nodes = [];
      while (walker.nextNode()) nodes.push(walker.currentNode);
      outer: for (const n of nodes) {
        let node = n, i;
        while (node && (i = node.nodeValue.toLowerCase().indexOf(lower)) >= 0) {
          const hit = node.splitText(i);
          node = hit.splitText(q.length);
          const m = document.createElement("mark");
          m.className = "__rusty_find";
          hit.parentNode.replaceChild(m, hit);
          m.appendChild(hit);
          paint(m, false);
          S.marks.push(m);
          if (S.marks.length >= LIMIT) break outer;
        }
      }
    }
    dir = 0;
  }
  const n = S.marks.length;
  if (!n) return "0/0";
  if (S.idx >= 0) paint(S.marks[S.idx], false);
  S.idx = S.idx < 0 || dir === 0 ? (dir < 0 ? n - 1 : 0) : (S.idx + dir + n) % n;
  const cur = S.marks[S.idx];
  paint(cur, true);
  cur.scrollIntoView({ block: "center" });
  return (S.idx + 1) + "/" + n;
})"##;

impl WebTab {
    /// Seitensuche ausführen; das Ergebnis landet in `find.result`.
    fn run_find(&self, query: &str, dir: i32) {
        let Some(find) = &self.find else { return };
        let script = format!(
            "{FIND_SCRIPT}({}, {dir})",
            serde_json::to_string(query).unwrap_or_else(|_| "\"\"".into())
        );
        let result = find.result.clone();
        self.webview.evaluate_javascript(script, move |value| {
            let parsed = match value {
                Ok(servo::JSValue::String(s)) => s
                    .split_once('/')
                    .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))),
                _ => None,
            };
            result.set(Some(parsed.unwrap_or((0, 0))));
        });
    }

    /// Leseansicht ein- oder ausschalten.
    pub fn toggle_reader(&mut self) {
        if self.reader.take().is_some() {
            return;
        }
        self.close_find();
        let article: ArticleSlot = Rc::new(RefCell::new(None));
        let slot = article.clone();
        self.webview
            .evaluate_javascript(crate::reader::SCRIPT, move |value| {
                let result = match value {
                    Ok(servo::JSValue::String(json)) => crate::reader::Article::parse(&json),
                    Ok(_) => Err("Die Seite lieferte keinen lesbaren Inhalt.".to_owned()),
                    Err(e) => Err(format!("Seite konnte nicht gelesen werden: {e:?}")),
                };
                *slot.borrow_mut() = Some(result);
            });
        self.reader = Some(ReaderState {
            url: self.url(),
            article,
            size: 17.0,
        });
    }

    /// Zeichnet die Leseansicht. Gibt eine angeklickte Adresse zurück.
    fn reader_ui(&mut self, ui: &mut egui::Ui) -> Option<String> {
        use crate::theme;
        use egui::RichText;
        let reader = self.reader.as_mut()?;
        let mut clicked = None;
        let mut close = false;
        egui::Frame::new()
            .fill(theme::chrome())
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{}  Leseansicht",
                            egui_phosphor::regular::BOOK_OPEN_TEXT
                        ))
                        .color(theme::text_dim()),
                    );
                    if ui.button("A−").on_hover_text("Kleinere Schrift").clicked() {
                        reader.size = (reader.size - 1.0).max(12.0);
                    }
                    if ui.button("A+").on_hover_text("Größere Schrift").clicked() {
                        reader.size = (reader.size + 1.0).min(28.0);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("Original anzeigen")
                            .on_hover_text(crate::theme::keys("Leseansicht schließen (⌘⇧R)"))
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        if close {
            self.reader = None;
            return None;
        }
        let size = reader.size;
        let article = reader.article.borrow();
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0.0, theme::bg());
        match article.as_ref() {
            None => {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| ui.spinner());
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(50));
            }
            Some(Err(err)) => {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(err).color(theme::text_dim()));
                });
            }
            Some(Ok(article)) => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let width = ui.available_width().min(size * 42.0);
                        let side = (ui.available_width() - width) / 2.0;
                        ui.horizontal(|ui| {
                            ui.add_space(side);
                            ui.vertical(|ui| {
                                ui.set_width(width);
                                ui.add_space(28.0);
                                ui.label(
                                    RichText::new(&article.site)
                                        .size(size * 0.8)
                                        .color(theme::rust()),
                                );
                                ui.label(
                                    RichText::new(&article.title)
                                        .size(size * 1.9)
                                        .strong()
                                        .color(theme::text()),
                                );
                                ui.label(
                                    RichText::new(format!("{} Min. Lesezeit", article.minutes()))
                                        .size(size * 0.8)
                                        .color(theme::text_dim()),
                                );
                                ui.add_space(size);
                                // Erste Überschrift wiederholt oft nur den Titel.
                                let skip_first = article.blocks.first().is_some_and(|b| {
                                    b.kind == "h1"
                                        && b.spans
                                            .iter()
                                            .map(|s| s.text.as_str())
                                            .collect::<String>()
                                            .trim()
                                            == article.title.trim()
                                });
                                for block in article.blocks.iter().skip(usize::from(skip_first)) {
                                    if let Some(url) = reader_block(ui, block, size) {
                                        clicked = Some(url);
                                    }
                                }
                                ui.add_space(60.0);
                            });
                        });
                    });
            }
        }
        clicked
    }

    /// Öffnet die Suchleiste oder setzt den Fokus wieder hinein.
    pub fn open_find(&mut self) {
        match &mut self.find {
            Some(find) => find.focus = true,
            None => self.find = Some(FindBar::new()),
        }
    }

    /// Schließt die Suchleiste und entfernt die Markierungen.
    pub fn close_find(&mut self) {
        if self.find.is_some() {
            self.run_find("", 0);
            self.find = None;
        }
    }

    /// Zeichnet die Suchleiste über der Seite.
    fn find_ui(&mut self, ui: &mut egui::Ui) {
        let Some(find) = &mut self.find else { return };
        let mut step = None;
        let mut close = false;
        egui::Frame::new()
            .fill(crate::theme::chrome())
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(egui_phosphor::regular::MAGNIFYING_GLASS)
                            .color(crate::theme::text_dim()),
                    );
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut find.query)
                            .hint_text("Auf der Seite suchen")
                            .desired_width(260.0),
                    );
                    if find.focus {
                        edit.request_focus();
                        find.focus = false;
                    }
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if enter {
                        let back = ui.input(|i| i.modifiers.shift);
                        step = Some(if back { -1 } else { 1 });
                        // Fokus behalten, damit Enter weiterspringt.
                        edit.request_focus();
                    }
                    if edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape))
                        || edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape))
                    {
                        close = true;
                    }
                    let label = match find.result.get() {
                        _ if find.query.is_empty() => String::new(),
                        Some((_, 0)) => "Keine Treffer".to_owned(),
                        Some((cur, total)) if total >= 1000 => format!("{cur} von 1000+"),
                        Some((cur, total)) => format!("{cur} von {total}"),
                        None => String::new(),
                    };
                    ui.label(egui::RichText::new(label).color(crate::theme::text_dim()));
                    if ui
                        .button(egui_phosphor::regular::CARET_UP)
                        .on_hover_text("Voriger Treffer (Shift+Enter)")
                        .clicked()
                    {
                        step = Some(-1);
                    }
                    if ui
                        .button(egui_phosphor::regular::CARET_DOWN)
                        .on_hover_text("Nächster Treffer (Enter)")
                        .clicked()
                    {
                        step = Some(1);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(egui_phosphor::regular::X)
                            .on_hover_text("Schließen (Escape)")
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        if close {
            self.close_find();
            return;
        }
        let Some(find) = &mut self.find else { return };
        if find.query != find.sent {
            // Beim Tippen neu suchen und zum ersten Treffer springen.
            find.sent = find.query.clone();
            find.result.set(None);
            let query = find.query.clone();
            self.run_find(&query, 0);
        } else if let Some(dir) = step {
            let query = find.query.clone();
            self.run_find(&query, dir);
        }
    }

    pub fn title(&self) -> String {
        self.state.title.borrow().clone().unwrap_or_else(|| {
            self.state
                .url
                .borrow()
                .host_str()
                .unwrap_or("Neue Seite")
                .to_owned()
        })
    }

    pub fn url(&self) -> Url {
        self.state.url.borrow().clone()
    }

    pub fn load(&self, url: Url) {
        self.webview.load(url);
    }

    pub fn reload(&self) {
        self.webview.reload();
    }

    pub fn back(&self) {
        if self.webview.can_go_back() {
            self.webview.go_back(1);
        }
    }

    pub fn forward(&self) {
        if self.webview.can_go_forward() {
            self.webview.go_forward(1);
        }
    }

    pub fn set_active(&self, active: bool) {
        if active {
            self.webview.show();
        } else {
            self.webview.hide();
        }
        self.webview.set_focused(active);
    }

    /// Zeichnet die Seite in `ui` und leitet Maus und Tastatur an Servo weiter.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        // Andere Seite geladen: Leseansicht gehört zur alten.
        if self.reader.as_ref().is_some_and(|r| r.url != self.url()) {
            self.reader = None;
        }
        if self.reader.is_some() {
            if let Some(url) = self.reader_ui(ui)
                && let Ok(url) = Url::parse(&url)
            {
                self.reader = None;
                self.load(url);
            }
            return;
        }
        self.find_ui(ui);
        let rect = ui.available_rect_before_wrap();
        let ppp = ui.ctx().pixels_per_point();
        let wanted = PhysicalSize::new(
            ((rect.width() * ppp).round() as u32).max(1),
            ((rect.height() * ppp).round() as u32).max(1),
        );
        if wanted != self.size {
            self.size = wanted;
            let _ = self.rendering_context.make_current();
            self.webview.resize(wanted);
            self.webview.set_hidpi_scale_factor(euclid::Scale::new(ppp));
        }

        if self.state.frame_ready.replace(false) || self.texture.is_none() {
            self.repaint_texture(ui.ctx());
        }

        let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            ui.painter().rect_filled(rect, 0.0, egui::Color32::WHITE);
        }

        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        self.forward_input(ui, &response, rect, ppp);

        if self.state.loading.get() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn repaint_texture(&mut self, ctx: &egui::Context) {
        let _ = self.rendering_context.make_current();
        self.webview.paint();
        let size = self.rendering_context.size();
        let source =
            DeviceIntRect::from_size(euclid::Size2D::new(size.width as i32, size.height as i32));
        if let Some(image) = self.rendering_context.read_to_image(source) {
            let color = ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            );
            match &mut self.texture {
                Some(texture) => texture.set(color, TextureOptions::LINEAR),
                None => {
                    self.texture =
                        Some(ctx.load_texture("rusty-web", color, TextureOptions::LINEAR))
                }
            }
        }
        self.rendering_context.present();
    }

    fn forward_input(&self, ui: &egui::Ui, response: &egui::Response, rect: egui::Rect, ppp: f32) {
        let to_point = |pos: egui::Pos2| {
            let local = (pos - rect.min) * ppp;
            WebViewPoint::Device(DevicePoint::new(local.x, local.y))
        };
        let focused = response.has_focus();
        let hovered = response.hovered() || response.contains_pointer();

        let events = ui.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::PointerMoved(pos) if rect.contains(pos) => {
                    self.webview
                        .notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(to_point(
                            pos,
                        ))));
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } if rect.contains(pos) || !pressed => {
                    // Loslassen immer weitergeben, auch außerhalb der Seite,
                    // sonst bleibt z. B. eine Textauswahl "hängen".
                    let button = match button {
                        egui::PointerButton::Primary => MouseButton::Primary,
                        egui::PointerButton::Secondary => MouseButton::Secondary,
                        egui::PointerButton::Middle => MouseButton::Auxiliary,
                        egui::PointerButton::Extra1 => MouseButton::Back,
                        egui::PointerButton::Extra2 => MouseButton::Forward,
                    };
                    let action = if pressed {
                        MouseButtonAction::Down
                    } else {
                        MouseButtonAction::Up
                    };
                    self.webview.notify_input_event(InputEvent::MouseButton(
                        MouseButtonEvent::new(action, button, to_point(pos)),
                    ));
                }
                egui::Event::MouseWheel {
                    delta, modifiers, ..
                } if hovered => {
                    let pos = ui.input(|i| i.pointer.hover_pos()).unwrap_or(rect.center());
                    let wheel = WheelDelta {
                        x: (delta.x * ppp) as f64,
                        y: (delta.y * ppp) as f64,
                        z: 0.0,
                        mode: WheelMode::DeltaPixel,
                    };
                    self.webview
                        .notify_input_event(InputEvent::Wheel(WheelEvent::new(
                            wheel,
                            to_point(pos),
                            convert_modifiers(modifiers),
                        )));
                }
                egui::Event::Text(text) if focused => {
                    for ch in text.chars() {
                        let key = Key::Character(ch.to_string());
                        self.send_key(KeyState::Down, key.clone());
                        self.send_key(KeyState::Up, key);
                    }
                }
                egui::Event::Key { key, pressed, .. } if focused => {
                    if let Some(named) = convert_key(key) {
                        let state = if pressed {
                            KeyState::Down
                        } else {
                            KeyState::Up
                        };
                        self.send_key(state, Key::Named(named));
                    }
                }
                _ => {}
            }
        }
    }

    fn send_key(&self, state: KeyState, key: Key) {
        self.webview
            .notify_input_event(InputEvent::Keyboard(KeyboardEvent::from_state_and_key(
                state, key,
            )));
    }
}

fn convert_modifiers(m: egui::Modifiers) -> Modifiers {
    let mut out = Modifiers::empty();
    out.set(Modifiers::SHIFT, m.shift);
    out.set(Modifiers::CONTROL, m.ctrl);
    out.set(Modifiers::ALT, m.alt);
    out.set(Modifiers::META, m.mac_cmd);
    out
}

fn convert_key(key: egui::Key) -> Option<NamedKey> {
    use egui::Key as K;
    Some(match key {
        K::Enter => NamedKey::Enter,
        K::Backspace => NamedKey::Backspace,
        K::Delete => NamedKey::Delete,
        K::Tab => NamedKey::Tab,
        K::Escape => NamedKey::Escape,
        K::ArrowUp => NamedKey::ArrowUp,
        K::ArrowDown => NamedKey::ArrowDown,
        K::ArrowLeft => NamedKey::ArrowLeft,
        K::ArrowRight => NamedKey::ArrowRight,
        K::Home => NamedKey::Home,
        K::End => NamedKey::End,
        K::PageUp => NamedKey::PageUp,
        K::PageDown => NamedKey::PageDown,
        _ => return None,
    })
}

/// Macht aus einer Eingabe in der Adressleiste eine URL.
///
/// Gibt `None` zurück, wenn die Eingabe eher eine Suchanfrage ist.
pub fn parse_address(input: &str) -> Option<Url> {
    let input = input.trim();
    if input.is_empty() || input.contains(' ') {
        return None;
    }
    // Lokale Pfade sind nie Web-Adressen; sonst ginge z. B. "/Users/a/b.txt"
    // als https-Anfrage an einen fremden Server.
    if is_local_path(input) {
        return None;
    }
    if let Ok(url) = Url::parse(input)
        && matches!(url.scheme(), "http" | "https" | "file" | "data" | "about")
    {
        return Some(url);
    }
    // Host ist alles bis zum ersten "/", ohne Port.
    let host = input.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit_once(':').map_or(host, |(h, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    let valid_chars = host
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '.');
    let looks_like_host = host == "localhost"
        || (valid_chars
            && host.contains('.')
            && !host.starts_with('.')
            && !host.ends_with('.')
            && host.rsplit('.').next().is_some_and(|tld| {
                tld.chars().any(char::is_alphabetic) || host.split('.').count() == 4
            }));
    if looks_like_host {
        let scheme = if host == "localhost" || host.starts_with("127.") {
            "http"
        } else {
            "https"
        };
        return Url::parse(&format!("{scheme}://{input}")).ok();
    }
    None
}

/// `true` für Eingaben wie `/Users/…`, `~/…`, `C:\…` oder `\\server\…`.
pub fn is_local_path(input: &str) -> bool {
    let bytes = input.as_bytes();
    input.starts_with('/')
        || input.starts_with('~')
        || input.starts_with('\\')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
}

/// Zeichnet einen Block der Leseansicht; gibt einen angeklickten Link zurück.
fn reader_block(ui: &mut egui::Ui, block: &crate::reader::Block, size: f32) -> Option<String> {
    use crate::theme;
    use egui::RichText;
    let mut clicked = None;
    let heading = |factor: f32| {
        let text: String = block.spans.iter().map(|s| s.text.as_str()).collect();
        RichText::new(text.trim().to_owned())
            .size(size * factor)
            .strong()
            .color(theme::text())
    };
    match block.kind.as_str() {
        "h1" => {
            ui.add_space(size * 0.8);
            ui.label(heading(1.6));
        }
        "h2" => {
            ui.add_space(size * 0.8);
            ui.label(heading(1.35));
        }
        "h3" | "h4" => {
            ui.add_space(size * 0.5);
            ui.label(heading(1.12));
        }
        "pre" => {
            let text: String = block.spans.iter().map(|s| s.text.as_str()).collect();
            egui::Frame::new()
                .fill(theme::field())
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(text.trim_end())
                            .monospace()
                            .size(size * 0.8)
                            .color(theme::text()),
                    );
                });
        }
        kind => {
            let quote = kind == "quote";
            let mut paint = |ui: &mut egui::Ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if kind == "li" {
                        ui.label(RichText::new("•  ").size(size).color(theme::rust()));
                    }
                    for span in &block.spans {
                        let mut text = RichText::new(&span.text).size(size);
                        if quote {
                            text = text.italics();
                        }
                        match &span.href {
                            Some(href) => {
                                if ui
                                    .link(text.color(theme::rust()))
                                    .on_hover_text(href)
                                    .clicked()
                                {
                                    clicked = Some(href.clone());
                                }
                            }
                            None => {
                                ui.label(text.color(theme::text()));
                            }
                        }
                    }
                });
            };
            if quote {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 14,
                        ..Default::default()
                    })
                    .stroke(egui::Stroke::NONE)
                    .show(ui, |ui| {
                        let top = ui.cursor().top();
                        paint(ui);
                        let bottom = ui.min_rect().bottom();
                        let x = ui.min_rect().left() - 8.0;
                        ui.painter()
                            .vline(x, top..=bottom, egui::Stroke::new(3.0, theme::rust()));
                    });
            } else {
                paint(ui);
            }
        }
    }
    ui.add_space(size * 0.55);
    clicked
}

#[cfg(test)]
mod tests {
    use super::parse_address;

    #[test]
    fn erkennt_urls_und_suchanfragen() {
        assert_eq!(
            parse_address("rust-lang.org").unwrap().as_str(),
            "https://rust-lang.org/"
        );
        assert_eq!(
            parse_address("http://example.com/a").unwrap().as_str(),
            "http://example.com/a"
        );
        assert!(parse_address("wie schnell ist rust").is_none());
        assert!(parse_address("rust").is_none());
        assert!(parse_address("/Users/daniel/notizen.txt").is_none());
        assert!(parse_address("~/a.b").is_none());
        assert!(parse_address("C:\\Users\\a.txt").is_none());
        assert!(parse_address("localhosting").is_none());
        assert!(parse_address("datei.").is_none());
        assert_eq!(
            parse_address("localhost:8080/test").unwrap().as_str(),
            "http://localhost:8080/test"
        );
        assert_eq!(
            parse_address("docs.rs/serde").unwrap().as_str(),
            "https://docs.rs/serde"
        );
        assert!(parse_address("").is_none());
    }
}

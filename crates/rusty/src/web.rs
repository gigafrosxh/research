//! Web-Ansicht auf Basis der Servo-Engine.
//!
//! Jeder Web-Tab bekommt eine eigene Servo-`WebView`, die in einen
//! Software-Renderkontext zeichnet. Das fertige Bild wird ausgelesen und als
//! Textur in der egui-Oberfläche angezeigt. Das ist für den Prototyp einfach
//! und plattformunabhängig; ein direkter GPU-Pfad folgt in Issue #9.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::theme;
use dpi::PhysicalSize;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use servo::{
    ColorPicker, ContextMenu, ContextMenuAction, ContextMenuItem, CreateNewWebViewRequest, Cursor,
    DeviceIntRect, DevicePoint, EmbedderControl, EmbedderControlId, EventLoopWaker, FilePicker,
    InputEvent, Key, KeyState, KeyboardEvent, LoadStatus, Modifiers, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseMoveEvent, NamedKey, NavigationRequest,
    RenderingContext, RgbColor, SelectElement, SelectElementOptionOrOptgroup, Servo, ServoBuilder,
    SimpleDialog, SoftwareRenderingContext, UserContentManager, UserScript, WebResourceLoad,
    WebResourceResponse, WebView, WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta,
    WheelEvent, WheelMode,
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
    content: Rc<UserContentManager>,
    blocker: SharedBlocker,
    /// Geheimnis des Download-Skripts.
    token: Rc<str>,
}

/// Skript für jede Seite: Fokussiert eine Auswahlliste schon beim Drücken
/// der Maus. Servo 0.9 öffnet die Liste beim Drücken und schließt sie sofort
/// wieder, wenn das Element erst danach den Fokus bekommt.
const SELECT_FOCUS_SCRIPT: &str = r#"document.addEventListener("mousedown", function (e) {
  if (e.button !== 0 || !e.isTrusted) return;
  const s = e.target && e.target.closest ? e.target.closest("select") : null;
  if (s && !s.disabled && document.activeElement !== s) s.focus({ preventScroll: true });
}, true);"#;

/// Servo 0.9 kann keine Downloads. Das Skript fängt echte Klicks
/// (`isTrusted`) auf Links mit `download`-Attribut oder auf Datei-Adressen
/// ab und leitet auf eine Adresse um, die `request_navigation` abfängt.
/// Das geheime Token je Start beweist, dass die Umleitung von diesem Skript
/// kommt: Die Seite sieht weder den Skripttext noch die Variablen darin,
/// und Hilfsfunktionen werden gesichert, bevor Seitenskripte laufen.
/// `.invalid` löst nie auf, falls das Abfangen einmal fehlt.
pub const DOWNLOAD_HOST: &str = "rusty-download.invalid";
const DOWNLOAD_SCRIPT: &str = r#"(function () {
  const T = "@TOKEN@", enc = encodeURIComponent, Url = URL, loc = location;
  const files = /\.(@EXT@)$/i, schemes = /^(https?|data):/i;
  document.addEventListener("click", function (e) {
    if (!e.isTrusted || e.defaultPrevented || e.button !== 0) return;
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const a = e.target && e.target.closest ? e.target.closest("a[href]") : null;
    if (!a) return;
    const href = a.href;
    if (!schemes.test(href)) return;
    const named = a.hasAttribute("download");
    let file = false;
    try { file = /^https?:/i.test(href) && files.test(new Url(href).pathname); } catch (_) {}
    if (!named && !file) return;
    e.preventDefault();
    loc.href = "http://rusty-download.invalid/?t=" + T + "&u=" + enc(href) +
      "&n=" + enc(named ? (a.getAttribute("download") || "") : "") + "&d=" + (named ? 1 : 0);
  }, false);
})();"#;

/// Zufälliges Token je Start (128 Bit aus den zufälligen Schlüsseln der
/// Standardbibliothek).
fn random_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        h.finish()
    };
    format!("{:016x}{:016x}", part(), part())
}

impl Engine {
    pub fn new(ctx: &egui::Context) -> Self {
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(EguiWaker(ctx.clone())))
            .build();
        servo.setup_logging();
        let content = Rc::new(UserContentManager::new(&servo));
        content.add_script(Rc::new(UserScript::new(
            SELECT_FOCUS_SCRIPT.to_owned(),
            None,
        )));
        let token: Rc<str> = random_token().into();
        let script = DOWNLOAD_SCRIPT
            .replace("@TOKEN@", &token)
            .replace("@EXT@", &crate::downloads::extension_pattern());
        content.add_script(Rc::new(UserScript::new(script, None)));
        Self {
            token,
            servo,
            ctx: ctx.clone(),
            content,
            blocker: Rc::new(RefCell::new(crate::blocker::Blocker::new(true, &[]))),
        }
    }

    /// Gemeinsamer Tracker-Blocker aller Web-Ansichten.
    pub fn blocker(&self) -> &SharedBlocker {
        &self.blocker
    }

    /// Lässt Servo anstehende Arbeit erledigen. Einmal pro Frame aufrufen.
    pub fn spin(&self) {
        self.servo.spin_event_loop();
    }

    /// Öffnet eine neue Web-Ansicht für `url`.
    pub fn open(&self, url: Url) -> Option<WebTab> {
        let size = PhysicalSize::new(1024, 768);
        let rendering_context = new_rendering_context(size)?;

        let state = Rc::new(PageState::new(
            self.ctx.clone(),
            url.clone(),
            self.content.clone(),
            self.blocker.clone(),
            self.token.clone(),
        ));
        let webview = WebViewBuilder::new(&self.servo, rendering_context.clone())
            .url(url)
            .user_content_manager(self.content.clone())
            .delegate(state.clone())
            .build();
        webview.show();
        webview.set_focused(true);
        Some(WebTab::new(webview, rendering_context, state, size))
    }
}

/// Erstellt einen Software-Renderkontext für eine neue Web-Ansicht.
fn new_rendering_context(size: PhysicalSize<u32>) -> Option<Rc<SoftwareRenderingContext>> {
    match SoftwareRenderingContext::new(size) {
        Ok(rc) => {
            let _ = rc.make_current();
            Some(Rc::new(rc))
        }
        Err(err) => {
            eprintln!("Rusty: Renderkontext konnte nicht erstellt werden: {err:?}");
            None
        }
    }
}

/// Ein Steuerelement, das die Seite gerade zeigen möchte: Dialog,
/// Auswahlliste, Farbwähler oder Kontextmenü.
pub enum PageControl {
    Dialog {
        dialog: SimpleDialog,
        /// Eingabe bei `prompt()`.
        value: String,
        /// Fokus aufs Eingabefeld erst im ersten Bild setzen.
        focused: bool,
    },
    Select {
        select: SelectElement,
        /// Auswahl im Popup; erst „Fertig“ gibt sie an die Seite.
        chosen: Vec<usize>,
    },
    Color {
        picker: ColorPicker,
        /// Farbe vor dem Öffnen; Abbrechen stellt sie wieder her.
        original: Option<RgbColor>,
    },
    Menu(ContextMenu),
    File {
        picker: FilePicker,
        state: crate::filepicker::FilePickerState,
    },
}

/// Zustand einer Seite, den Servo über den Delegate meldet.
pub struct PageState {
    ctx: egui::Context,
    /// Skripte für jede Seite; neue Fenster bekommen dieselben.
    content: Rc<UserContentManager>,
    pub title: RefCell<Option<String>>,
    pub url: RefCell<Url>,
    pub loading: Cell<bool>,
    pub can_go_back: Cell<bool>,
    pub can_go_forward: Cell<bool>,
    frame_ready: Cell<bool>,
    /// Die Seite hat sich mit `window.close()` geschlossen.
    pub closed: Cell<bool>,
    /// Zählt neu beginnende Ladevorgänge (neues Dokument, auch Neuladen).
    pub generation: Cell<u64>,
    /// Offenes Steuerelement der Seite und seine Kennung.
    control: RefCell<Option<(EmbedderControlId, PageControl)>>,
    /// Tooltip (`title`-Attribut) unter der Maus.
    tooltip: RefCell<Option<(EmbedderControlId, String)>>,
    /// Mauszeiger, den die Seite gerade wünscht.
    cursor: Cell<egui::CursorIcon>,
    /// Statustext der Seite, meist die Adresse des Links unter der Maus.
    pub status: RefCell<Option<String>>,
    /// Von der Seite geöffnete Tabs (`window.open`, `target=_blank`),
    /// die die App noch übernehmen muss.
    new_tabs: RefCell<Vec<WebTab>>,
    /// Downloads, die die Seite oder das Kontextmenü angestoßen hat.
    downloads: RefCell<Vec<DownloadRequest>>,
    blocker: SharedBlocker,
    token: Rc<str>,
    /// Eindeutige Nummer der Web-Ansicht (für Downloads, die in ihren Tab
    /// zurück sollen).
    pub id: u64,
    /// Zeitpunkt der letzten echten Eingabe (Klick, Enter, Leertaste), die
    /// Rusty an die Seite weitergereicht hat. Nur sie erlaubt einen
    /// Download ohne Rückfrage, und nur einen.
    activation: Cell<Option<std::time::Instant>>,
    /// Blockierte Anfragen des aktuellen Dokuments, je Host.
    pub blocked: RefCell<BTreeMap<String, u32>>,
    /// Wünsche aus dem Kontextmenü, die die App erledigt.
    pub requests: RefCell<Vec<PageRequest>>,
}

pub type SharedBlocker = Rc<RefCell<crate::blocker::Blocker>>;

static NEXT_PAGE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// So lange nach einer echten Eingabe gilt eine Navigation als ihre Folge.
const ACTIVATION_WINDOW: std::time::Duration = std::time::Duration::from_secs(1);

/// Ein Download, den die App starten soll.
pub struct DownloadRequest {
    pub url: Url,
    /// Name aus dem `download`-Attribut.
    pub name: Option<String>,
    pub origin: crate::downloads::Origin,
    /// Nur wegen der Endung in der Adresse ein Download.
    pub by_extension: bool,
    /// Auslösende Web-Ansicht und ihre Adresse zu dem Zeitpunkt.
    pub source: Option<(u64, Url)>,
}

/// Erkennt die Umleitung des Download-Skripts. Ohne passendes Token
/// (die Seite hat die Adresse selbst gebaut) gibt es `None`.
fn download_redirect(url: &Url, token: &str) -> Option<DownloadRequest> {
    if url.host_str() != Some(DOWNLOAD_HOST) {
        return None;
    }
    let (mut target, mut name, mut named, mut ok) = (None, None, false, false);
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "t" => ok = !token.is_empty() && value == token,
            "u" => target = Url::parse(&value).ok(),
            "n" if !value.trim().is_empty() => name = Some(value.into_owned()),
            "d" => named = value == "1",
            _ => {}
        }
    }
    let url = target.filter(|t| matches!(t.scheme(), "http" | "https" | "data"))?;
    ok.then_some(DownloadRequest {
        url,
        name,
        origin: crate::downloads::Origin::Click,
        by_extension: !named,
        source: None,
    })
}

impl PageState {
    fn new(
        ctx: egui::Context,
        url: Url,
        content: Rc<UserContentManager>,
        blocker: SharedBlocker,
        token: Rc<str>,
    ) -> Self {
        Self {
            ctx,
            content,
            blocker,
            token,
            id: NEXT_PAGE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            activation: Cell::new(None),
            blocked: RefCell::new(BTreeMap::new()),
            requests: RefCell::new(Vec::new()),
            title: RefCell::new(None),
            url: RefCell::new(url),
            loading: Cell::new(true),
            can_go_back: Cell::new(false),
            can_go_forward: Cell::new(false),
            frame_ready: Cell::new(false),
            generation: Cell::new(0),
            closed: Cell::new(false),
            control: RefCell::new(None),
            tooltip: RefCell::new(None),
            cursor: Cell::new(egui::CursorIcon::Default),
            status: RefCell::new(None),
            new_tabs: RefCell::new(Vec::new()),
            downloads: RefCell::new(Vec::new()),
        }
    }
}

impl PageState {
    /// Verbraucht die letzte echte Eingabe, wenn sie frisch genug ist.
    fn take_activation(&self) -> bool {
        let fresh = self
            .activation
            .get()
            .is_some_and(|t| t.elapsed() < ACTIVATION_WINDOW);
        self.activation.set(None);
        fresh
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
        if matches!(status, LoadStatus::Started) {
            self.generation.set(self.generation.get() + 1);
            self.blocked.borrow_mut().clear();
            // Ein Klick gilt nur für die Seite, auf der er geschah.
            self.activation.set(None);
        }
        self.ctx.request_repaint();
    }

    fn notify_history_changed(&self, _webview: WebView, entries: Vec<Url>, current: usize) {
        self.can_go_back.set(current > 0);
        self.can_go_forward.set(current + 1 < entries.len());
        self.ctx.request_repaint();
    }

    fn load_web_resource(&self, _webview: WebView, load: WebResourceLoad) {
        // Die Seite selbst lädt immer; geprüft werden nur ihre Teile.
        if load.request.is_for_main_frame {
            return;
        }
        let Some(host) = load.request.url.host_str().map(str::to_owned) else {
            return;
        };
        let site = self.url.borrow().host_str().map(str::to_owned);
        let Some(rule) = self.blocker.borrow().should_block(&host, site.as_deref()) else {
            return;
        };
        {
            let mut blocked = self.blocked.borrow_mut();
            // Je Regel gezählt und begrenzt: zufällige Subdomains blähen
            // die Liste nicht auf.
            if blocked.len() < 200 || blocked.contains_key(&rule) {
                *blocked.entry(rule).or_insert(0) += 1;
            }
        }
        let url = load.request.url.as_url().clone();
        load.intercept(WebResourceResponse::new(url)).cancel();
        self.ctx.request_repaint();
    }

    fn request_navigation(&self, _webview: WebView, request: NavigationRequest) {
        let download = if request.url.host_str() == Some(DOWNLOAD_HOST) {
            // Unser Kunsthost wird nie geladen; ohne Token ignoriert.
            download_redirect(&request.url, &self.token)
        } else if crate::downloads::looks_like_download(&request.url) {
            Some(DownloadRequest {
                url: request.url.clone(),
                name: None,
                origin: crate::downloads::Origin::Page,
                by_extension: true,
                source: None,
            })
        } else {
            request.allow();
            return;
        };
        request.deny();
        let Some(mut download) = download else {
            return;
        };
        // Das Token beweist nichts: Seiten können Nutzerskripte in Servo
        // 0.9 belauschen. Ohne Rückfrage lädt nur, was direkt auf eine
        // echte Eingabe folgt, und je Eingabe nur ein Download.
        download.origin = if self.take_activation() {
            crate::downloads::Origin::Click
        } else {
            crate::downloads::Origin::Page
        };
        download.source = Some((self.id, self.url.borrow().clone()));
        self.downloads.borrow_mut().push(download);
        self.ctx.request_repaint();
    }

    fn notify_closed(&self, _webview: WebView) {
        // `window.close()`: die App entfernt den Tab im nächsten Bild.
        self.closed.set(true);
        self.ctx.request_repaint();
    }

    fn notify_status_text_changed(&self, _webview: WebView, status: Option<String>) {
        *self.status.borrow_mut() = status.filter(|s| !s.trim().is_empty());
        self.ctx.request_repaint();
    }

    fn notify_cursor_changed(&self, _webview: WebView, cursor: Cursor) {
        self.cursor.set(convert_cursor(cursor));
        self.ctx.request_repaint();
    }

    fn show_embedder_control(&self, _webview: WebView, control: EmbedderControl) {
        let id = control.id();
        let control = match control {
            EmbedderControl::SimpleDialog(dialog) => {
                let value = match &dialog {
                    SimpleDialog::Prompt(p) => p.current_value().to_owned(),
                    _ => String::new(),
                };
                PageControl::Dialog {
                    dialog,
                    value,
                    focused: false,
                }
            }
            EmbedderControl::SelectElement(select) => PageControl::Select {
                chosen: select.selected_options(),
                select,
            },
            EmbedderControl::ColorPicker(picker) => PageControl::Color {
                original: picker.current_color(),
                picker,
            },
            EmbedderControl::ContextMenu(menu) => PageControl::Menu(menu),
            EmbedderControl::FilePicker(picker) => {
                let accept: Vec<String> = picker
                    .filter_patterns()
                    .iter()
                    .map(|p| p.0.clone())
                    .collect();
                let state = crate::filepicker::FilePickerState::new(
                    picker.current_paths(),
                    &accept,
                    picker.allow_select_multiple(),
                    picker.select_directory(),
                );
                PageControl::File { picker, state }
            }
            EmbedderControl::Tooltip(tooltip) => {
                *self.tooltip.borrow_mut() = Some((id, tooltip.text));
                self.ctx.request_repaint();
                return;
            }
            // Eingabemethoden braucht Rusty nicht: Tasten gehen direkt an
            // die Seite.
            _ => return,
        };
        // Ein neues Steuerelement ersetzt ein altes; das alte antwortet
        // beim Verwerfen mit seinem Standardwert.
        *self.control.borrow_mut() = Some((id, control));
        self.ctx.request_repaint();
    }

    fn hide_embedder_control(&self, _webview: WebView, id: EmbedderControlId) {
        let mut control = self.control.borrow_mut();
        if control.as_ref().is_some_and(|(c, _)| *c == id) {
            *control = None;
        }
        let mut tooltip = self.tooltip.borrow_mut();
        if tooltip.as_ref().is_some_and(|(t, _)| *t == id) {
            *tooltip = None;
        }
        self.ctx.request_repaint();
    }

    fn request_create_new(&self, _parent: WebView, request: CreateNewWebViewRequest) {
        let size = PhysicalSize::new(1024, 768);
        let Some(rendering_context) = new_rendering_context(size) else {
            return;
        };
        let blank = Url::parse("about:blank").expect("feste Adresse");
        let state = Rc::new(PageState::new(
            self.ctx.clone(),
            blank,
            self.content.clone(),
            self.blocker.clone(),
            self.token.clone(),
        ));
        let webview = request
            .builder(rendering_context.clone())
            .user_content_manager(self.content.clone())
            .delegate(state.clone())
            .build();
        self.new_tabs
            .borrow_mut()
            .push(WebTab::new(webview, rendering_context, state, size));
        self.ctx.request_repaint();
    }
}

/// Bildet Servos Mauszeiger auf egui ab.
fn convert_cursor(cursor: Cursor) -> egui::CursorIcon {
    use egui::CursorIcon as C;
    match cursor {
        Cursor::None => C::None,
        Cursor::Default => C::Default,
        Cursor::Pointer => C::PointingHand,
        Cursor::ContextMenu => C::ContextMenu,
        Cursor::Help => C::Help,
        Cursor::Progress => C::Progress,
        Cursor::Wait => C::Wait,
        Cursor::Cell => C::Cell,
        Cursor::Crosshair => C::Crosshair,
        Cursor::Text => C::Text,
        Cursor::VerticalText => C::VerticalText,
        Cursor::Alias => C::Alias,
        Cursor::Copy => C::Copy,
        Cursor::Move => C::Move,
        Cursor::NoDrop => C::NoDrop,
        Cursor::NotAllowed => C::NotAllowed,
        Cursor::Grab => C::Grab,
        Cursor::Grabbing => C::Grabbing,
        Cursor::EResize => C::ResizeEast,
        Cursor::NResize => C::ResizeNorth,
        Cursor::NeResize => C::ResizeNorthEast,
        Cursor::NwResize => C::ResizeNorthWest,
        Cursor::SResize => C::ResizeSouth,
        Cursor::SeResize => C::ResizeSouthEast,
        Cursor::SwResize => C::ResizeSouthWest,
        Cursor::WResize => C::ResizeWest,
        Cursor::EwResize => C::ResizeHorizontal,
        Cursor::NsResize => C::ResizeVertical,
        Cursor::NeswResize => C::ResizeNeSw,
        Cursor::NwseResize => C::ResizeNwSe,
        Cursor::ColResize => C::ResizeColumn,
        Cursor::RowResize => C::ResizeRow,
        Cursor::AllScroll => C::AllScroll,
        Cursor::ZoomIn => C::ZoomIn,
        Cursor::ZoomOut => C::ZoomOut,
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
    /// Fläche der Seite im letzten Bild, für Popups an Elementen.
    page_rect: egui::Rect,
    /// Host, für den der Seitenzoom zuletzt gesetzt wurde.
    pub(crate) zoom_host: Option<String>,
    /// Maustasten, deren Drücken an die Seite ging (Bits je Taste).
    pressed: Cell<u8>,
    /// Wo und auf welcher Seite (Generation) die Maustaste gedrückt wurde.
    /// Ein Ziehen (Text markieren) oder ein Seitenwechsel bis zum
    /// Loslassen zählt nicht als Klick für Downloads.
    press_pos: Cell<Option<(egui::Pos2, u64)>>,
    /// Darf die Seite Tastatureingaben bekommen? In der geteilten Ansicht
    /// nur die aktive Hälfte.
    pub keyboard: bool,
    /// Wert von `keyboard` im letzten Bild: Wird eine Hälfte aktiv, holt
    /// sie sich den Fokus.
    keyboard_before: bool,
}

impl WebTab {
    fn new(
        webview: WebView,
        rendering_context: Rc<SoftwareRenderingContext>,
        state: Rc<PageState>,
        size: PhysicalSize<u32>,
    ) -> Self {
        Self {
            webview,
            rendering_context,
            state,
            texture: None,
            size,
            recorded: None,
            seen: None,
            find: None,
            reader: None,
            page_rect: egui::Rect::NOTHING,
            zoom_host: None,
            pressed: Cell::new(0),
            press_pos: Cell::new(None),
            keyboard: true,
            keyboard_before: true,
        }
    }

    /// Tabs, die die Seite seit dem letzten Aufruf geöffnet hat.
    pub fn take_new_tabs(&self) -> Vec<WebTab> {
        std::mem::take(&mut *self.state.new_tabs.borrow_mut())
    }

    /// Eindeutige Nummer dieser Web-Ansicht.
    pub fn id(&self) -> u64 {
        self.state.id
    }

    /// Downloads, die die Seite angestoßen hat.
    pub fn take_downloads(&self) -> Vec<DownloadRequest> {
        std::mem::take(&mut *self.state.downloads.borrow_mut())
    }

    pub fn take_requests(&self) -> Vec<PageRequest> {
        std::mem::take(&mut *self.state.requests.borrow_mut())
    }
}

/// Was die Seite über ihr Kontextmenü von der App möchte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageRequest {
    Screenshot,
    CopyAddress,
    ReadLater,
}

type ArticleSlot = Rc<RefCell<Option<Result<crate::reader::Article, String>>>>;

/// Zustand der Leseansicht.
pub struct ReaderState {
    /// Adresse und Dokument, für die sie geöffnet wurde; eine andere Seite
    /// oder ein Neuladen schließt sie.
    url: Url,
    generation: u64,
    article: ArticleSlot,
    /// Schriftgröße für Fließtext in Punkten.
    size: f32,
}

/// Zustand der Seitensuche.
pub struct FindBar {
    pub query: String,
    /// Zuletzt an die Seite geschickte Anfrage und für welches Dokument.
    sent: String,
    generation: u64,
    /// Antwort der Seite: (aktueller Treffer, Anzahl).
    result: Rc<Cell<Option<(u32, u32)>>>,
    focus: bool,
}

impl FindBar {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            sent: String::new(),
            generation: 0,
            result: Rc::new(Cell::new(None)),
            focus: true,
        }
    }
}

/// Sucht `q` auf der Seite, markiert alle Treffer und springt zum nächsten
/// (`dir` 1), vorigen (-1) oder ersten (0). Gibt „aktuell/Anzahl“ zurück.
/// Servo hat keine eigene Seitensuche, daher als Skript in der Seite.
const FIND_SCRIPT: &str = r##"(function (q, dir, fresh) {
  // Nur Markierungen und Position merken, nie den Suchbegriff: Skripte der
  // Seite sehen denselben `window`.
  let S = window.__rustyFind;
  if (!S) {
    S = { marks: [], idx: -1 };
    Object.defineProperty(window, "__rustyFind", { value: S, enumerable: false });
  }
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
  if (fresh) {
    clear();
    if (q && document.body) {
      // Unicode-RegExp: Fundstellen gelten im Originaltext, auch wenn
      // Klein-/Großschreibung die Länge ändert (z. B. "İ").
      const re = new RegExp(q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "giu");
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
        acceptNode(n) {
          const p = n.parentElement;
          if (!p || /^(SCRIPT|STYLE|NOSCRIPT|TEXTAREA)$/.test(p.tagName)) return NodeFilter.FILTER_REJECT;
          re.lastIndex = 0;
          return re.test(n.nodeValue) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        }
      });
      const nodes = [];
      while (walker.nextNode()) nodes.push(walker.currentNode);
      outer: for (const n of nodes) {
        let node = n;
        while (node) {
          re.lastIndex = 0;
          const found = re.exec(node.nodeValue);
          if (!found || found[0].length === 0) break;
          const hit = node.splitText(found.index);
          node = hit.splitText(found[0].length);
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
    fn run_find(&self, query: &str, dir: i32, fresh: bool) {
        let Some(find) = &self.find else { return };
        let script = format!(
            "{FIND_SCRIPT}({}, {dir}, {fresh})",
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
            generation: self.state.generation.get(),
            article,
            size: 17.0,
        });
    }

    /// Zeichnet die Leseansicht. Gibt eine angeklickte Adresse zurück.
    fn reader_ui(&mut self, ui: &mut egui::Ui) -> Option<String> {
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
            self.run_find("", 0, true);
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
        let generation = self.state.generation.get();
        if find.query != find.sent || find.generation != generation {
            // Beim Tippen oder in einem neuen Dokument neu suchen und zum
            // ersten Treffer springen.
            find.sent = find.query.clone();
            find.generation = generation;
            find.result.set(None);
            let query = find.query.clone();
            self.run_find(&query, 0, true);
        } else if let Some(dir) = step {
            let query = find.query.clone();
            self.run_find(&query, dir, false);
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

    /// Aktueller Seitenzoom, 1.0 = 100 %.
    pub fn page_zoom(&self) -> f32 {
        self.webview.page_zoom()
    }

    pub fn set_page_zoom(&self, zoom: f32) {
        self.webview.set_page_zoom(zoom);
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

    /// Sichtbar, aber ohne Tastaturfokus (zweite Hälfte der geteilten
    /// Ansicht).
    /// Der sichtbare Teil der Seite in voller Auflösung.
    pub fn snapshot(&self) -> Option<image::RgbaImage> {
        let _ = self.rendering_context.make_current();
        let size = self.rendering_context.size();
        let source =
            DeviceIntRect::from_size(euclid::Size2D::new(size.width as i32, size.height as i32));
        let image = self.rendering_context.read_to_image(source)?;
        image::RgbaImage::from_raw(image.width(), image.height(), image.into_raw())
    }

    pub fn set_shown(&self) {
        self.webview.show();
        self.webview.set_focused(false);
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
        if self
            .reader
            .as_ref()
            .is_some_and(|r| r.url != self.url() || r.generation != self.state.generation.get())
        {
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

        self.page_rect = rect;
        let blocked = self.state.control.borrow().is_some();
        if !blocked && (response.clicked() || response.drag_started()) {
            response.request_focus();
        }
        // Per Tastatur zur aktiven Hälfte geworden: Fokus mitnehmen.
        if self.keyboard && !self.keyboard_before {
            response.request_focus();
        }
        if !self.keyboard && response.has_focus() {
            response.surrender_focus();
        }
        self.keyboard_before = self.keyboard;
        // Solange ein Dialog oder Menü offen ist, bekommt die Seite keine
        // Eingaben; nur losgelassene Tasten, damit nichts „hängen“ bleibt.
        self.forward_input(ui, &response, rect, ppp, blocked);
        if blocked {
            self.controls_ui(ui, rect, ppp);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(self.state.cursor.get());
            let tooltip = self.state.tooltip.borrow().as_ref().map(|(_, t)| t.clone());
            if let Some(text) = tooltip {
                response.on_hover_text(text);
            }
        }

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

    fn forward_input(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: egui::Rect,
        ppp: f32,
        blocked: bool,
    ) {
        let to_point = |pos: egui::Pos2| {
            let local = (pos - rect.min) * ppp;
            WebViewPoint::Device(DevicePoint::new(local.x, local.y))
        };
        let focused = response.has_focus() && self.keyboard;
        let hovered = response.hovered() || response.contains_pointer();
        // Liegt an der Stelle ein Popup (Download-Liste, Blocker, Menü),
        // gehört der Klick dorthin und nicht zur Seite darunter.
        let layer = ui.layer_id();
        let on_page = |pos: egui::Pos2| {
            rect.contains(pos) && ui.ctx().layer_id_at(pos).is_none_or(|l| l == layer)
        };

        let events = ui.input(|i| i.events.clone());
        for event in events {
            // Bei offenem Dialog oder Menü nur das Loslassen von Tasten
            // weitergeben, deren Drücken die Seite auch bekommen hat.
            if blocked
                && !matches!(
                    event,
                    egui::Event::PointerButton { button, pressed: false, .. }
                        if self.pressed.get() & button_bit(button) != 0
                )
            {
                continue;
            }
            // Einmal zu weit gezogen, bleibt es ein Ziehen, auch wenn der
            // Zeiger zurückkehrt.
            if let egui::Event::PointerMoved(pos) = event
                && self
                    .press_pos
                    .get()
                    .is_some_and(|(p, _)| p.distance(pos) > CLICK_SLOP)
            {
                self.press_pos.set(None);
            }
            match event {
                egui::Event::PointerMoved(pos) if on_page(pos) => {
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
                } if on_page(pos) || (!pressed && self.pressed.get() & button_bit(button) != 0) => {
                    // Loslassen immer weitergeben, auch außerhalb der Seite,
                    // sonst bleibt z. B. eine Textauswahl "hängen".
                    let bit = button_bit(button);
                    let button = match button {
                        egui::PointerButton::Primary => MouseButton::Primary,
                        egui::PointerButton::Secondary => MouseButton::Secondary,
                        egui::PointerButton::Middle => MouseButton::Auxiliary,
                        egui::PointerButton::Extra1 => MouseButton::Back,
                        egui::PointerButton::Extra2 => MouseButton::Forward,
                    };
                    let action = if pressed {
                        self.pressed.set(self.pressed.get() | bit);
                        self.press_pos.set(Some((pos, self.state.generation.get())));
                        MouseButtonAction::Down
                    } else {
                        // Ein Klick, dessen Drücken die Seite auch bekam, auf
                        // der Seite losgelassen und ohne zu ziehen.
                        let generation = self.state.generation.get();
                        let still = self
                            .press_pos
                            .get()
                            .is_some_and(|(p, g)| g == generation && p.distance(pos) <= CLICK_SLOP);
                        self.press_pos.set(None);
                        if self.pressed.get() & bit != 0
                            && on_page(pos)
                            && still
                            && matches!(button, MouseButton::Primary | MouseButton::Auxiliary)
                        {
                            self.state.activation.set(Some(std::time::Instant::now()));
                        }
                        self.pressed.set(self.pressed.get() & !bit);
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
                        if pressed && named == NamedKey::Enter {
                            self.state.activation.set(Some(std::time::Instant::now()));
                        }
                        self.send_key(state, Key::Named(named));
                    }
                }
                _ => {}
            }
        }
    }

    /// Zeichnet das offene Steuerelement der Seite (Dialog, Auswahlliste,
    /// Farbwähler, Kontextmenü) und gibt die Antwort an Servo zurück.
    fn controls_ui(&mut self, ui: &mut egui::Ui, rect: egui::Rect, ppp: f32) {
        let Some((id, mut control)) = self.state.control.borrow_mut().take() else {
            return;
        };
        let ctx = ui.ctx().clone();
        // Position eines Elements (Gerätepixel der Seite) in egui-Punkten.
        let to_rect = |r: DeviceIntRect| {
            egui::Rect::from_min_max(
                rect.min + egui::vec2(r.min.x as f32, r.min.y as f32) / ppp,
                rect.min + egui::vec2(r.max.x as f32, r.max.y as f32) / ppp,
            )
        };
        // Escape und Enter nur für die aktive Hälfte, sonst beantworten
        // sie in der geteilten Ansicht beide Dialoge.
        let keyboard = self.keyboard;
        let escape = keyboard && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let area_id = ui.scope_id().with(("page-control", format!("{id:?}")));
        let next = match &mut control {
            PageControl::Dialog {
                dialog,
                value,
                focused,
            } => {
                let host = self.url().host_str().unwrap_or("Diese Seite").to_owned();
                // Nur die aktive Hälfte holt sich den Fokus für das
                // Eingabefeld eines prompt().
                let mut focus_done = *focused || !keyboard;
                let answer = dialog_ui(&ctx, area_id, rect, &host, dialog, value, &mut focus_done);
                if keyboard {
                    *focused = focus_done;
                }
                match answer {
                    Some(true) => Next::Confirm,
                    Some(false) => Next::Close,
                    None if escape => Next::Close,
                    None if keyboard && enter_confirms(&ctx, dialog) => Next::Confirm,
                    None => Next::Keep,
                }
            }
            PageControl::Select { select, chosen } => {
                let anchor = to_rect(select.position());
                select_ui(&ctx, area_id, anchor, select, chosen).or_escape(escape)
            }
            PageControl::Color { picker, .. } => {
                let anchor = to_rect(picker.position());
                color_ui(&ctx, area_id, anchor, picker).or_escape(escape)
            }
            PageControl::File { state, .. } => {
                let host = self.url().host_str().unwrap_or("diese Seite").to_owned();
                match state.ui(&ctx, area_id, rect, &host, keyboard) {
                    crate::filepicker::PickerOutcome::Open => Next::Keep,
                    crate::filepicker::PickerOutcome::Cancel => Next::Close,
                    crate::filepicker::PickerOutcome::Chosen(paths) => Next::Files(paths),
                }
            }
            PageControl::Menu(menu) => {
                let at = to_rect(menu.position()).min;
                match menu_ui(&ctx, area_id, at, menu) {
                    (Some(MenuChoice::Action(action)), _) => Next::Action(action),
                    (Some(MenuChoice::Reader), _) => Next::Reader,
                    (Some(MenuChoice::Download(url)), _) => Next::Download(url),
                    (Some(MenuChoice::Request(r)), _) => Next::Request(r),
                    (None, area) if escape || clicked_elsewhere(&ctx, area) => Next::Close,
                    (None, _) => Next::Keep,
                }
            }
        };
        match (next, control) {
            (Next::Keep, control) => *self.state.control.borrow_mut() = Some((id, control)),
            (Next::Confirm, PageControl::Dialog { dialog, value, .. }) => {
                if let SimpleDialog::Prompt(mut prompt) = dialog {
                    prompt.set_current_value(&value);
                    prompt.confirm();
                } else {
                    dialog.confirm();
                }
            }
            (Next::Confirm, PageControl::Select { mut select, chosen }) => {
                select.select(chosen);
                select.submit();
            }
            (Next::Confirm, PageControl::Color { picker, .. }) => picker.submit(),
            (
                Next::Close,
                PageControl::Color {
                    mut picker,
                    original,
                },
            ) => {
                picker.select(original);
                picker.submit();
            }
            (Next::Close, PageControl::Dialog { dialog, .. }) => dialog.dismiss(),
            (Next::Close, PageControl::Menu(menu)) => menu.dismiss(),
            (Next::Close, PageControl::File { picker, .. }) => picker.dismiss(),
            (Next::Files(paths), PageControl::File { mut picker, .. }) => {
                picker.select(&paths);
                picker.submit();
            }
            (Next::Action(action), PageControl::Menu(menu)) => menu.select(action),
            (Next::Download(url), PageControl::Menu(menu)) => {
                menu.dismiss();
                self.state.downloads.borrow_mut().push(DownloadRequest {
                    url,
                    name: None,
                    origin: crate::downloads::Origin::User,
                    by_extension: false,
                    source: None,
                });
            }
            (Next::Request(request), PageControl::Menu(menu)) => {
                menu.dismiss();
                self.state.requests.borrow_mut().push(request);
            }
            (Next::Reader, PageControl::Menu(menu)) => {
                menu.dismiss();
                self.toggle_reader();
            }
            // Verworfen antworten Auswahlliste und Farbwähler mit dem
            // unveränderten Wert.
            (_, other) => drop(other),
        }
    }

    fn send_key(&self, state: KeyState, key: Key) {
        self.webview
            .notify_input_event(InputEvent::Keyboard(KeyboardEvent::from_state_and_key(
                state, key,
            )));
    }
}

/// Was nach einem Bild mit offenem Steuerelement passiert.
enum Next {
    Keep,
    Confirm,
    Close,
    Action(ContextMenuAction),
    Reader,
    Files(Vec<std::path::PathBuf>),
    Download(Url),
    Request(PageRequest),
}

/// Zustand eines Popups (Auswahlliste, Farbwähler) nach einem Bild.
enum Popup {
    Open,
    Done,
    Cancel,
}

impl Popup {
    fn or_escape(self, escape: bool) -> Next {
        match self {
            Popup::Open if escape => Next::Close,
            Popup::Open => Next::Keep,
            Popup::Done => Next::Confirm,
            Popup::Cancel => Next::Close,
        }
    }
}

/// Auswahl im Kontextmenü.
enum MenuChoice {
    Action(ContextMenuAction),
    Reader,
    Download(Url),
    Request(PageRequest),
}

/// Rahmen für Popups über der Seite, wie die Vorschläge der Adressleiste.
pub(crate) fn popup_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::chrome())
        .stroke(egui::Stroke::new(1.0, theme::hairline()))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(5.0)
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: egui::Color32::from_black_alpha(90),
        })
}

/// Wurde in diesem Bild außerhalb des Popups mit der Fläche `area` geklickt?
pub(crate) fn clicked_elsewhere(ctx: &egui::Context, area: egui::Rect) -> bool {
    let Some(pos) = ctx.input(|i| {
        i.pointer
            .any_pressed()
            .then(|| i.pointer.interact_pos())
            .flatten()
    }) else {
        return false;
    };
    !area.contains(pos)
}

/// Ein Eintrag in Menü oder Liste: ganze Breite, Hervorhebung beim Überfahren.
fn popup_row(ui: &mut egui::Ui, label: &str, enabled: bool, checked: bool) -> bool {
    let height = 24.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(5), theme::rust());
    }
    let color = if !enabled {
        theme::text_dim().gamma_multiply(0.6)
    } else if response.hovered() {
        egui::Color32::WHITE
    } else {
        theme::text()
    };
    if checked {
        ui.painter().text(
            rect.left_center() + egui::vec2(6.0, 0.0),
            egui::Align2::LEFT_CENTER,
            egui_phosphor::regular::CHECK,
            egui::FontId::proportional(12.0),
            color,
        );
    }
    ui.painter().text(
        rect.left_center() + egui::vec2(24.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        color,
    );
    response.clicked()
}

/// `alert()`, `confirm()` und `prompt()` als Sheet oben über der Seite.
/// Gibt `Some(true)` für OK, `Some(false)` für Abbrechen zurück.
fn dialog_ui(
    ctx: &egui::Context,
    id: egui::Id,
    page: egui::Rect,
    host: &str,
    dialog: &SimpleDialog,
    value: &mut String,
    focused: &mut bool,
) -> Option<bool> {
    // Seite abdunkeln: der Dialog gehört zu ihr, nicht zum Browser.
    ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, id.with("dim")))
        .rect_filled(page, 0.0, egui::Color32::from_black_alpha(70));
    let width = 400.0_f32.min(page.width() - 24.0);
    let mut answer = None;
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(page.center().x - width / 2.0, page.top() + 8.0))
        .show(ctx, |ui| {
            popup_frame().inner_margin(16.0).show(ui, |ui| {
                ui.set_width(width - 32.0);
                ui.label(
                    egui::RichText::new(format!("{host} meldet:"))
                        .size(11.5)
                        .color(theme::text_dim()),
                );
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(dialog.message()).size(13.5))
                    });
                if matches!(dialog, SimpleDialog::Prompt(_)) {
                    ui.add_space(8.0);
                    let field =
                        ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
                    if !*focused {
                        field.request_focus();
                        *focused = true;
                    }
                    // Enter im eigenen Eingabefeld bestätigt.
                    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        answer = Some(true);
                    }
                }
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = ui.add(
                        egui::Button::new(egui::RichText::new("OK").color(egui::Color32::WHITE))
                            .fill(theme::rust())
                            .min_size(egui::vec2(72.0, 26.0)),
                    );
                    if ok.clicked() {
                        answer = Some(true);
                    }
                    if !matches!(dialog, SimpleDialog::Alert(_))
                        && ui
                            .add(egui::Button::new("Abbrechen").min_size(egui::vec2(72.0, 26.0)))
                            .clicked()
                    {
                        answer = Some(false);
                    }
                });
            });
        });
    answer
}

/// Enter bestätigt einen Dialog ohne Textfeld, wenn kein Textfeld (etwa
/// die Adressleiste) die Tastatur hat.
fn enter_confirms(ctx: &egui::Context, dialog: &SimpleDialog) -> bool {
    !matches!(dialog, SimpleDialog::Prompt(_))
        && ctx.memory(|m| m.focused()).is_none()
        && ctx.input(|i| i.key_pressed(egui::Key::Enter))
}

/// Popup-Liste eines `<select>`.
fn select_ui(
    ctx: &egui::Context,
    id: egui::Id,
    anchor: egui::Rect,
    select: &SelectElement,
    chosen: &mut Vec<usize>,
) -> Popup {
    let multiple = select.allow_select_multiple();
    let mut outcome = Popup::Open;
    let mut row = |ui: &mut egui::Ui, option: &servo::SelectElementOption, indent: bool| {
        let label = if indent {
            format!("   {}", option.label)
        } else {
            option.label.clone()
        };
        let checked = chosen.contains(&option.id);
        if popup_row(ui, &label, !option.is_disabled, checked) {
            if multiple {
                if checked {
                    chosen.retain(|c| *c != option.id);
                } else {
                    chosen.push(option.id);
                }
            } else {
                *chosen = vec![option.id];
                outcome = Popup::Done;
            }
        }
    };
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(anchor.left_bottom() + egui::vec2(0.0, 2.0))
        .constrain(true)
        .show(ctx, |ui| {
            popup_frame().show(ui, |ui| {
                ui.set_width(anchor.width().max(180.0));
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for item in select.options() {
                            match item {
                                SelectElementOptionOrOptgroup::Option(option) => {
                                    row(ui, option, false)
                                }
                                SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                                    ui.add_space(2.0);
                                    ui.label(
                                        egui::RichText::new(format!("   {label}"))
                                            .size(11.5)
                                            .strong()
                                            .color(theme::text_dim()),
                                    );
                                    for option in options {
                                        row(ui, option, true);
                                    }
                                }
                            }
                        }
                    });
            });
        });
    if matches!(outcome, Popup::Open) && clicked_elsewhere(ctx, area.response.rect) {
        // Mehrfachauswahl übernimmt beim Klick daneben, einfache bricht ab.
        outcome = if multiple { Popup::Done } else { Popup::Cancel };
    }
    outcome
}

/// Farbwähler eines `<input type=color>`; die Seite sieht die Farbe sofort.
fn color_ui(
    ctx: &egui::Context,
    id: egui::Id,
    anchor: egui::Rect,
    picker: &mut ColorPicker,
) -> Popup {
    let current = picker.current_color().unwrap_or(RgbColor {
        red: 0,
        green: 0,
        blue: 0,
    });
    let mut color = egui::Color32::from_rgb(current.red, current.green, current.blue);
    let mut outcome = Popup::Open;
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(anchor.left_bottom() + egui::vec2(0.0, 2.0))
        .constrain(true)
        .show(ctx, |ui| {
            popup_frame().inner_margin(10.0).show(ui, |ui| {
                ui.set_width(220.0);
                egui::color_picker::color_picker_color32(
                    ui,
                    &mut color,
                    egui::color_picker::Alpha::Opaque,
                );
                ui.add_space(6.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Fertig").color(egui::Color32::WHITE),
                            )
                            .fill(theme::rust()),
                        )
                        .clicked()
                    {
                        outcome = Popup::Done;
                    }
                    if ui.button("Abbrechen").clicked() {
                        outcome = Popup::Cancel;
                    }
                });
            });
        });
    picker.select(Some(RgbColor {
        red: color.r(),
        green: color.g(),
        blue: color.b(),
    }));
    if matches!(outcome, Popup::Open) && clicked_elsewhere(ctx, area.response.rect) {
        outcome = Popup::Done;
    }
    outcome
}

/// Deutsche Beschriftung der Einträge, die Servo ins Kontextmenü legt.
fn menu_label(action: ContextMenuAction) -> &'static str {
    match action {
        ContextMenuAction::GoBack => "Zurück",
        ContextMenuAction::GoForward => "Vorwärts",
        ContextMenuAction::Reload => "Neu laden",
        ContextMenuAction::CopyLink => "Link kopieren",
        ContextMenuAction::OpenLinkInNewWebView => "Link in neuem Tab öffnen",
        ContextMenuAction::CopyImageLink => "Bildadresse kopieren",
        ContextMenuAction::OpenImageInNewView => "Bild in neuem Tab öffnen",
        ContextMenuAction::Cut => "Ausschneiden",
        ContextMenuAction::Copy => "Kopieren",
        ContextMenuAction::Paste => "Einfügen",
        ContextMenuAction::SelectAll => "Alles auswählen",
    }
}

/// Kontextmenü der Seite an der Mausposition.
fn menu_ui(
    ctx: &egui::Context,
    id: egui::Id,
    at: egui::Pos2,
    menu: &ContextMenu,
) -> (Option<MenuChoice>, egui::Rect) {
    let mut choice = None;
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .constrain(true)
        .show(ctx, |ui| {
            popup_frame().show(ui, |ui| {
                ui.set_width(220.0);
                for item in menu.items() {
                    match item {
                        ContextMenuItem::Item {
                            action, enabled, ..
                        } => {
                            if popup_row(ui, menu_label(*action), *enabled, false) {
                                choice = Some(MenuChoice::Action(*action));
                            }
                        }
                        ContextMenuItem::Separator => {
                            ui.add_space(2.0);
                            ui.separator();
                            ui.add_space(2.0);
                        }
                    }
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);
                let info = menu.element_info();
                let savable = |u: &Option<Url>| {
                    u.clone()
                        .filter(|u| matches!(u.scheme(), "http" | "https" | "data"))
                };
                if let Some(link) = savable(&info.link_url)
                    && popup_row(ui, "Link herunterladen", true, false)
                {
                    choice = Some(MenuChoice::Download(link));
                }
                if let Some(image) = savable(&info.image_url)
                    && popup_row(ui, "Bild speichern", true, false)
                {
                    choice = Some(MenuChoice::Download(image));
                }
                if popup_row(ui, "In Leseansicht öffnen", true, false) {
                    choice = Some(MenuChoice::Reader);
                }
                if popup_row(ui, "Bildschirmfoto der Seite", true, false) {
                    choice = Some(MenuChoice::Request(PageRequest::Screenshot));
                }
                if popup_row(ui, "Adresse kopieren", true, false) {
                    choice = Some(MenuChoice::Request(PageRequest::CopyAddress));
                }
                if popup_row(ui, "Später lesen", true, false) {
                    choice = Some(MenuChoice::Request(PageRequest::ReadLater));
                }
            });
        });
    (choice, area.response.rect)
}

/// So weit darf sich die Maus zwischen Drücken und Loslassen bewegen,
/// damit es noch als Klick gilt (Punkte).
const CLICK_SLOP: f32 = 6.0;

/// Ein Bit je Maustaste, für `WebTab::pressed`.
fn button_bit(button: egui::PointerButton) -> u8 {
    1 << (button as u8)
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
    use super::{
        ContextMenuAction, DOWNLOAD_HOST, DOWNLOAD_SCRIPT, Next, Popup, Url, convert_cursor,
        download_redirect, menu_label, parse_address, random_token,
    };

    #[test]
    fn popups_schliessen_mit_escape() {
        assert!(matches!(Popup::Open.or_escape(false), Next::Keep));
        assert!(matches!(Popup::Open.or_escape(true), Next::Close));
        assert!(matches!(Popup::Done.or_escape(true), Next::Confirm));
        assert!(matches!(Popup::Cancel.or_escape(false), Next::Close));
    }

    #[test]
    fn download_umleitung_braucht_token() {
        let target = "https://example.org/a.zip";
        let url = |t: &str, d: &str| {
            Url::parse(&format!(
                "http://{DOWNLOAD_HOST}/?t={t}&u={}&n=x.zip&d={d}",
                url::form_urlencoded::byte_serialize(target.as_bytes()).collect::<String>()
            ))
            .unwrap()
        };
        let ok = download_redirect(&url("geheim", "1"), "geheim").unwrap();
        assert_eq!(ok.url.as_str(), target);
        assert_eq!(ok.name.as_deref(), Some("x.zip"));
        assert_eq!(ok.origin, crate::downloads::Origin::Click);
        assert!(!ok.by_extension);
        assert!(
            download_redirect(&url("geheim", "0"), "geheim")
                .unwrap()
                .by_extension
        );
        assert!(download_redirect(&url("falsch", "1"), "geheim").is_none());
        assert!(download_redirect(&url("", "1"), "").is_none());
        // Das Skript enthält Token und Endungen.
        assert_ne!(random_token(), random_token());
        assert!(DOWNLOAD_SCRIPT.contains("@TOKEN@") && DOWNLOAD_SCRIPT.contains("@EXT@"));
    }

    #[test]
    fn kontextmenue_ist_deutsch_und_zeiger_passen() {
        assert_eq!(
            menu_label(ContextMenuAction::OpenLinkInNewWebView),
            "Link in neuem Tab öffnen"
        );
        assert_eq!(menu_label(ContextMenuAction::Paste), "Einfügen");
        assert_eq!(
            convert_cursor(servo::Cursor::Pointer),
            eframe::egui::CursorIcon::PointingHand
        );
        assert_eq!(
            convert_cursor(servo::Cursor::Text),
            eframe::egui::CursorIcon::Text
        );
    }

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

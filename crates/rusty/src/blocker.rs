//! Tracker-Blocker: Servo meldet jede Anfrage einer Seite über
//! `load_web_resource`. Anfragen an bekannte Tracker- und Werbedomains
//! werden abgebrochen, solange sie nicht zur besuchten Website selbst
//! gehören und die Website nicht ausgenommen ist.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;

use crate::theme;

/// Eingebaute Liste: verbreitete Analyse-, Werbe- und Social-Tracker.
/// Bewusst kurz; wer mehr will, ergänzt `blocklist.txt`.
const BUILTIN: &[&str] = &[
    // Google
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "google-analytics.com",
    "googletagmanager.com",
    "googletagservices.com",
    "adservice.google.com",
    // Meta, X, TikTok, LinkedIn, Pinterest, Snap
    "connect.facebook.net",
    "pixel.facebook.com",
    "ads-twitter.com",
    "analytics.twitter.com",
    "analytics.tiktok.com",
    "px.ads.linkedin.com",
    "snap.licdn.com",
    "ct.pinterest.com",
    "sc-static.net",
    // Microsoft, Yandex, Amazon
    "bat.bing.com",
    "clarity.ms",
    "mc.yandex.ru",
    "amazon-adsystem.com",
    // Werbenetzwerke und Börsen
    "adnxs.com",
    "adsrvr.org",
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "casalemedia.com",
    "smartadserver.com",
    "teads.tv",
    "media.net",
    "33across.com",
    "sharethrough.com",
    "yieldmo.com",
    "adform.net",
    "bidswitch.net",
    "moatads.com",
    "doubleverify.com",
    "adsafeprotected.com",
    // Analyse und Session-Aufzeichnung
    "scorecardresearch.com",
    "quantserve.com",
    "hotjar.com",
    "hotjar.io",
    "mixpanel.com",
    "cdn.segment.com",
    "api.segment.io",
    "chartbeat.com",
    "chartbeat.net",
    "fullstory.com",
    "mouseflow.com",
    "crazyegg.com",
    "luckyorange.com",
    "newrelic.com",
    "nr-data.net",
    "branch.io",
    "app-measurement.com",
    "amplitude.com",
    "heap.io",
    "heapanalytics.com",
    "matomo.cloud",
    "statcounter.com",
    "ioam.de",
    "xiti.com",
    "omtrdc.net",
    "demdex.net",
    "everesttech.net",
    "krxd.net",
    "bluekai.com",
    "exelator.com",
    "rlcdn.com",
    "agkn.com",
    "tapad.com",
];

/// So viele Einträge liest Rusty höchstens aus `blocklist.txt`.
/// Liest eine Blockliste zeilenweise: höchstens [`USER_LIMIT`] Domains,
/// höchstens [`LINE_LIMIT`] Bytes je Zeile im Speicher. Zu lange Zeilen
/// und Zeilen, die kein UTF-8 sind, werden übersprungen.
fn read_list(mut reader: impl std::io::BufRead) -> Vec<String> {
    use std::io::{BufRead, Read};
    let mut out = Vec::new();
    let mut buf = Vec::new();
    while out.len() < USER_LIMIT {
        buf.clear();
        let Ok(n) = (&mut reader)
            .take(LINE_LIMIT as u64)
            .read_until(b'\n', &mut buf)
        else {
            break;
        };
        if n == 0 {
            break;
        }
        if n == LINE_LIMIT && !buf.ends_with(b"\n") {
            // Rest der zu langen Zeile überspringen.
            let mut rest = Vec::new();
            loop {
                rest.clear();
                match (&mut reader)
                    .take(LINE_LIMIT as u64)
                    .read_until(b'\n', &mut rest)
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) if rest.ends_with(b"\n") => break,
                    Ok(_) => {}
                }
            }
            continue;
        }
        if let Ok(line) = std::str::from_utf8(&buf) {
            out.extend(parse_list(line));
        }
    }
    out.truncate(USER_LIMIT);
    out
}

/// Längste Zeile der eigenen Liste, die gelesen wird.
const LINE_LIMIT: usize = 4096;
const USER_LIMIT: usize = 200_000;

pub struct Blocker {
    enabled: bool,
    domains: HashSet<String>,
    /// Websites (Hosts), auf denen nichts blockiert wird.
    allow: HashSet<String>,
}

impl Blocker {
    /// Eingebaute Liste plus `blocklist.txt`, falls vorhanden.
    pub fn new(enabled: bool, allow: &[String]) -> Self {
        let mut domains: HashSet<String> = BUILTIN.iter().map(|d| (*d).to_owned()).collect();
        // Zeilenweise lesen: Die Grenze gilt, bevor die Datei ganz im
        // Speicher liegt.
        if let Some(path) = user_list_path()
            && let Ok(file) = std::fs::File::open(&path)
        {
            domains.extend(read_list(std::io::BufReader::new(file)));
        }
        Self {
            enabled,
            domains,
            allow: allow.iter().map(|h| site_key(h)).collect(),
        }
    }

    #[cfg(test)]
    fn with_domains(domains: &[&str]) -> Self {
        Self {
            enabled: true,
            domains: domains.iter().map(|d| (*d).to_owned()).collect(),
            allow: HashSet::new(),
        }
    }

    pub fn set(&mut self, enabled: bool, allow: &[String]) {
        self.enabled = enabled;
        self.allow = allow.iter().map(|h| site_key(h)).collect();
    }

    /// Ist die Website ausgenommen?
    #[cfg(test)]
    fn allowed_on(&self, site: &str) -> bool {
        self.allow.contains(&site_key(site))
    }

    /// Welche Regel blockiert eine Anfrage an `host`, während `site` offen
    /// ist? `None`: nicht blockieren. Gezählt wird nach Regel, damit
    /// zufällige Subdomains den Zähler nicht aufblähen.
    pub fn should_block(&self, host: &str, site: Option<&str>) -> Option<String> {
        if !self.enabled {
            return None;
        }
        // Für den Listenabgleich zählt der volle Host, auch mit `www.`.
        let host = host_key(host);
        if let Some(site) = site
            && (self.allow.contains(&site_key(site)) || same_site(&host, &host_key(site)))
        {
            return None;
        }
        suffixes(&host)
            .find(|s| self.domains.contains(*s))
            .map(str::to_owned)
    }
}

/// Kleinbuchstaben, ohne abschließenden Punkt und Klammern.
fn host_key(host: &str) -> String {
    host.trim()
        .trim_end_matches('.')
        .trim_matches(['[', ']'])
        .to_ascii_lowercase()
}

/// Schlüssel einer Website für Ausnahmen: wie [`host_key`], ohne `www.`.
/// Einstellungen, Schild und Blocker benutzen alle diese Funktion.
pub fn site_key(host: &str) -> String {
    let h = host_key(host);
    h.strip_prefix("www.").map(str::to_owned).unwrap_or(h)
}

/// `a.b.example.com`, `b.example.com`, `example.com`, `com`.
fn suffixes(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |h| h.split_once('.').map(|(_, rest)| rest))
}

/// Domains, die zu derselben Website gehören, obwohl sie anders heißen:
/// Dort gilt die "fremde" Domain als eigene, sonst gehen die Seiten kaputt.
const RELATED: &[&[&str]] = &[
    &[
        "facebook.com",
        "facebook.net",
        "fbcdn.net",
        "instagram.com",
        "messenger.com",
    ],
    &["snapchat.com", "snap.com", "sc-static.net", "snapkit.com"],
    &["twitter.com", "x.com", "twimg.com", "ads-twitter.com"],
    &["linkedin.com", "licdn.com"],
    &["pinterest.com", "pinimg.com"],
    &["tiktok.com", "tiktokcdn.com"],
    &[
        "microsoft.com",
        "bing.com",
        "clarity.ms",
        "live.com",
        "office.com",
    ],
    &[
        "amazon.com",
        "amazon.de",
        "amazon.co.uk",
        "amazon-adsystem.com",
        "media-amazon.com",
    ],
];

/// Die registrierbare Domain nach der Public Suffix List
/// (`news.bbc.co.uk` → `bbc.co.uk`, `nutzer.github.io` bleibt ganz).
/// IP-Adressen und unbekannte Namen bleiben, wie sie sind.
fn site_of(host: &str) -> &str {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    psl::domain_str(host).unwrap_or(host)
}

/// Gehört `host` zur selben Website wie `site`?
fn same_site(host: &str, site: &str) -> bool {
    let (a, b) = (site_of(host), site_of(site));
    a == b
        || RELATED
            .iter()
            .any(|group| group.contains(&a) && group.contains(&b))
}

/// Liest eine Liste: eine Domain pro Zeile oder Hosts-Format
/// (`0.0.0.0 tracker.example`). `#` und `!` leiten Kommentare ein.
pub fn parse_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split(['#', '!']).next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let first = parts.next().unwrap_or("");
        let domain = if first.parse::<std::net::IpAddr>().is_ok() {
            match parts.next() {
                Some(d) => d,
                None => continue,
            }
        } else {
            first
        };
        let domain = domain
            .trim_start_matches("*.")
            .trim_start_matches('.')
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let valid = domain.contains('.')
            && domain
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
            && !domain.starts_with('-')
            && domain != "localhost"
            && domain.parse::<std::net::IpAddr>().is_err();
        if valid {
            out.push(domain);
        }
    }
    out
}

/// `blocklist.txt` neben den Einstellungen.
pub fn user_list_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("Rusty").join("blocklist.txt"))
}

/// Was der Nutzer im Popover gewählt hat.
pub enum Choice {
    /// Ausnahme für die Website umschalten.
    ToggleAllow,
}

/// Schild in der Symbolleiste mit der Zahl blockierter Anfragen.
pub fn shield_button(ui: &mut egui::Ui, count: usize, active: bool) -> egui::Response {
    let glyph = if active {
        icon::SHIELD_CHECK
    } else {
        icon::SHIELD_SLASH
    };
    let mut text = RichText::new(glyph).size(17.0);
    if active && count > 0 {
        text = text.color(theme::rust());
    }
    let hint = if !active {
        "Tracker-Blocker aus für diese Website".to_owned()
    } else if count == 1 {
        "1 Tracker blockiert".to_owned()
    } else {
        format!("{count} Tracker blockiert")
    };
    let response = ui
        .add(
            egui::Button::new(text)
                .min_size(egui::vec2(30.0, 28.0))
                .frame(false),
        )
        .on_hover_text(hint);
    if active && count > 0 {
        // Kleine Zahl unten rechts am Schild.
        let label = if count > 99 {
            "99+".to_owned()
        } else {
            count.to_string()
        };
        let pos = response.rect.right_bottom() + egui::vec2(-4.0, -3.0);
        let galley = ui.painter().layout_no_wrap(
            label,
            egui::FontId::proportional(9.0),
            egui::Color32::WHITE,
        );
        let rect = egui::Rect::from_min_size(
            pos - galley.size() - egui::vec2(3.0, 0.0),
            galley.size() + egui::vec2(6.0, 0.0),
        );
        ui.painter().rect_filled(rect, 5.0, theme::rust());
        ui.painter().galley(
            rect.min + egui::vec2(3.0, 0.0),
            galley,
            egui::Color32::WHITE,
        );
    }
    response
}

/// Liste der blockierten Hosts unter dem Schild.
pub fn popover(
    ctx: &egui::Context,
    id: egui::Id,
    anchor: egui::Rect,
    site: &str,
    blocked: &BTreeMap<String, u32>,
    enabled: bool,
    allowed: bool,
) -> (Option<Choice>, egui::Rect) {
    let mut choice = None;
    let width = 300.0;
    let at = egui::pos2(anchor.right() - width, anchor.bottom() + 6.0);
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .constrain(true)
        .show(ctx, |ui| {
            crate::web::popup_frame().show(ui, |ui| {
                ui.set_width(width);
                ui.label(RichText::new("Tracker-Blocker").strong());
                ui.label(RichText::new(site).size(11.0).color(theme::text_dim()));
                ui.separator();
                if !enabled {
                    ui.label("Der Blocker ist in den Einstellungen ausgeschaltet.");
                    return;
                }
                let mut allow = allowed;
                if ui
                    .checkbox(&mut allow, "Auf dieser Website nichts blockieren")
                    .on_hover_text("Wird gemerkt; die Seite lädt neu.")
                    .changed()
                {
                    choice = Some(Choice::ToggleAllow);
                }
                ui.add_space(4.0);
                if allowed {
                    return;
                }
                let total: u32 = blocked.values().sum();
                ui.label(match total {
                    0 => "Auf dieser Seite wurde nichts blockiert.".to_owned(),
                    1 => "1 Anfrage blockiert:".to_owned(),
                    n => format!("{n} Anfragen blockiert:"),
                });
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for (host, n) in blocked {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(host).size(12.0)).truncate());
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(n.to_string())
                                                .size(12.0)
                                                .color(theme::text_dim()),
                                        );
                                    },
                                );
                            });
                        }
                    });
                if let Some(path) = user_list_path() {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("Eigene Liste: {}", path.display()))
                            .size(10.0)
                            .color(theme::text_dim()),
                    );
                }
            });
        });
    (choice, area.response.rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_werden_ueber_suffix_erkannt() {
        let b = Blocker::with_domains(&["doubleclick.net", "connect.facebook.net"]);
        let hit = |h: &str| b.should_block(h, Some("example.org"));
        assert_eq!(hit("doubleclick.net").as_deref(), Some("doubleclick.net"));
        // Zufällige Subdomains zählen unter derselben Regel.
        assert_eq!(
            hit("x9z.g.doubleclick.net").as_deref(),
            Some("doubleclick.net")
        );
        assert!(hit("connect.facebook.net").is_some());
        // facebook.net selbst steht nicht auf der Liste.
        assert!(hit("facebook.net").is_none());
        assert!(hit("notdoubleclick.net").is_none());
        assert!(hit("DOUBLECLICK.NET.evil.org").is_none());
        assert!(hit("DoubleClick.NET.").is_some());
        // Regeln mit www. treffen.
        let w = Blocker::with_domains(&["www.tracker.example"]);
        assert!(
            w.should_block("www.tracker.example", Some("example.org"))
                .is_some()
        );
    }

    #[test]
    fn eigene_website_und_ausnahmen() {
        let mut b = Blocker::with_domains(&["facebook.net", "tracker.co.uk", "sc-static.net"]);
        let blocks = |b: &Blocker, h: &str, s: &str| b.should_block(h, Some(s)).is_some();
        // Auf der Website selbst bleibt alles erlaubt.
        assert!(!blocks(&b, "connect.facebook.net", "www.facebook.net"));
        assert!(!blocks(&b, "a.tracker.co.uk", "tracker.co.uk"));
        assert!(blocks(&b, "a.tracker.co.uk", "other.co.uk"));
        // Zusammengehörige Domains großer Seiten.
        assert!(!blocks(&b, "connect.facebook.net", "www.facebook.com"));
        assert!(!blocks(&b, "sc-static.net", "www.snapchat.com"));
        assert!(blocks(&b, "sc-static.net", "example.com"));
        b.set(true, &["www.Example.org.".to_owned()]);
        assert!(b.allowed_on("example.org"));
        assert!(!blocks(&b, "facebook.net", "example.org"));
        assert!(blocks(&b, "facebook.net", "example.com"));
        b.set(false, &[]);
        assert!(!blocks(&b, "facebook.net", "example.com"));
    }

    #[test]
    fn website_ermitteln() {
        assert_eq!(site_of("a.b.example.com"), "example.com");
        assert_eq!(site_of("news.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(site_of("example.com"), "example.com");
        assert_eq!(site_of("127.0.0.1"), "127.0.0.1");
        assert_eq!(site_of("localhost"), "localhost");
        // Öffentliche Suffixe, die keine eigene Website sind.
        assert_eq!(site_of("alice.github.io"), "alice.github.io");
        assert_eq!(site_of("shop.example.com.sg"), "example.com.sg");
        assert!(!same_site("alice.github.io", "bob.github.io"));
        assert_eq!(site_key("WWW.Example.org."), "example.org");
    }

    #[test]
    fn listen_formate() {
        let text = "# Kommentar\n\
                    0.0.0.0 ads.example.com\n\
                    127.0.0.1 Tracker.Example.NET # mit Kommentar\n\
                    *.pixel.example.org\n\
                    ! AdBlock-Kommentar\n\
                    plain.example.de\n\
                    0.0.0.0 localhost\n\
                    0.0.0.0\n\
                    kein_gueltiger_name.com\n\
                    1.2.3.4\n\
                    nodot\n";
        assert_eq!(
            parse_list(text),
            vec![
                "ads.example.com",
                "tracker.example.net",
                "pixel.example.org",
                "plain.example.de"
            ]
        );
    }

    #[test]
    fn eingebaute_liste_ist_gueltig() {
        let joined = BUILTIN.join("\n");
        assert_eq!(parse_list(&joined).len(), BUILTIN.len());
    }

    #[test]
    fn eigene_liste_robust_lesen() {
        let mut data = b"a.example\n".to_vec();
        data.extend(std::iter::repeat_n(b'x', LINE_LIMIT * 3));
        data.extend(b"\nb.example\n\xff\xfe kaputt\nc.example");
        let list = read_list(std::io::Cursor::new(data));
        assert_eq!(list, ["a.example", "b.example", "c.example"]);
    }
}

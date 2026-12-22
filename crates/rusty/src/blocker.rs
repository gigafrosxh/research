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
        if let Some(path) = user_list_path()
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            domains.extend(parse_list(&text).into_iter().take(USER_LIMIT));
        }
        Self {
            enabled,
            domains,
            allow: allow.iter().map(|h| normalize(h)).collect(),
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
        self.allow = allow.iter().map(|h| normalize(h)).collect();
    }

    /// Ist die Website ausgenommen?
    #[cfg(test)]
    fn allowed_on(&self, site: &str) -> bool {
        self.allow.contains(&normalize(site))
    }

    /// Soll eine Anfrage an `host` blockiert werden, während `site` offen
    /// ist?
    pub fn should_block(&self, host: &str, site: Option<&str>) -> bool {
        if !self.enabled {
            return false;
        }
        let host = normalize(host);
        if let Some(site) = site {
            let site = normalize(site);
            if self.allow.contains(&site) || same_site(&host, &site) {
                return false;
            }
        }
        suffixes(&host).any(|s| self.domains.contains(s))
    }
}

/// Kleinbuchstaben, ohne abschließenden Punkt und ohne `www.`.
fn normalize(host: &str) -> String {
    let h = host
        .trim()
        .trim_end_matches('.')
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    h.strip_prefix("www.").map(str::to_owned).unwrap_or(h)
}

/// `a.b.example.com`, `b.example.com`, `example.com`, `com`.
fn suffixes(host: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(host), |h| h.split_once('.').map(|(_, rest)| rest))
}

/// Zweite Ebenen, unter denen Websites eine Ebene tiefer beginnen.
const SECOND_LEVEL: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "com.au", "net.au", "org.au", "co.nz", "co.jp", "ne.jp",
    "or.jp", "com.br", "com.cn", "com.mx", "co.in", "co.za", "com.tr", "co.kr",
];

/// Grob die "registrierbare Domain": die letzten zwei Ebenen, bei
/// bekannten zweiten Ebenen (co.uk …) drei. IP-Adressen bleiben ganz.
fn site_of(host: &str) -> &str {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let keep = if labels.len() >= 3
        && SECOND_LEVEL.contains(&labels[labels.len() - 2..].join(".").as_str())
    {
        3
    } else {
        2
    };
    if labels.len() <= keep {
        return host;
    }
    let skip: usize = labels[..labels.len() - keep]
        .iter()
        .map(|l| l.len() + 1)
        .sum();
    &host[skip..]
}

/// Gehört `host` zur selben Website wie `site`?
fn same_site(host: &str, site: &str) -> bool {
    site_of(host) == site_of(site)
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
        assert!(b.should_block("doubleclick.net", Some("example.org")));
        assert!(b.should_block("stats.g.doubleclick.net", Some("example.org")));
        assert!(b.should_block("connect.facebook.net", Some("example.org")));
        // facebook.com selbst steht nicht auf der Liste.
        assert!(!b.should_block("facebook.net", Some("example.org")));
        assert!(!b.should_block("notdoubleclick.net", Some("example.org")));
        assert!(!b.should_block("DOUBLECLICK.NET.evil.org", Some("example.org")));
        assert!(b.should_block("DoubleClick.NET.", Some("example.org")));
    }

    #[test]
    fn eigene_website_und_ausnahmen() {
        let mut b = Blocker::with_domains(&["facebook.net", "tracker.co.uk"]);
        // Auf der Website selbst bleibt alles erlaubt.
        assert!(!b.should_block("connect.facebook.net", Some("www.facebook.net")));
        assert!(!b.should_block("a.tracker.co.uk", Some("tracker.co.uk")));
        assert!(b.should_block("a.tracker.co.uk", Some("other.co.uk")));
        b.set(true, &["www.Example.org".to_owned()]);
        assert!(b.allowed_on("example.org"));
        assert!(!b.should_block("facebook.net", Some("example.org")));
        assert!(b.should_block("facebook.net", Some("example.com")));
        b.set(false, &[]);
        assert!(!b.should_block("facebook.net", Some("example.com")));
    }

    #[test]
    fn website_ermitteln() {
        assert_eq!(site_of("a.b.example.com"), "example.com");
        assert_eq!(site_of("news.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(site_of("example.com"), "example.com");
        assert_eq!(site_of("127.0.0.1"), "127.0.0.1");
        assert_eq!(site_of("localhost"), "localhost");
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
}

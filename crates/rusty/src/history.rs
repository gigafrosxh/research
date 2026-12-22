//! Browserverlauf: besuchte Seiten mit Titel, Zeit und Anzahl Besuche.
//!
//! Liegt als JSON neben dem Suchindex (`…/Rusty/history.json`) und wird
//! atomar geschrieben. Aus dem Verlauf und den Lesezeichen kommen die
//! Vorschläge in der Adressleiste.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::settings::Bookmark;

/// Höchstzahl gemerkter Seiten; die am längsten nicht besuchten fallen raus.
pub const LIMIT: usize = 5000;

/// Kachel der Startseite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopSite {
    pub host: String,
    pub url: String,
    pub title: String,
}

/// Eine besuchte Seite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visit {
    pub url: String,
    pub title: String,
    /// Letzter Besuch, Sekunden seit 1970 (UTC).
    pub last: u64,
    pub count: u32,
    /// Adresse, unter der Rusty die Seite in den eigenen Suchindex
    /// aufgenommen hat (nach Weiterleitungen); beim Löschen aus dem
    /// Verlauf wird sie dort ebenfalls entfernt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indexed: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    /// Neueste zuerst.
    pub visits: Vec<Visit>,
    /// Indexierte Adressen von Einträgen, die über [`LIMIT`] hinaus
    /// weggefallen sind; die App nimmt sie aus dem Suchindex.
    #[serde(skip)]
    pub evicted: Vec<String>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl History {
    pub fn default_path() -> Option<PathBuf> {
        dirs::data_dir().map(|d| d.join("Rusty").join("history.json"))
    }

    pub fn load(path: &Path) -> Self {
        crate::settings::load_json(path)
    }

    #[cfg(test)]
    pub fn save(&self, path: &Path) -> io::Result<()> {
        crate::store::write_atomic(path, &self.to_bytes()?)
    }

    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(io::Error::other)
    }

    /// Merkt sich einen Besuch. Gibt `true` zurück, wenn sich etwas geändert
    /// hat. Interne und lokale Adressen werden nicht gespeichert.
    pub fn record(&mut self, url: &str, title: &str, at: u64) -> bool {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return false;
        }
        if let Some(pos) = self.visits.iter().position(|v| v.url == url) {
            let mut visit = self.visits.remove(pos);
            visit.last = at;
            visit.count = visit.count.saturating_add(1);
            if !title.is_empty() {
                visit.title = title.to_owned();
            }
            self.visits.insert(0, visit);
        } else {
            self.visits.insert(
                0,
                Visit {
                    url: url.to_owned(),
                    title: title.to_owned(),
                    last: at,
                    count: 1,
                    indexed: None,
                },
            );
            if self.visits.len() > LIMIT {
                let dropped: Vec<String> = self
                    .visits
                    .drain(LIMIT..)
                    .filter_map(|v| v.indexed)
                    .collect();
                // Nur Indexeinträge, auf die kein verbliebener Besuch mehr
                // zeigt (mehrere Adressen können zur selben Seite führen).
                for indexed in dropped {
                    if !self
                        .visits
                        .iter()
                        .any(|v| v.indexed.as_deref() == Some(&indexed))
                    {
                        self.evicted.push(indexed);
                    }
                }
            }
        }
        true
    }

    /// Merkt, dass die Seite `url` als `indexed` im Suchindex liegt.
    pub fn set_indexed(&mut self, url: &str, indexed: &str) -> bool {
        match self.visits.iter_mut().find(|v| v.url == url) {
            Some(v) if v.indexed.as_deref() != Some(indexed) => {
                v.indexed = Some(indexed.to_owned());
                true
            }
            _ => false,
        }
    }

    /// Aktualisiert nur den Titel (kommt oft erst nach der Adresse an).
    pub fn set_title(&mut self, url: &str, title: &str) -> bool {
        match self.visits.iter_mut().find(|v| v.url == url) {
            Some(v) if v.title != title && !title.is_empty() => {
                v.title = title.to_owned();
                true
            }
            _ => false,
        }
    }

    /// Meistbesuchte Seiten für die Startseite: je Host die beste Seite,
    /// gewichtet nach Besuchen und wie lange der letzte her ist (nach
    /// etwa zwei Wochen zählt ein Besuch nur noch halb).
    pub fn top_sites(&self, n: usize, hidden: &[String], now: u64) -> Vec<TopSite> {
        let mut best: std::collections::HashMap<String, (f64, &Visit)> =
            std::collections::HashMap::new();
        for v in &self.visits {
            let Some(host) = url::Url::parse(&v.url).ok().and_then(|u| {
                u.host_str()
                    .map(|h| h.trim_start_matches("www.").to_owned())
            }) else {
                continue;
            };
            if hidden.contains(&host) {
                continue;
            }
            let age_days = now.saturating_sub(v.last) as f64 / 86_400.0;
            let score = f64::from(v.count) / (1.0 + age_days / 14.0);
            let entry = best.entry(host).or_insert((0.0, v));
            // Besuche aller Seiten eines Hosts zählen zusammen; als Ziel
            // dient die meistbesuchte Seite.
            let top = if v.count > entry.1.count { v } else { entry.1 };
            *entry = (entry.0 + score, top);
        }
        let mut sites: Vec<(f64, TopSite)> = best
            .into_iter()
            .map(|(host, (score, v))| {
                (
                    score,
                    TopSite {
                        host,
                        url: v.url.clone(),
                        title: v.title.clone(),
                    },
                )
            })
            .collect();
        sites.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.host.cmp(&b.1.host)));
        sites.into_iter().take(n).map(|(_, s)| s).collect()
    }

    pub fn remove(&mut self, url: &str) {
        self.visits.retain(|v| v.url != url);
    }

    pub fn clear(&mut self) {
        self.visits.clear();
    }

    /// Einträge, deren Adresse oder Titel alle Wörter von `filter` enthält.
    pub fn filtered<'a>(&'a self, filter: &str) -> impl Iterator<Item = &'a Visit> {
        let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
        self.visits.iter().filter(move |v| {
            let hay = format!("{} {}", v.url, v.title).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
    }
}

/// Woher ein Vorschlag kommt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Search,
    Bookmark,
    History,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub source: Source,
    /// Was beim Auswählen geöffnet bzw. gesucht wird.
    pub target: String,
    pub title: String,
}

/// Vorschläge für die Eingabe `input`: zuerst „Suchen nach …“, dann
/// passende Lesezeichen, dann der Verlauf (nach Treffergüte, Häufigkeit und
/// Aktualität). Höchstens `limit` Einträge.
pub fn suggest(
    input: &str,
    bookmarks: &[Bookmark],
    history: &History,
    now: u64,
    limit: usize,
) -> Vec<Suggestion> {
    let query = input.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let lower = query.to_lowercase();
    let mut out = vec![Suggestion {
        source: Source::Search,
        target: query.to_owned(),
        title: query.to_owned(),
    }];

    for b in bookmarks {
        if out.len() >= limit {
            break;
        }
        if matches(&lower, &b.address, &b.title) {
            out.push(Suggestion {
                source: Source::Bookmark,
                target: b.address.clone(),
                title: b.title.clone(),
            });
        }
    }

    let mut scored: Vec<(f64, &Visit)> = history
        .visits
        .iter()
        .filter(|v| matches(&lower, &v.url, &v.title))
        .filter(|v| !out.iter().any(|s| s.target == v.url))
        .map(|v| (score(&lower, v, now), v))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, v) in scored {
        if out.len() >= limit {
            break;
        }
        out.push(Suggestion {
            source: Source::History,
            target: v.url.clone(),
            title: if v.title.is_empty() {
                v.url.clone()
            } else {
                v.title.clone()
            },
        });
    }
    out
}

fn matches(lower_query: &str, url: &str, title: &str) -> bool {
    let hay = format!("{} {}", strip_scheme(url), title).to_lowercase();
    lower_query.split_whitespace().all(|w| hay.contains(w))
}

fn strip_scheme(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    rest.strip_prefix("www.").unwrap_or(rest)
}

/// Höher ist besser. Adressen, die mit der Eingabe beginnen, gewinnen
/// (wer „git“ tippt, meint meist github.com).
fn score(lower_query: &str, v: &Visit, now: u64) -> f64 {
    let prefix = strip_scheme(&v.url).to_lowercase().starts_with(lower_query);
    let age_days = now.saturating_sub(v.last) as f64 / 86_400.0;
    let recency = 1.0 / (1.0 + age_days / 7.0);
    let frequency = (1.0 + v.count as f64).ln();
    (if prefix { 10.0 } else { 0.0 }) + frequency * 2.0 + recency * 3.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kaputter_verlauf_wird_gesichert() {
        let dir = std::env::temp_dir().join(format!("rusty-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.json");
        std::fs::write(&path, "{kaputt").unwrap();
        let h = History::load(&path);
        assert!(h.visits.is_empty());
        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("history.json.bak-")
            })
            .count();
        assert_eq!(backups, 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verdraengen_loescht_nur_unbenutzte_indexeintraege() {
        let mut h = History::default();
        h.record("https://alt.org/", "Alt", 1);
        h.set_indexed("https://alt.org/", "https://ziel.org/");
        h.record("https://umleitung.org/", "Neu", 2);
        h.set_indexed("https://umleitung.org/", "https://ziel.org/");
        for i in 0..LIMIT - 1 {
            h.record(&format!("https://x{i}.org/"), "", 3 + i as u64);
        }
        // „alt.org“ ist verdrängt, aber „umleitung.org“ zeigt noch auf
        // dieselbe indexierte Seite: Sie bleibt im Index.
        assert!(h.visits.iter().all(|v| v.url != "https://alt.org/"));
        assert!(h.evicted.is_empty());
        h.record("https://noch-einer.org/", "", 1_000_000);
        assert_eq!(h.evicted, vec!["https://ziel.org/".to_owned()]);
    }

    #[test]
    fn record_moves_to_front_and_counts() {
        let mut h = History::default();
        assert!(h.record("https://a.org/", "A", 1));
        assert!(h.record("https://b.org/", "B", 2));
        assert!(h.record("https://a.org/", "", 3));
        assert_eq!(h.visits[0].url, "https://a.org/");
        assert_eq!(h.visits[0].count, 2);
        assert_eq!(h.visits[0].title, "A");
        assert!(!h.record("rusty:settings", "", 4));
        assert!(!h.record("file:///etc/passwd", "", 4));
        assert_eq!(h.visits.len(), 2);
    }

    #[test]
    fn suggestions_rank_prefix_and_bookmarks() {
        let mut h = History::default();
        let day = 86_400;
        h.record("https://docs.rs/egui", "egui – docs.rs", 10 * day);
        h.record("https://github.com/emilk/egui", "egui auf GitHub", 10 * day);
        h.record("https://github.com/servo/servo", "Servo", 20 * day);
        let bookmarks = vec![Bookmark {
            title: "GitHub".into(),
            address: "https://github.com".into(),
        }];
        let s = suggest("git", &bookmarks, &h, 20 * day, 8);
        assert_eq!(s[0].source, Source::Search);
        assert_eq!(s[1].source, Source::Bookmark);
        // Präfix-Treffer vor docs.rs; neuerer Besuch zuerst.
        assert_eq!(s[2].target, "https://github.com/servo/servo");
        assert_eq!(s[3].target, "https://github.com/emilk/egui");
        assert_eq!(s.len(), 4, "docs.rs passt nicht zu 'git'");

        let s = suggest("egui", &bookmarks, &h, 20 * day, 2);
        assert_eq!(s.len(), 2);
        assert!(suggest("  ", &bookmarks, &h, 0, 8).is_empty());
    }

    #[test]
    fn save_load_and_filter() {
        let dir = std::env::temp_dir().join(format!("rusty-history-{}", std::process::id()));
        let path = dir.join("history.json");
        let mut h = History::default();
        h.record("https://servo.org/", "Servo, die Web-Engine", 5);
        h.save(&path).unwrap();
        let loaded = History::load(&path);
        assert_eq!(loaded, h);
        assert_eq!(loaded.filtered("web engine").count(), 1);
        assert_eq!(loaded.filtered("gecko").count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn meistbesuchte_seiten() {
        let mut h = History::default();
        let now = 100 * 86_400;
        for _ in 0..5 {
            h.record("https://www.rust-lang.org/learn", "Lernen", now);
        }
        h.record("https://rust-lang.org/", "Rust", now);
        h.record("https://alt.example/", "Alt", now - 90 * 86_400);
        for _ in 0..3 {
            h.record("https://docs.rs/serde", "serde", now);
        }
        let top = h.top_sites(8, &[], now);
        assert_eq!(top[0].host, "rust-lang.org");
        assert_eq!(top[0].url, "https://www.rust-lang.org/learn");
        assert_eq!(top[1].host, "docs.rs");
        let hidden = h.top_sites(8, &["docs.rs".to_owned()], now);
        assert!(hidden.iter().all(|s| s.host != "docs.rs"));
    }
}

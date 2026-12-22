//! Einstellungen, Verlauf und Sitzung, gespeichert als JSON.
//!
//! Die Datei liegt im Konfigurationsordner des Systems, auf macOS unter
//! `~/Library/Application Support/Rusty/settings.json`. Geschrieben wird
//! atomar (erst in eine temporäre Datei, dann umbenennen), damit ein
//! Absturz beim Speichern die Einstellungen nicht zerstört.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::theme::{Accent, Mode};

/// Was beim Start geöffnet wird.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Startup {
    /// Die Tabs der letzten Sitzung.
    #[default]
    LetzteSitzung,
    /// Nur die Startseite.
    Startseite,
    /// Der Datei-Explorer im Benutzerordner.
    Dateien,
}

impl Startup {
    pub const ALL: [Startup; 3] = [
        Startup::LetzteSitzung,
        Startup::Startseite,
        Startup::Dateien,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Startup::LetzteSitzung => "Tabs der letzten Sitzung",
            Startup::Startseite => "Startseite",
            Startup::Dateien => "Dateien im Benutzerordner",
        }
    }
}

/// Ein Lesezeichen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub title: String,
    pub address: String,
}

/// So viele zuletzt geöffnete Ordner merkt sich die Startseite.
pub const RECENT_FOLDERS: usize = 8;

/// Alles, was Rusty zwischen zwei Starts behält.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub accent: Accent,
    /// Zoom der Oberfläche, 1.0 = 100 %.
    pub zoom: f32,
    pub startup: Startup,
    /// Versteckte Dateien im Explorer zeigen.
    pub show_hidden: bool,
    /// Seitenleiste sichtbar.
    pub sidebar: bool,
    /// Suchverlauf führen.
    pub keep_history: bool,
    /// Letzte Suchanfragen, neueste zuerst.
    pub history: Vec<String>,
    /// Adressen der offenen Tabs beim letzten Beenden.
    pub session: Vec<String>,
    /// Index des aktiven Tabs in `session`.
    pub session_active: usize,
    /// Anzahl angehefteter Tabs am Anfang von `session`.
    pub session_pinned: usize,
    pub bookmarks: Vec<Bookmark>,
    /// Zuletzt geöffnete Ordner für die Startseite, neueste zuerst.
    pub recent_folders: Vec<String>,
    /// Hosts, die auf der Startseite nicht als Kachel erscheinen sollen.
    pub hidden_sites: Vec<String>,
    /// Seitenzoom pro Host (nur Werte ungleich 100 %).
    pub page_zoom: std::collections::BTreeMap<String, f32>,
    /// `false`, solange Rusty läuft; `true` nach sauberem Beenden. Ist es
    /// beim Start `false`, ist Rusty abgestürzt, und Webseiten der letzten
    /// Sitzung werden nicht automatisch neu geladen.
    pub clean_exit: bool,
    /// Besuchte Seiten in den eigenen Suchindex aufnehmen.
    pub index_visits: bool,
    /// Bekannte Tracker und Werbung blockieren.
    pub block_trackers: bool,
    /// Websites, auf denen der Blocker nichts blockiert.
    pub tracker_allow: Vec<String>,
    /// Anteil der linken Hälfte in der geteilten Ansicht.
    pub split_ratio: f32,
    /// Seiten für später, neueste zuerst.
    pub reading_list: Vec<crate::readinglist::ReadingItem>,
    /// Kürzel für Suchen in der Adressleiste („w Rust“).
    pub keywords: Vec<crate::keywords::Keyword>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            accent: Accent::default(),
            zoom: 1.0,
            startup: Startup::default(),
            show_hidden: false,
            sidebar: true,
            keep_history: true,
            history: Vec::new(),
            session: Vec::new(),
            session_active: 0,
            session_pinned: 0,
            bookmarks: default_bookmarks(),
            recent_folders: Vec::new(),
            hidden_sites: Vec::new(),
            page_zoom: Default::default(),
            clean_exit: true,
            index_visits: false,
            block_trackers: true,
            tracker_allow: Vec::new(),
            split_ratio: 0.5,
            reading_list: Vec::new(),
            keywords: crate::keywords::defaults(),
        }
    }
}

/// Hält das Verhältnis der geteilten Ansicht in sinnvollen Grenzen.
pub fn clamp_split(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(0.2, 0.8)
    } else {
        0.5
    }
}

/// Zoomstufen für Webseiten, wie in Safari.
pub const PAGE_ZOOM_STEPS: [f32; 13] = [
    0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0,
];

/// Nächste Zoomstufe über (`up`) oder unter `current`.
pub fn next_page_zoom(current: f32, up: bool) -> f32 {
    let eps = 0.001;
    if up {
        PAGE_ZOOM_STEPS
            .iter()
            .copied()
            .find(|s| *s > current + eps)
            .unwrap_or(PAGE_ZOOM_STEPS[PAGE_ZOOM_STEPS.len() - 1])
    } else {
        PAGE_ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|s| *s < current - eps)
            .unwrap_or(PAGE_ZOOM_STEPS[0])
    }
}

/// Lesezeichen für einen frischen Start.
pub fn default_bookmarks() -> Vec<Bookmark> {
    [
        ("Rust", "https://www.rust-lang.org"),
        ("docs.rs", "https://docs.rs"),
        ("Servo", "https://servo.org"),
        ("GitHub", "https://github.com"),
    ]
    .into_iter()
    .map(|(title, address)| Bookmark {
        title: title.to_owned(),
        address: address.to_owned(),
    })
    .collect()
}

/// Ergebnis von [`Settings::load`].
pub struct Loaded {
    pub settings: Settings,
    /// `false`: Die Datei existiert, ließ sich aber nicht lesen. Dann nicht
    /// speichern, sonst gingen die echten Einstellungen verloren.
    pub writable: bool,
}

/// Liest eine JSON-Datei wie Verlauf oder Tags. Fehlt sie, gibt es den
/// Standardwert. Ist sie kaputt oder nicht lesbar, wird sie vorher als
/// `<name>.json.bak-<Sekunden>` gesichert, damit das nächste Speichern
/// nichts unwiederbringlich überschreibt.
pub fn load_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            eprintln!(
                "Rusty: {} nicht lesbar ({e}), Sicherung angelegt",
                path.display()
            );
            let _ = fs::copy(path, backup_path(path));
            return T::default();
        }
    };
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => {
            let backup = backup_path(path);
            eprintln!(
                "Rusty: {} beschädigt ({e}), gesichert als {}",
                path.display(),
                backup.display()
            );
            let _ = fs::copy(path, &backup);
            T::default()
        }
    }
}

/// `settings.json.bak-<Sekunden seit 1970>`, damit ältere Sicherungen bleiben.
fn backup_path(path: &Path) -> PathBuf {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    path.with_extension(format!("json.bak-{secs}"))
}

/// Höchstzahl gemerkter Suchanfragen.
pub const HISTORY_LIMIT: usize = 50;

impl Settings {
    /// Standardpfad der Einstellungsdatei.
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("Rusty").join("settings.json"))
    }

    /// Lädt die Einstellungen.
    ///
    /// - Datei fehlt: Standardwerte, Speichern erlaubt.
    /// - Datei nicht lesbar (Rechte, Laufwerk weg …): Standardwerte, aber
    ///   [`Loaded::writable`] ist `false`, damit Rusty die echte Datei nicht
    ///   mit Standardwerten überschreibt.
    /// - Einzelne Felder ungültig (z. B. ein Wert aus einer neueren Version):
    ///   nur diese Felder fallen auf den Standard zurück, der Rest bleibt.
    /// - Kein gültiges JSON: Sicherung mit Zeitstempel, dann Standardwerte.
    pub fn load(path: &Path) -> Loaded {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Loaded {
                    settings: Self::default(),
                    writable: true,
                };
            }
            Err(err) => {
                eprintln!(
                    "Rusty: Einstellungen nicht lesbar ({err}); sie werden nicht überschrieben"
                );
                return Loaded {
                    settings: Self::default(),
                    writable: false,
                };
            }
        };
        let settings = match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Object(map)) => Self::from_fields(map),
            Ok(_) | Err(_) => {
                let backup = backup_path(path);
                eprintln!(
                    "Rusty: Einstellungen unlesbar, Sicherung unter {}",
                    backup.display()
                );
                let _ = fs::copy(path, &backup);
                Self::default()
            }
        };
        Loaded {
            settings,
            writable: true,
        }
    }
}

/// Behält aus einer JSON-Liste nur die Einträge, die sich als `T` lesen
/// lassen. Andere Werte bleiben unverändert.
fn keep_valid<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .into_iter()
                .filter(|item| serde_json::from_value::<T>(item.clone()).is_ok())
                .collect(),
        ),
        other => other,
    }
}

impl Settings {
    /// Übernimmt Feld für Feld, was sich lesen lässt.
    fn from_fields(map: serde_json::Map<String, serde_json::Value>) -> Self {
        let mut merged = match serde_json::to_value(Self::default()) {
            Ok(serde_json::Value::Object(m)) => m,
            _ => return Self::default(),
        };
        for (key, value) in map {
            if !merged.contains_key(&key) {
                continue;
            }
            // Listen eintragsweise: ein kaputter Eintrag soll nicht die ganze
            // Leseliste oder alle Lesezeichen kosten.
            let value = match key.as_str() {
                "reading_list" => keep_valid::<crate::readinglist::ReadingItem>(value),
                "bookmarks" => keep_valid::<Bookmark>(value),
                "keywords" => keep_valid::<crate::keywords::Keyword>(value),
                _ => value,
            };
            let old = merged.insert(key.clone(), value);
            if serde_json::from_value::<Settings>(serde_json::Value::Object(merged.clone()))
                .is_err()
            {
                eprintln!("Rusty: Einstellung „{key}“ ungültig, nutze Standardwert");
                if let Some(old) = old {
                    merged.insert(key, old);
                }
            }
        }
        let mut s: Settings =
            serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_default();
        s.sanitize();
        s
    }

    /// Speichert atomar nach `path`. Die temporäre Datei ist pro Prozess
    /// eindeutig, damit sich zwei offene Rusty-Fenster nicht in die Quere
    /// kommen; auf die Platte geschrieben wird mit `sync_all`.
    /// Inhalt der Datei, zum Schreiben im Hintergrund.
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        serde_json::to_vec_pretty(self).map_err(io::Error::other)
    }

    #[cfg(test)]
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        {
            use std::io::Write;
            let mut file = fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }

    /// Bringt Werte aus einer alten oder von Hand bearbeiteten Datei in
    /// gültige Grenzen.
    fn sanitize(&mut self) {
        // Leseliste: nur Web-Adressen, höchstens die Grenze, keine doppelten.
        let mut seen = std::collections::HashSet::new();
        self.reading_list.retain(|item| {
            let lower = item
                .address
                .get(..8)
                .unwrap_or(&item.address)
                .to_ascii_lowercase();
            (lower.starts_with("http://") || lower.starts_with("https://"))
                && seen.insert(item.address.clone())
        });
        self.reading_list
            .truncate(crate::readinglist::READING_LIMIT);
        self.bookmarks.truncate(crate::bookmarks::BOOKMARK_LIMIT);
        crate::keywords::sanitize(&mut self.keywords);
        if !self.zoom.is_finite() {
            self.zoom = 1.0;
        }
        self.zoom = self.zoom.clamp(0.6, 2.0);
        self.split_ratio = clamp_split(self.split_ratio);
        self.history.truncate(HISTORY_LIMIT);
        if self.session_active >= self.session.len() {
            self.session_active = 0;
        }
        self.session_pinned = self.session_pinned.min(self.session.len());
        self.recent_folders.truncate(RECENT_FOLDERS);
        self.hidden_sites.truncate(500);
        self.page_zoom
            .retain(|_, z| z.is_finite() && (*z - 1.0).abs() > 0.001);
        for zoom in self.page_zoom.values_mut() {
            *zoom = zoom.clamp(
                PAGE_ZOOM_STEPS[0],
                PAGE_ZOOM_STEPS[PAGE_ZOOM_STEPS.len() - 1],
            );
        }
        while self.page_zoom.len() > 1000 {
            self.page_zoom.pop_first();
        }
        self.tracker_allow = self
            .tracker_allow
            .iter()
            .map(|h| crate::blocker::site_key(h))
            .filter(|h| !h.is_empty())
            .collect();
        self.tracker_allow.sort();
        self.tracker_allow.dedup();
        self.tracker_allow.truncate(1000);
    }

    /// Schaltet die Blocker-Ausnahme für `host` um.
    pub fn toggle_tracker_allow(&mut self, host: &str) {
        let host = crate::blocker::site_key(host);
        if let Some(i) = self.tracker_allow.iter().position(|h| *h == host) {
            self.tracker_allow.remove(i);
        } else if !host.is_empty() && self.tracker_allow.len() < 1000 {
            self.tracker_allow.push(host);
            self.tracker_allow.sort();
        }
    }

    /// Gemerkter Seitenzoom für `host`, sonst 100 %.
    pub fn page_zoom_for(&self, host: &str) -> f32 {
        self.page_zoom.get(host).copied().unwrap_or(1.0)
    }

    /// Merkt sich den Seitenzoom für `host`; 100 % wird vergessen.
    pub fn set_page_zoom(&mut self, host: &str, zoom: f32) {
        if host.is_empty() {
            return;
        }
        if (zoom - 1.0).abs() < 0.001 {
            self.page_zoom.remove(host);
        } else {
            self.page_zoom.insert(host.to_owned(), zoom);
        }
    }

    /// Merkt sich einen geöffneten Ordner für die Startseite.
    pub fn remember_folder(&mut self, path: &str) -> bool {
        if self.recent_folders.first().is_some_and(|p| p == path) {
            return false;
        }
        self.recent_folders.retain(|p| p != path);
        self.recent_folders.insert(0, path.to_owned());
        self.recent_folders.truncate(RECENT_FOLDERS);
        true
    }

    /// Merkt sich eine Suchanfrage (neueste zuerst, ohne Doppelte).
    pub fn remember(&mut self, query: &str) {
        if !self.keep_history {
            return;
        }
        self.history.retain(|q| q != query);
        self.history.insert(0, query.to_owned());
        self.history.truncate(HISTORY_LIMIT);
    }

    pub fn is_bookmarked(&self, address: &str) -> bool {
        self.bookmarks.iter().any(|b| b.address == address)
    }

    /// Setzt oder entfernt ein Lesezeichen. Gibt `true` zurück, wenn es
    /// danach gesetzt ist.
    pub fn toggle_bookmark(&mut self, title: &str, address: &str) -> bool {
        if self.is_bookmarked(address) {
            self.bookmarks.retain(|b| b.address != address);
            false
        } else {
            self.bookmarks.push(Bookmark {
                title: title.to_owned(),
                address: address.to_owned(),
            });
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kaputter_listeneintrag_kostet_nicht_die_liste() {
        let json = serde_json::json!({
            "reading_list": [
                {"title": "A", "address": "https://a.at", "added": 1, "read": false},
                {"title": 5, "address": "https://kaputt.at"},
                {"title": "J", "address": "javascript:alert(1)", "added": 1, "read": false},
                {"title": "B", "address": "https://b.at", "added": 2, "read": true}
            ],
            "bookmarks": [{"title": "X", "address": "https://x.at"}, 7]
        });
        let serde_json::Value::Object(map) = json else {
            unreachable!()
        };
        let s = Settings::from_fields(map);
        let addresses: Vec<_> = s.reading_list.iter().map(|i| i.address.as_str()).collect();
        assert_eq!(addresses, ["https://a.at", "https://b.at"]);
        assert_eq!(s.bookmarks.len(), 1);
    }

    #[test]
    fn geteilte_ansicht_bleibt_in_grenzen() {
        assert_eq!(clamp_split(0.5), 0.5);
        assert_eq!(clamp_split(0.05), 0.2);
        assert_eq!(clamp_split(2.0), 0.8);
        assert_eq!(clamp_split(f32::NAN), 0.5);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rusty-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut s = Settings {
            mode: Mode::Hell,
            accent: Accent::Patina,
            zoom: 1.25,
            ..Settings::default()
        };
        s.remember("servo");
        s.session = vec!["https://servo.org/".into(), "~".into()];
        s.session_active = 1;
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).settings, s);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_fields_use_defaults_and_values_are_clamped() {
        let dir = std::env::temp_dir().join(format!("rusty-settings-old-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(&path, r#"{ "zoom": 9.0, "session_active": 4 }"#).unwrap();
        let s = Settings::load(&path).settings;
        assert_eq!(s.zoom, 2.0);
        assert_eq!(s.session_active, 0);
        assert_eq!(s.bookmarks, default_bookmarks());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_file_is_moved_aside() {
        let dir = std::env::temp_dir().join(format!("rusty-settings-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(&path, "{ kaputt").unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.writable);
        let backups = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.bak-")
            })
            .count();
        assert_eq!(backups, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn history_and_bookmarks() {
        let mut s = Settings::default();
        s.remember("a");
        s.remember("b");
        s.remember("a");
        assert_eq!(s.history, ["a", "b"]);
        s.keep_history = false;
        s.remember("c");
        assert_eq!(s.history, ["a", "b"]);

        assert!(s.toggle_bookmark("Beispiel", "https://example.org/"));
        assert!(s.is_bookmarked("https://example.org/"));
        assert!(!s.toggle_bookmark("Beispiel", "https://example.org/"));
        assert!(!s.is_bookmarked("https://example.org/"));
    }

    #[test]
    fn invalid_field_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("rusty-settings-field-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(
            &path,
            r#"{ "mode": "Regenbogen", "accent": "Patina", "bookmarks": [{"title": "X", "address": "https://x.org"}] }"#,
        )
        .unwrap();
        let s = Settings::load(&path).settings;
        assert_eq!(s.mode, Mode::default());
        assert_eq!(s.accent, Accent::Patina);
        assert_eq!(s.bookmarks.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_file_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("rusty-settings-dir-{}", std::process::id()));
        // Ein Ordner statt einer Datei: Lesen scheitert, aber nicht mit NotFound.
        let path = dir.join("settings.json");
        fs::create_dir_all(&path).unwrap();
        assert!(!Settings::load(&path).writable);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seitenzoom_stufen_und_pro_host() {
        assert_eq!(next_page_zoom(1.0, true), 1.1);
        assert_eq!(next_page_zoom(1.0, false), 0.9);
        assert_eq!(next_page_zoom(1.17, true), 1.25);
        assert_eq!(next_page_zoom(3.0, true), 3.0);
        assert_eq!(next_page_zoom(0.5, false), 0.5);
        let mut s = Settings::default();
        s.set_page_zoom("example.org", 1.25);
        s.set_page_zoom("", 2.0);
        assert_eq!(s.page_zoom_for("example.org"), 1.25);
        assert_eq!(s.page_zoom_for("andere.org"), 1.0);
        s.set_page_zoom("example.org", 1.0);
        assert!(s.page_zoom.is_empty());
        s.page_zoom.insert("kaputt".into(), f32::NAN);
        s.page_zoom.insert("riesig".into(), 40.0);
        s.page_zoom.insert("normal".into(), 1.0);
        s.sanitize();
        assert_eq!(s.page_zoom.len(), 1);
        assert_eq!(s.page_zoom_for("riesig"), 3.0);
    }
}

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
    pub bookmarks: Vec<Bookmark>,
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
            bookmarks: default_bookmarks(),
        }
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

/// Höchstzahl gemerkter Suchanfragen.
pub const HISTORY_LIMIT: usize = 50;

impl Settings {
    /// Standardpfad der Einstellungsdatei.
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("Rusty").join("settings.json"))
    }

    /// Lädt die Einstellungen; fehlt die Datei oder ist sie kaputt, gelten
    /// die Standardwerte (eine kaputte Datei wird als `.bak` beiseitegelegt).
    pub fn load(path: &Path) -> Self {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(_) => return Self::default(),
        };
        match serde_json::from_str::<Settings>(&text) {
            Ok(mut s) => {
                s.sanitize();
                s
            }
            Err(err) => {
                eprintln!("Einstellungen unlesbar ({err}), nutze Standardwerte");
                let _ = fs::rename(path, path.with_extension("json.bak"));
                Self::default()
            }
        }
    }

    /// Speichert atomar nach `path`.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    /// Bringt Werte aus einer alten oder von Hand bearbeiteten Datei in
    /// gültige Grenzen.
    fn sanitize(&mut self) {
        if !self.zoom.is_finite() {
            self.zoom = 1.0;
        }
        self.zoom = self.zoom.clamp(0.6, 2.0);
        self.history.truncate(HISTORY_LIMIT);
        if self.session_active >= self.session.len() {
            self.session_active = 0;
        }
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
        assert_eq!(Settings::load(&path), s);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_fields_use_defaults_and_values_are_clamped() {
        let dir = std::env::temp_dir().join(format!("rusty-settings-old-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(&path, r#"{ "zoom": 9.0, "session_active": 4 }"#).unwrap();
        let s = Settings::load(&path);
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
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(path.with_extension("json.bak").exists());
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
}

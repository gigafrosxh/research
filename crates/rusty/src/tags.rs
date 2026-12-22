//! Farbige Tags für Dateien und Ordner, wie im Finder.
//!
//! Gespeichert als JSON im Datenordner (`…/Rusty/tags.json`): je Pfad die
//! Namen seiner Tags. Alle Explorer-Tabs teilen sich denselben Stand.

use std::collections::BTreeMap;
#[cfg(test)]
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use eframe::egui::Color32;

use crate::theme;

/// Die festen Tags mit ihrer Farbe.
pub fn all() -> [(&'static str, Color32); 4] {
    [
        ("Wichtig", Color32::from_rgb(0xEF, 0x55, 0x50)),
        ("Arbeit", theme::amber()),
        ("Privat", theme::green()),
        ("Design", theme::violet()),
    ]
}

pub fn color(tag: &str) -> Color32 {
    all()
        .into_iter()
        .find(|(name, _)| *name == tag)
        .map(|(_, c)| c)
        .unwrap_or_else(theme::text_dim)
}

/// Pfad → Tags. Pfade als Text, damit die Datei lesbar bleibt.
pub type TagMap = BTreeMap<String, Vec<String>>;

static TAGS: RwLock<Option<TagMap>> = RwLock::new(None);

fn path_file() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("Rusty").join("tags.json"))
}

fn with<R>(f: impl FnOnce(&mut TagMap) -> R) -> R {
    let mut guard = TAGS.write().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(|| path_file().map(|p| load(&p)).unwrap_or_default());
    f(map)
}

pub fn load(path: &Path) -> TagMap {
    crate::settings::load_json(path)
}

#[cfg(test)]
pub fn save_to(map: &TagMap, path: &Path) -> io::Result<()> {
    crate::store::write_atomic(
        path,
        &serde_json::to_vec_pretty(map).map_err(io::Error::other)?,
    )
}

/// Gibt den Stand zum Speichern im Hintergrund ab. Muss unter der Sperre
/// aufgerufen werden, damit Stände in der richtigen Reihenfolge ankommen.
fn save_map(map: &TagMap) {
    if let Some(file) = path_file() {
        match serde_json::to_vec_pretty(map) {
            Ok(bytes) => crate::store::save_later(file, bytes),
            Err(e) => eprintln!("Rusty: Tags nicht gespeichert: {e}"),
        }
    }
}

/// Tags eines Pfads (leer, wenn keine).
pub fn of(path: &Path) -> Vec<String> {
    with(|m| m.get(&key(path)).cloned().unwrap_or_default())
}

/// Setzt (`on`) oder entfernt `tag` an allen `paths` und speichert einmal.
pub fn set_many(paths: &[PathBuf], tag: &str, on: bool) {
    with(|m| {
        let mut changed = false;
        for path in paths {
            let has = m
                .get(&key(path))
                .is_some_and(|t| t.iter().any(|x| x == tag));
            if has != on {
                toggle_in(m, path, tag);
                changed = true;
            }
        }
        if changed {
            save_map(m);
        }
    });
}

/// Ob es den Pfad gibt und ob er ein Ordner ist, für die Tag-Seite.
/// Die Prüfung läuft im Hintergrund und wird einige Sekunden gemerkt;
/// bis sie da ist, gilt der Pfad als vorhandene Datei.
pub fn status(path: &Path, ctx: &eframe::egui::Context) -> (bool, bool) {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    type Cache = HashMap<PathBuf, (bool, bool, Instant, bool)>;
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
    const FRESH: Duration = Duration::from_secs(5);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    let entry = cache.get(path).copied();
    let stale = entry.is_none_or(|(_, _, at, checking)| !checking && at.elapsed() > FRESH);
    if stale {
        let (exists, is_dir) = entry.map_or((true, false), |(e, d, _, _)| (e, d));
        cache.insert(path.to_path_buf(), (exists, is_dir, Instant::now(), true));
        // Ein Arbeits-Thread mit Warteschlange statt eines Threads pro
        // Pfad: Bei Tausenden getaggten Pfaden könnte spawn sonst scheitern.
        static WORKER: Mutex<Option<std::sync::mpsc::Sender<(PathBuf, eframe::egui::Context)>>> =
            Mutex::new(None);
        let mut worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
        let tx = worker.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<(PathBuf, eframe::egui::Context)>();
            std::thread::spawn(move || {
                for (path, ctx) in rx {
                    let meta = std::fs::metadata(&path);
                    let result = (meta.is_ok(), meta.is_ok_and(|m| m.is_dir()));
                    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(cache) = guard.as_mut() {
                        cache.insert(path, (result.0, result.1, Instant::now(), false));
                    }
                    drop(guard);
                    ctx.request_repaint();
                }
            });
            tx
        });
        let _ = tx.send((path.to_path_buf(), ctx.clone()));
    }
    entry.map_or((true, false), |(e, d, _, _)| (e, d))
}

/// Alle Pfade mit `tag`, sortiert.
pub fn tagged(tag: &str) -> Vec<PathBuf> {
    with(|m| tagged_in(m, tag))
}

/// Pfad wurde umbenannt oder verschoben: Tags mitnehmen.
pub fn moved(from: &Path, to: &Path) {
    with(|m| {
        if move_in(m, from, to) {
            save_map(m);
        }
    });
}

fn key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn toggle_in(map: &mut TagMap, path: &Path, tag: &str) {
    let entry = map.entry(key(path)).or_default();
    if let Some(pos) = entry.iter().position(|t| t == tag) {
        entry.remove(pos);
    } else {
        entry.push(tag.to_owned());
    }
    if entry.is_empty() {
        map.remove(&key(path));
    }
}

fn tagged_in(map: &TagMap, tag: &str) -> Vec<PathBuf> {
    map.iter()
        .filter(|(_, tags)| tags.iter().any(|t| t == tag))
        .map(|(p, _)| PathBuf::from(p))
        .collect()
}

/// Verschiebt die Tags von `from` (und allem darunter) nach `to`.
fn move_in(map: &mut TagMap, from: &Path, to: &Path) -> bool {
    let affected: Vec<String> = map
        .keys()
        .filter(|k| Path::new(k).starts_with(from))
        .cloned()
        .collect();
    for old in &affected {
        if let Some(tags) = map.remove(old) {
            let rest = Path::new(old).strip_prefix(from).unwrap_or(Path::new(""));
            let new = if rest.as_os_str().is_empty() {
                to.to_path_buf()
            } else {
                to.join(rest)
            };
            map.insert(key(&new), tags);
        }
    }
    !affected.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_and_list() {
        let mut m = TagMap::new();
        toggle_in(&mut m, Path::new("/a/bericht.pdf"), "Arbeit");
        toggle_in(&mut m, Path::new("/a/bericht.pdf"), "Wichtig");
        toggle_in(&mut m, Path::new("/b"), "Arbeit");
        assert_eq!(
            tagged_in(&m, "Arbeit"),
            [PathBuf::from("/a/bericht.pdf"), PathBuf::from("/b")]
        );
        toggle_in(&mut m, Path::new("/a/bericht.pdf"), "Arbeit");
        toggle_in(&mut m, Path::new("/a/bericht.pdf"), "Wichtig");
        assert!(
            !m.contains_key("/a/bericht.pdf"),
            "leere Einträge verschwinden"
        );
    }

    #[test]
    fn tags_follow_moves() {
        let mut m = TagMap::new();
        toggle_in(&mut m, Path::new("/p/alt"), "Design");
        toggle_in(&mut m, Path::new("/p/alt/logo.svg"), "Wichtig");
        toggle_in(&mut m, Path::new("/p/alter"), "Privat");
        assert!(move_in(&mut m, Path::new("/p/alt"), Path::new("/p/neu")));
        assert_eq!(tagged_in(&m, "Design"), [PathBuf::from("/p/neu")]);
        assert_eq!(tagged_in(&m, "Wichtig"), [PathBuf::from("/p/neu/logo.svg")]);
        assert_eq!(
            tagged_in(&m, "Privat"),
            [PathBuf::from("/p/alter")],
            "nur echte Unterpfade"
        );
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("rusty-tags-{}", std::process::id()));
        let file = dir.join("tags.json");
        let mut m = TagMap::new();
        toggle_in(&mut m, Path::new("/x"), "Privat");
        save_to(&m, &file).unwrap();
        assert_eq!(load(&file), m);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

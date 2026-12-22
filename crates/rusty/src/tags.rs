//! Farbige Tags für Dateien und Ordner, wie im Finder.
//!
//! Gespeichert als JSON im Datenordner (`…/Rusty/tags.json`): je Pfad die
//! Namen seiner Tags. Alle Explorer-Tabs teilen sich denselben Stand.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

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
    fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_to(map: &TagMap, path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(
        &tmp,
        serde_json::to_vec_pretty(map).map_err(io::Error::other)?,
    )?;
    fs::rename(&tmp, path)
}

/// Tags eines Pfads (leer, wenn keine).
pub fn of(path: &Path) -> Vec<String> {
    with(|m| m.get(&key(path)).cloned().unwrap_or_default())
}

/// Setzt oder entfernt `tag` an `path` und speichert.
pub fn toggle(path: &Path, tag: &str) -> io::Result<()> {
    let snapshot = with(|m| {
        toggle_in(m, path, tag);
        m.clone()
    });
    match path_file() {
        Some(file) => save_to(&snapshot, &file),
        None => Ok(()),
    }
}

/// Alle Pfade mit `tag`, sortiert.
pub fn tagged(tag: &str) -> Vec<PathBuf> {
    with(|m| tagged_in(m, tag))
}

/// Pfad wurde umbenannt oder verschoben: Tags mitnehmen.
pub fn moved(from: &Path, to: &Path) {
    let snapshot = with(|m| {
        let changed = move_in(m, from, to);
        changed.then(|| m.clone())
    });
    if let (Some(snapshot), Some(file)) = (snapshot, path_file()) {
        let _ = save_to(&snapshot, &file);
    }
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
        fs::remove_dir_all(dir).unwrap();
    }
}

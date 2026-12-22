//! Dateioperationen des Explorers: anlegen, umbenennen, kopieren,
//! verschieben und in den Papierkorb legen.
//!
//! Die Funktionen hier sind blockierend und werden vom Explorer in einem
//! eigenen Thread aufgerufen, damit große Kopien das Fenster nicht anhalten.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Was in der Zwischenablage des Explorers liegt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub paths: Vec<PathBuf>,
    /// `true` bei Ausschneiden: Einfügen verschiebt statt zu kopieren.
    pub cut: bool,
}

/// Gemeinsame Zwischenablage aller Explorer-Tabs.
static CLIPBOARD: Mutex<Option<Clip>> = Mutex::new(None);

pub fn set_clip(clip: Clip) {
    if let Ok(mut c) = CLIPBOARD.lock() {
        *c = Some(clip);
    }
}

pub fn clip() -> Option<Clip> {
    CLIPBOARD.lock().ok().and_then(|c| c.clone())
}

pub fn clear_clip() {
    if let Ok(mut c) = CLIPBOARD.lock() {
        *c = None;
    }
}

/// Prüft einen Dateinamen, wie ihn jemand eintippt.
pub fn validate_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Der Name darf nicht leer sein".into());
    }
    if name == "." || name == ".." {
        return Err("Dieser Name ist nicht erlaubt".into());
    }
    if name.contains('/') || name.contains('\0') || (cfg!(windows) && name.contains('\\')) {
        return Err("Der Name darf kein „/“ enthalten".into());
    }
    if cfg!(windows) && name.contains([':', '*', '?', '"', '<', '>', '|']) {
        return Err("Der Name enthält Zeichen, die Windows nicht erlaubt".into());
    }
    Ok(name)
}

/// Findet einen freien Namen in `dir`: `Name`, `Name 2`, `Name 3`, …
/// Bei Dateien bleibt die Endung hinten: `Bericht 2.pdf`.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() && first.symlink_metadata().is_err() {
        return first;
    }
    let (stem, ext) = split_ext(name);
    (2..)
        .map(|n| match ext {
            Some(ext) => dir.join(format!("{stem} {n}.{ext}")),
            None => dir.join(format!("{stem} {n}")),
        })
        .find(|p| p.symlink_metadata().is_err())
        .expect("unendlich viele Kandidaten")
}

/// Trennt die Endung ab, aber nicht bei versteckten Dateien wie `.zshrc`.
fn split_ext(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], Some(&name[i + 1..])),
        _ => (name, None),
    }
}

/// Legt in `dir` einen neuen Ordner „Neuer Ordner“ (mit freier Nummer) an.
pub fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    let path = unique_path(dir, "Neuer Ordner");
    fs::create_dir(&path)?;
    Ok(path)
}

/// Benennt `path` in `new_name` um (im selben Ordner).
pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let new_name = validate_name(new_name)?;
    let parent = path.parent().ok_or("Kein übergeordneter Ordner")?;
    let target = parent.join(new_name);
    if target == path {
        return Ok(target);
    }
    // Nur Groß-/Kleinschreibung geändert: auf macOS und Windows ist das
    // dieselbe Datei, daher kein „existiert schon“-Fehler.
    let same_file_case_change = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase() == new_name.to_lowercase())
        .unwrap_or(false);
    if target.symlink_metadata().is_ok() && !same_file_case_change {
        return Err(format!("„{new_name}“ gibt es hier schon"));
    }
    fs::rename(path, &target).map_err(|e| e.to_string())?;
    crate::tags::moved(path, &target);
    Ok(target)
}

/// Kopiert oder verschiebt `sources` nach `dest_dir`. Gleichnamige Ziele
/// werden nicht überschrieben, sondern bekommen einen freien Namen.
/// Gibt die neuen Pfade zurück.
pub fn paste(sources: &[PathBuf], dest_dir: &Path, cut: bool) -> Result<Vec<PathBuf>, String> {
    let mut done = Vec::new();
    for src in sources {
        let name = src
            .file_name()
            .ok_or_else(|| format!("{}: kein Dateiname", src.display()))?
            .to_string_lossy()
            .into_owned();
        if src.is_dir() && dest_dir.starts_with(src) {
            return Err(format!(
                "„{name}“ kann nicht in sich selbst eingefügt werden"
            ));
        }
        if cut && src.parent() == Some(dest_dir) {
            // Ausschneiden und am selben Ort einfügen: nichts zu tun.
            done.push(src.clone());
            continue;
        }
        let target = unique_path(dest_dir, &name);
        let result = if cut {
            move_path(src, &target).inspect(|_| crate::tags::moved(src, &target))
        } else {
            copy_recursive(src, &target)
        };
        result.map_err(|e| format!("{name}: {e}"))?;
        done.push(target);
    }
    Ok(done)
}

/// Verschiebt; über Laufwerksgrenzen hinweg per Kopieren und Löschen.
fn move_path(src: &Path, target: &Path) -> io::Result<()> {
    match fs::rename(src, target) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_recursive(src, target)?;
            if src.is_dir() {
                fs::remove_dir_all(src)
            } else {
                fs::remove_file(src)
            }
        }
    }
}

/// Kopiert Dateien und Ordner rekursiv. Symbolische Links werden als Links
/// kopiert, nicht verfolgt (sonst drohen Schleifen).
pub fn copy_recursive(src: &Path, target: &Path) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    if meta.file_type().is_symlink() {
        let link = fs::read_link(src)?;
        return symlink(&link, target);
    }
    if meta.is_dir() {
        fs::create_dir(target)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, target).map(|_| ())
    }
}

#[cfg(unix)]
fn symlink(link: &Path, target: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(link, target)
}

#[cfg(windows)]
fn symlink(link: &Path, target: &Path) -> io::Result<()> {
    if link.is_dir() {
        std::os::windows::fs::symlink_dir(link, target)
    } else {
        std::os::windows::fs::symlink_file(link, target)
    }
}

/// Legt Dateien in den Papierkorb des Systems (nicht endgültig löschen).
pub fn move_to_trash(paths: &[PathBuf]) -> Result<(), String> {
    trash::delete_all(paths).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rusty-fileops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_are_validated() {
        assert!(validate_name("  ").is_err());
        assert!(validate_name("..").is_err());
        assert!(validate_name("a/b").is_err());
        assert_eq!(validate_name(" Bericht.pdf ").unwrap(), "Bericht.pdf");
    }

    #[test]
    fn unique_names_keep_extension() {
        let dir = temp("unique");
        fs::write(dir.join("Bericht.pdf"), "x").unwrap();
        fs::write(dir.join("Bericht 2.pdf"), "x").unwrap();
        fs::write(dir.join(".zshrc"), "x").unwrap();
        assert_eq!(unique_path(&dir, "Bericht.pdf"), dir.join("Bericht 3.pdf"));
        assert_eq!(unique_path(&dir, ".zshrc"), dir.join(".zshrc 2"));
        assert_eq!(unique_path(&dir, "neu.txt"), dir.join("neu.txt"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_folder_and_rename() {
        let dir = temp("rename");
        let a = new_folder(&dir).unwrap();
        let b = new_folder(&dir).unwrap();
        assert_eq!(a, dir.join("Neuer Ordner"));
        assert_eq!(b, dir.join("Neuer Ordner 2"));
        assert!(rename(&b, "Neuer Ordner").is_err());
        let c = rename(&b, "Projekte").unwrap();
        assert!(c.is_dir() && !b.exists());
        // Nur Großschreibung ändern ist erlaubt.
        let d = rename(&c, "projekte").unwrap();
        assert!(d.is_dir());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_and_cut_paste() {
        let dir = temp("paste");
        let src = dir.join("quelle");
        fs::create_dir_all(src.join("unter")).unwrap();
        fs::write(src.join("unter/datei.txt"), "hallo").unwrap();
        let dest = dir.join("ziel");
        fs::create_dir(&dest).unwrap();

        let copied = paste(std::slice::from_ref(&src), &dest, false).unwrap();
        assert_eq!(copied, [dest.join("quelle")]);
        assert_eq!(
            fs::read_to_string(dest.join("quelle/unter/datei.txt")).unwrap(),
            "hallo"
        );
        // Zweimal einfügen überschreibt nicht.
        let again = paste(std::slice::from_ref(&src), &dest, false).unwrap();
        assert_eq!(again, [dest.join("quelle 2")]);
        // Ordner in sich selbst geht nicht.
        assert!(paste(std::slice::from_ref(&src), &src.join("unter"), false).is_err());
        // Ausschneiden verschiebt.
        let moved = paste(std::slice::from_ref(&src), &dest, true).unwrap();
        assert_eq!(moved, [dest.join("quelle 3")]);
        assert!(!src.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clipboard_is_shared() {
        set_clip(Clip {
            paths: vec![PathBuf::from("/tmp/a")],
            cut: true,
        });
        assert!(clip().unwrap().cut);
        clear_clip();
        assert!(clip().is_none());
    }
}

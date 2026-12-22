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
/// Nimmt den Namen als `OsStr`, damit Namen mit ungültigem UTF-8 beim
/// Kopieren erhalten bleiben statt Ersatzzeichen zu bekommen.
pub fn unique_path(dir: &Path, name: impl AsRef<std::ffi::OsStr>) -> PathBuf {
    let name = Path::new(name.as_ref());
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    // Endung abtrennen, aber nicht bei versteckten Dateien wie `.zshrc`.
    let stem = name.file_stem().unwrap_or(name.as_os_str());
    let ext = name.extension();
    (2..)
        .map(|n| {
            let mut candidate = stem.to_os_string();
            candidate.push(format!(" {n}"));
            if let Some(ext) = ext {
                candidate.push(".");
                candidate.push(ext);
            }
            dir.join(candidate)
        })
        .find(|p| p.symlink_metadata().is_err())
        .expect("unendlich viele Kandidaten")
}

/// Dupliziert Dateien und Ordner neben sich als „name Kopie.ext“ (wie
/// der Finder), bei Bedarf mit Nummer. Gibt die neuen Pfade zurück.
pub fn duplicate(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut done = Vec::new();
    for src in paths {
        let result = src
            .parent()
            .ok_or_else(|| "Kein übergeordneter Ordner".to_owned())
            .and_then(|dir| {
                let target = unique_path(dir, copy_name(src));
                copy_recursive(src, &target)
                    .map(|()| target)
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok(target) => done.push(target),
            // Sagen, was schon kopiert ist, statt es still liegen zu lassen.
            Err(e) => {
                let name = src.file_name().unwrap_or_default().to_string_lossy();
                return Err(match done.len() {
                    0 => format!("„{name}“: {e}"),
                    n => format!("{n} von {} dupliziert, dann „{name}“: {e}", paths.len()),
                });
            }
        }
    }
    Ok(done)
}

/// „bericht.pdf“ → „bericht Kopie.pdf“, „Projekt“ → „Projekt Kopie“,
/// „.zshrc“ → „.zshrc Kopie“.
fn copy_name(path: &Path) -> std::ffi::OsString {
    let name = path.file_name().unwrap_or_default();
    let as_path = Path::new(name);
    let hidden_only = name.to_string_lossy().starts_with('.') && as_path.extension().is_none();
    // „x.tar.gz“ → „x Kopie.tar.gz“.
    let lossy = name.to_string_lossy();
    for double in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if !path.is_dir()
            && lossy.len() > double.len()
            && lossy.to_ascii_lowercase().ends_with(double)
        {
            let (stem, ext) = lossy.split_at(lossy.len() - double.len());
            return format!("{stem} Kopie{ext}").into();
        }
    }
    match (as_path.file_stem(), as_path.extension()) {
        (Some(stem), Some(ext)) if !path.is_dir() && !hidden_only => {
            let mut out = stem.to_os_string();
            out.push(" Kopie.");
            out.push(ext);
            out
        }
        _ => {
            let mut out = name.to_os_string();
            out.push(" Kopie");
            out
        }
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
    // Nur Groß-/Kleinschreibung geändert: Auf Laufwerken ohne
    // Unterscheidung (macOS, Windows) zeigt das Ziel auf dieselbe Datei,
    // das ist erlaubt. Auf Laufwerken mit Unterscheidung kann es aber eine
    // andere Datei sein, die rename sonst überschreiben würde.
    // Nur andere Schreibweise desselben Namens zählt als „dieselbe Datei“;
    // ein Hardlink unter anderem Namen ist ein anderer Eintrag.
    let case_only = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().to_lowercase() == new_name.to_lowercase());
    let same = case_only && same_file(path, &target);
    if target.symlink_metadata().is_ok() && !same {
        return Err(format!("„{new_name}“ gibt es hier schon"));
    }
    let result = if same {
        // Nur Schreibweise geändert, dieselbe Datei.
        fs::rename(path, &target)
    } else {
        rename_no_replace(path, &target)
    };
    result.map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => format!("„{new_name}“ gibt es hier schon"),
        _ => e.to_string(),
    })?;
    crate::tags::moved(path, &target);
    Ok(target)
}

/// Umbenennen, das ein vorhandenes Ziel nie ersetzt, auch wenn es erst
/// nach der Prüfung angelegt wurde (Linux: renameat2, macOS: renamex_np).
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let a = CString::new(from.as_os_str().as_bytes())?;
        let b = CString::new(to.as_os_str().as_bytes())?;
        #[cfg(target_os = "linux")]
        // SAFETY: Zwei gültige, nullterminierte Pfade.
        let rc = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(target_os = "macos")]
        // SAFETY: Zwei gültige, nullterminierte Pfade.
        let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        // Dateisysteme ohne diese Funktion: unten wie bisher.
        if !matches!(
            err.raw_os_error(),
            Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
        ) {
            return Err(err);
        }
    }
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    fs::rename(from, to)
}

/// Kopiert oder verschiebt `sources` nach `dest_dir`. Gleichnamige Ziele
/// werden nicht überschrieben, sondern bekommen einen freien Namen.
/// Gibt die neuen Pfade zurück.
pub fn paste(sources: &[PathBuf], dest_dir: &Path, cut: bool) -> Result<Vec<PathBuf>, String> {
    let mut done = Vec::new();
    for src in sources {
        let os_name = src
            .file_name()
            .ok_or_else(|| format!("{}: kein Dateiname", src.display()))?;
        // Nur für Meldungen; der echte Name bleibt Byte für Byte erhalten.
        let name = os_name.to_string_lossy().into_owned();
        if src.is_dir() && inside(dest_dir, src) {
            return Err(format!(
                "„{name}“ kann nicht in sich selbst eingefügt werden"
            ));
        }
        if cut && src.parent() == Some(dest_dir) {
            // Ausschneiden und am selben Ort einfügen: nichts zu tun.
            done.push(src.clone());
            continue;
        }
        // Legt jemand den freien Namen gleichzeitig an (z. B. ein zweites
        // Einfügen), gilt der nächste freie Name; überschrieben oder
        // gelöscht wird dabei nie etwas Fremdes.
        let mut attempt = 0;
        let target = loop {
            let target = unique_path(dest_dir, os_name);
            let result = if cut {
                move_path(src, &target)
            } else {
                copy_recursive(src, &target)
            };
            match result {
                Ok(()) => break target,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 20 => {
                    attempt += 1;
                }
                Err(e) => return Err(format!("{name}: {e}")),
            }
        };
        if cut {
            crate::tags::moved(src, &target);
        }
        done.push(target);
    }
    Ok(done)
}

/// Zeigen beide Pfade auf dieselbe Datei (gleiches Gerät und Inode)?
#[cfg(unix)]
pub fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (a.symlink_metadata(), b.symlink_metadata()) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

/// Zeigen beide Pfade auf dieselbe Datei? Ohne Inode über den
/// aufgelösten Pfad (Windows unterscheidet Groß-/Kleinschreibung nicht).
#[cfg(not(unix))]
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
        _ => false,
    }
}

/// Liegt `dir` in `folder` oder ist es `folder` selbst? Prüft aufgelöste
/// Pfade und jede Stufe einzeln, damit Symlinks und andere Schreibweisen
/// („ordner“ statt „Ordner“) nicht durchrutschen.
fn inside(dir: &Path, folder: &Path) -> bool {
    let dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let folder_real = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    if dir.starts_with(&folder_real) {
        return true;
    }
    dir.ancestors().any(|a| same_file(a, &folder_real))
}

/// Verschiebt. Nur über Laufwerksgrenzen hinweg wird kopiert und danach
/// gelöscht; jeder andere Fehler (z. B. fehlende Rechte) wird gemeldet,
/// ohne etwas anzufassen.
fn move_path(src: &Path, target: &Path) -> io::Result<()> {
    // Wie beim Umbenennen: ein inzwischen vorhandenes Ziel nie ersetzen.
    match rename_no_replace(src, target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_recursive(src, target)?;
            remove_copied(src, target)
        }
        Err(e) => Err(e),
    }
}

/// Löscht in `src` nur, was nach `target` kopiert wurde. Was während des
/// Kopierens neu dazukam, bleibt samt Ordner stehen.
fn remove_copied(src: &Path, target: &Path) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    if !meta.is_dir() {
        return fs::remove_file(src);
    }
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let copied = target.join(entry.file_name());
        if copied.symlink_metadata().is_ok() {
            remove_copied(&entry.path(), &copied)?;
        }
    }
    // Schlägt fehl, wenn neue Einträge dazukamen: Dann bleibt der Ordner.
    let _ = fs::remove_dir(src);
    Ok(())
}

/// Kopiert Dateien und Ordner rekursiv. Symbolische Links werden als Links
/// kopiert, nicht verfolgt (sonst drohen Schleifen). Schlägt das Kopieren
/// fehl, wird das unvollständige Ziel wieder entfernt.
pub fn copy_recursive(src: &Path, target: &Path) -> io::Result<()> {
    let mut created = false;
    let result = copy_inner(src, target, &mut created);
    // Nur aufräumen, was dieser Aufruf selbst angelegt hat. Scheiterte
    // schon das Anlegen (Ziel gibt es inzwischen), gehört es jemand anderem.
    if result.is_err() && created {
        let _ = match target.symlink_metadata() {
            Ok(m) if m.is_dir() => fs::remove_dir_all(target),
            Ok(_) => fs::remove_file(target),
            Err(_) => Ok(()),
        };
    }
    result
}

/// `created` wird gesetzt, sobald das oberste Ziel angelegt ist.
fn copy_inner(src: &Path, target: &Path, created: &mut bool) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        let link = fs::read_link(src)?;
        symlink(&link, target)?;
        *created = true;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir(target)?;
        *created = true;
        // Während des Kopierens nur für den Besitzer offen, danach die
        // Rechte des Originals: ein privater Ordner bleibt privat, ein
        // schreibgeschützter lässt sich trotzdem füllen.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(target, fs::Permissions::from_mode(0o700))?;
        }
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_inner(&entry.path(), &target.join(entry.file_name()), created)?;
        }
        fs::set_permissions(target, meta.permissions())?;
        return Ok(());
    }
    if !meta.is_file() {
        // Pipes, Sockets und Geräte: Lesen könnte ewig blockieren.
        return Err(io::Error::other(format!(
            "{}: Sonderdatei wird nicht kopiert",
            src.display()
        )));
    }
    // create_new: nie eine Datei überschreiben, die inzwischen jemand
    // anderes unter diesem Namen angelegt hat.
    let mut from = fs::File::open(src)?;
    let mut to = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    *created = true;
    io::copy(&mut from, &mut to)?;
    to.set_permissions(meta.permissions())?;
    copy_quarantine(src, target);
    Ok(())
}

/// Übernimmt unter macOS das Quarantäne-Merkmal: Eine Kopie einer Datei
/// aus dem Internet soll beim Öffnen genauso nachfragen.
#[cfg(target_os = "macos")]
fn copy_quarantine(src: &Path, target: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (Ok(src), Ok(target), Ok(name)) = (
        CString::new(src.as_os_str().as_bytes()),
        CString::new(target.as_os_str().as_bytes()),
        CString::new("com.apple.quarantine"),
    ) else {
        return;
    };
    let mut value = [0u8; 512];
    // SAFETY: gültige, nullterminierte Pfade; der Puffer hat die
    // angegebene Länge.
    let len = unsafe {
        libc::getxattr(
            src.as_ptr(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if len > 0 {
        // SAFETY: wie oben; `len` Bytes des Puffers sind gefüllt.
        unsafe {
            libc::setxattr(
                target.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                len as usize,
                0,
                0,
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn copy_quarantine(_src: &Path, _target: &Path) {}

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
    fn duplizieren_wie_finder() {
        let dir = temp("dup");
        fs::write(dir.join("bericht.pdf"), b"x").unwrap();
        fs::write(dir.join(".zshrc"), b"y").unwrap();
        fs::create_dir_all(dir.join("Projekt.v2/sub")).unwrap();
        fs::write(dir.join("Projekt.v2/sub/f"), b"z").unwrap();
        let done = duplicate(&[
            dir.join("bericht.pdf"),
            dir.join(".zshrc"),
            dir.join("Projekt.v2"),
        ])
        .unwrap();
        assert_eq!(
            done,
            [
                dir.join("bericht Kopie.pdf"),
                dir.join(".zshrc Kopie"),
                dir.join("Projekt.v2 Kopie"),
            ]
        );
        assert_eq!(fs::read(dir.join("Projekt.v2 Kopie/sub/f")).unwrap(), b"z");
        fs::write(dir.join("x.tar.gz"), b"t").unwrap();
        assert_eq!(
            duplicate(&[dir.join("x.tar.gz")]).unwrap(),
            [dir.join("x Kopie.tar.gz")]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::create_dir(dir.join("privat")).unwrap();
            fs::set_permissions(dir.join("privat"), fs::Permissions::from_mode(0o700)).unwrap();
            let copy = duplicate(&[dir.join("privat")]).unwrap();
            let mode = fs::metadata(&copy[0]).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        // Noch einmal: Nummer statt Überschreiben.
        let again = duplicate(&[dir.join("bericht.pdf")]).unwrap();
        assert_eq!(again, [dir.join("bericht Kopie 2.pdf")]);
        let _ = fs::remove_dir_all(&dir);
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

    #[cfg(unix)]
    #[test]
    fn rename_never_overwrites_other_case() {
        let dir = temp("case");
        fs::write(dir.join("bericht.txt"), "klein").unwrap();
        fs::write(dir.join("Bericht.txt"), "groß").unwrap();
        // Zwei verschiedene Dateien (Laufwerk unterscheidet Groß/klein):
        // Umbenennen muss scheitern, statt eine zu überschreiben.
        if !same_file(&dir.join("bericht.txt"), &dir.join("Bericht.txt")) {
            assert!(rename(&dir.join("bericht.txt"), "Bericht.txt").is_err());
            assert_eq!(fs::read_to_string(dir.join("Bericht.txt")).unwrap(), "groß");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn no_paste_into_itself_via_symlink() {
        let dir = temp("self");
        let folder = dir.join("Ordner");
        fs::create_dir_all(folder.join("innen")).unwrap();
        std::os::unix::fs::symlink(folder.join("innen"), dir.join("abkuerzung")).unwrap();
        assert!(
            paste(
                std::slice::from_ref(&folder),
                &dir.join("abkuerzung"),
                false
            )
            .is_err()
        );
        assert!(paste(std::slice::from_ref(&folder), &dir.join("abkuerzung"), true).is_err());
        assert!(folder.join("innen").is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_refused_and_cleaned_up() {
        let dir = temp("fifo");
        let src = dir.join("quelle");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), "a").unwrap();
        let status = std::process::Command::new("mkfifo")
            .arg(src.join("pipe"))
            .status();
        if status.is_ok_and(|s| s.success()) {
            let target = dir.join("ziel");
            assert!(copy_recursive(&src, &target).is_err());
            // Keine halbe Kopie bleibt liegen.
            assert!(target.symlink_metadata().is_err());
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_refuses_existing_target() {
        let dir = temp("noreplace");
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("b.txt"), "b").unwrap();
        let err = rename_no_replace(&dir.join("a.txt"), &dir.join("b.txt")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "b");
        rename_no_replace(&dir.join("a.txt"), &dir.join("c.txt")).unwrap();
        assert!(dir.join("c.txt").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_copy_keeps_foreign_target() {
        let dir = temp("foreign");
        fs::create_dir_all(dir.join("quelle")).unwrap();
        fs::write(dir.join("quelle/a.txt"), "neu").unwrap();
        // Jemand hat das Ziel inzwischen angelegt, mit eigenem Inhalt.
        fs::create_dir_all(dir.join("ziel")).unwrap();
        fs::write(dir.join("ziel/fremd.txt"), "fremd").unwrap();
        let err = copy_recursive(&dir.join("quelle"), &dir.join("ziel")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read_to_string(dir.join("ziel/fremd.txt")).unwrap(),
            "fremd"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rename_onto_hardlink_is_refused() {
        let dir = temp("hardlink");
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::hard_link(dir.join("a.txt"), dir.join("b.txt")).unwrap();
        assert!(rename(&dir.join("a.txt"), "b.txt").is_err());
        assert!(dir.join("a.txt").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Linux erlaubt beliebige Bytes in Namen (macOS nicht).
    #[cfg(target_os = "linux")]
    #[test]
    fn invalid_utf8_names_survive_paste() {
        use std::os::unix::ffi::OsStrExt;
        let dir = temp("utf8");
        let name = std::ffi::OsStr::from_bytes(b"bild\xff.txt");
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::create_dir_all(dir.join("b")).unwrap();
        fs::write(dir.join("a").join(name), "x").unwrap();
        fs::write(dir.join("b").join(name), "y").unwrap();
        let done = paste(&[dir.join("a").join(name)], &dir.join("b"), false).unwrap();
        use std::os::unix::ffi::OsStringExt;
        let expected = std::ffi::OsString::from_vec(b"bild\xff 2.txt".to_vec());
        assert_eq!(done, [dir.join("b").join(&expected)]);
        fs::remove_dir_all(&dir).unwrap();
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

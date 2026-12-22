//! ZIP-Archive: Inhalt für die Vorschau auflisten und sicher entpacken.
//!
//! Beim Entpacken werden nur Pfade angelegt, die im Zielordner bleiben
//! (kein „Zip-Slip“ über `..` oder absolute Pfade), symbolische Links
//! werden übersprungen, und Anzahl und Gesamtgröße sind begrenzt, damit
//! ein präpariertes Archiv („Zip-Bombe“) die Platte nicht füllt.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::explorer::format_size;
use crate::fileops;

/// Höchstens so viele Einträge werden entpackt.
const MAX_ENTRIES: usize = 100_000;
/// Höchstens so viele Bytes werden insgesamt entpackt.
const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;
/// So viele Einträge zeigt die Vorschau.
const PREVIEW_ENTRIES: usize = 300;

/// Ist das eine ZIP-Datei (nach der Endung)?
pub fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Höchstens so viele Einträge zählt die Vorschau für die Summen.
const PREVIEW_COUNT: usize = 20_000;

/// Inhaltsverzeichnis als Text für die Vorschau. `wanted` meldet, ob die
/// Vorschau noch gebraucht wird; sonst bricht das Auflisten ab.
pub fn listing(path: &Path, wanted: &dyn Fn() -> bool) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Kein gültiges ZIP: {e}"))?;
    let mut files = 0usize;
    let mut total = 0u64;
    let mut lines = Vec::new();
    // Sehr große Archive nur anzählen: Summen über alle Einträge kosten
    // sonst Zeit und Speicher, ohne dass man sie sieht.
    let counted = zip.len().min(PREVIEW_COUNT);
    for i in 0..counted {
        if i % 512 == 0 && !wanted() {
            return Err("abgebrochen".to_owned());
        }
        let entry = zip.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
        if !entry.is_dir() {
            files += 1;
            total = total.saturating_add(entry.size());
        }
        if lines.len() < PREVIEW_ENTRIES {
            lines.push(if entry.is_dir() {
                name
            } else {
                format!("{name}  ({})", format_size(entry.size()))
            });
        }
    }
    let mut text = if counted < zip.len() {
        format!(
            "ZIP-Archiv: {} Einträge (zu viele zum Zählen der Größe)\n\n",
            zip.len()
        )
    } else {
        format!(
            "ZIP-Archiv: {files} Dateien, entpackt {}\n\n",
            format_size(total)
        )
    };
    text.push_str(&lines.join("\n"));
    if zip.len() > PREVIEW_ENTRIES {
        text.push_str(&format!("\n… und {} weitere", zip.len() - PREVIEW_ENTRIES));
    }
    Ok(text)
}

/// Entpackt `path` in einen neuen Ordner daneben (Name des Archivs ohne
/// Endung, bei Bedarf mit Nummer). Gibt den neuen Ordner zurück. Schlägt
/// etwas fehl, wird der halb entpackte Ordner wieder entfernt.
pub fn extract(path: &Path) -> Result<PathBuf, String> {
    let dir = path.parent().ok_or("Kein übergeordneter Ordner")?;
    let stem = path.file_stem().ok_or("Kein Dateiname")?;
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Kein gültiges ZIP: {e}"))?;
    if zip.len() > MAX_ENTRIES {
        return Err(format!(
            "Zu viele Einträge ({}), höchstens {MAX_ENTRIES}",
            zip.len()
        ));
    }
    // Liegt alles in einem einzigen Ordner (häufig), wird dieser Ordner
    // selbst ausgepackt statt „Projekt/Projekt/…“ (wie im Finder).
    let root = single_root(&mut zip);
    let name = root.as_deref().map_or(stem, std::ffi::OsStr::new);
    // Ordner exklusiv anlegen; gibt es den Namen inzwischen, nächster Name.
    // Nur ein Ordner, den dieser Aufruf selbst angelegt hat, darf später
    // beim Aufräumen gelöscht werden.
    let mut created = None;
    for _ in 0..20 {
        let candidate = fileops::unique_path(dir, name);
        match fs::create_dir(&candidate) {
            Ok(()) => {
                created = Some(candidate);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    let target = created.ok_or("Kein freier Ordnername zum Entpacken gefunden")?;
    let result = extract_into(&mut zip, &target, root.as_deref());
    if let Err(err) = result {
        // Der Ordner ist eben erst entstanden, alles darin stammt von uns.
        let _ = fs::remove_dir_all(&target);
        return Err(err);
    }
    Ok(target)
}

/// Gemeinsamer oberster Ordner aller Einträge, falls es genau einen gibt.
fn single_root(zip: &mut zip::ZipArchive<fs::File>) -> Option<String> {
    let mut root: Option<String> = None;
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i).ok()?;
        let path = entry.enclosed_name()?;
        let mut parts = path.components();
        let first = parts.next()?.as_os_str().to_str()?.to_owned();
        // Eine Datei ganz oben: kein gemeinsamer Ordner.
        if parts.next().is_none() && !entry.is_dir() {
            return None;
        }
        match &root {
            Some(r) if *r != first => return None,
            Some(_) => {}
            None => root = Some(first),
        }
    }
    root
}

/// Legt die Ordner `relative` unterhalb von `target` Stück für Stück an.
/// Ein vorhandener Teil muss ein echter Ordner sein, nie ein Link: Tauscht
/// ein anderes Programm währenddessen einen Ordner gegen einen Link aus,
/// bricht das Entpacken ab, statt außerhalb des Ziels zu schreiben.
fn make_dirs(target: &Path, relative: &Path) -> io::Result<()> {
    let mut current = target.to_path_buf();
    for part in relative.components() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "{} ist kein Ordner",
                    current.display()
                )));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => match fs::create_dir(&current) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(&current)?;
                    if !meta.is_dir() || meta.file_type().is_symlink() {
                        return Err(io::Error::other("Ordner wurde ausgetauscht"));
                    }
                }
                Err(e) => return Err(e),
            },
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Liegt `path` (nach Auflösen aller Links) noch im Zielordner?
fn inside(base: &Path, path: &Path) -> bool {
    path.canonicalize().is_ok_and(|p| p.starts_with(base))
}

fn extract_into(
    zip: &mut zip::ZipArchive<fs::File>,
    target: &Path,
    strip: Option<&str>,
) -> Result<(), String> {
    let base = target.canonicalize().map_err(|e| e.to_string())?;
    let mut written = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let shown = entry.name().map(|n| n.into_owned()).unwrap_or_default();
        // enclosed_name lehnt `..`, absolute Pfade und Laufwerksbuchstaben ab.
        let Some(relative) = entry.enclosed_name() else {
            return Err(format!("Unsicherer Pfad im Archiv: {shown}"));
        };
        let relative = match strip {
            Some(root) => relative
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .unwrap_or(relative),
            None => relative,
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let out = target.join(&relative);
        if entry.is_symlink() {
            continue;
        }
        if entry.is_dir() {
            make_dirs(target, &relative).map_err(|e| format!("{shown}: {e}"))?;
            continue;
        }
        if let Some(parent) = relative.parent() {
            make_dirs(target, parent).map_err(|e| format!("{shown}: {e}"))?;
        }
        let parent = out.parent().unwrap_or(target);
        if !inside(&base, parent) {
            return Err(format!("{shown}: Ziel liegt außerhalb des Ordners"));
        }
        // Eine Datei darf nie durch einen Link aus einem früheren Eintrag
        // nach außen schreiben: create_new legt nur neue Dateien an, und
        // Links werden oben gar nicht erst erzeugt.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&out)
            .map_err(|e| format!("{shown}: {e}"))?;
        let remaining = MAX_TOTAL - written;
        let copied = io::copy(&mut (&mut entry).take(remaining + 1), &mut file)
            .map_err(|e| format!("{shown}: {e}"))?;
        written += copied;
        if written > MAX_TOTAL {
            return Err(format!(
                "Archiv entpackt größer als {}, abgebrochen",
                format_size(MAX_TOTAL)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rusty-zip-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn entpackt_neben_das_archiv() {
        let dir = temp("ok");
        let archive = dir.join("Fotos.zip");
        make_zip(&archive, &[("a.txt", b"eins"), ("unter/b.txt", b"zwei")]);
        let single = dir.join("Paket.zip");
        make_zip(
            &single,
            &[("Projekt/a.txt", b"x"), ("Projekt/docs/b.md", b"y")],
        );
        let out = extract(&single).unwrap();
        assert_eq!(out, dir.join("Projekt"));
        assert_eq!(fs::read_to_string(out.join("docs/b.md")).unwrap(), "y");
        assert!(
            listing(&archive, &|| true)
                .unwrap()
                .starts_with("ZIP-Archiv: 2 Dateien")
        );
        let out = extract(&archive).unwrap();
        assert_eq!(out, dir.join("Fotos"));
        assert_eq!(fs::read_to_string(out.join("unter/b.txt")).unwrap(), "zwei");
        // Zweites Mal: freier Name.
        assert_eq!(extract(&archive).unwrap(), dir.join("Fotos 2"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn zip_slip_wird_abgelehnt() {
        let dir = temp("slip");
        let archive = dir.join("boese.zip");
        make_zip(&archive, &[("ok.txt", b"x"), ("../../entkommen.txt", b"y")]);
        assert!(extract(&archive).unwrap_err().contains("Unsicherer Pfad"));
        assert!(!dir.join("entkommen.txt").exists());
        assert!(!dir.parent().unwrap().join("entkommen.txt").exists());
        // Halb entpackter Ordner ist wieder weg.
        assert!(!dir.join("boese").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn ordner_anlegen_folgt_keinem_link() {
        let dir = temp("link");
        let outside = temp("draussen");
        fs::create_dir(dir.join("ziel")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("ziel/a")).unwrap();
        // Ein ausgetauschter Zwischenordner (Link) bricht ab.
        assert!(make_dirs(&dir.join("ziel"), Path::new("a/b")).is_err());
        assert!(!outside.join("b").exists());
        make_dirs(&dir.join("ziel"), Path::new("c/d")).unwrap();
        assert!(dir.join("ziel/c/d").is_dir());
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }
}

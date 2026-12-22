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

/// Packt `paths` (Dateien und Ordner aus demselben Ordner) in ein neues
/// ZIP daneben: „name.zip“ für einen Eintrag, sonst „Archiv.zip“.
/// Symbolische Links werden als Links gespeichert (Mac-Apps bleiben
/// intakt), Sonderdateien (Pipes, Sockets, Geräte) übersprungen. Bricht
/// das Packen ab, bleibt keine halbe Datei liegen. Gibt das Archiv und
/// die Zahl übersprungener Sonderdateien zurück.
pub fn compress(paths: &[PathBuf]) -> Result<(PathBuf, usize), String> {
    let first = paths.first().ok_or("Nichts ausgewählt")?;
    let dir = first.parent().ok_or("Kein übergeordneter Ordner")?;
    let name = match paths {
        [one] => format!(
            "{}.zip",
            one.file_name()
                .map_or("Archiv".into(), |n| n.to_string_lossy())
        ),
        _ => "Archiv.zip".to_owned(),
    };
    // Teildatei mit kurzem Namen (lange Namen scheitern sonst schon hier),
    // exklusiv und zunächst nur für den Besitzer lesbar.
    let mut opened = None;
    for n in 0..20 {
        let part = dir.join(format!(".rusty-zip-{}-{n}.part", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&part) {
            Ok(file) => {
                opened = Some((part, file));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    let (part, file) = opened.ok_or("Kein freier Name für die Teildatei")?;
    let result = (|| {
        let mut zip = zip::ZipWriter::new(io::BufWriter::new(file));
        let mut budget = Budget::default();
        for path in paths {
            let base = path
                .file_name()
                .ok_or("Eintrag ohne Namen")?
                .to_string_lossy()
                .into_owned();
            add_to_zip(&mut zip, path, &base, &mut budget)?;
        }
        let mut out = zip.finish().map_err(|e| e.to_string())?;
        io::Write::flush(&mut out).map_err(|e| e.to_string())?;
        let file = out.into_inner().map_err(|e| e.to_string())?;
        // Nur wenn alles Gepackte für andere lesbar war, darf es das
        // Archiv auch sein.
        #[cfg(unix)]
        if !budget.private {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o644))
                .map_err(|e| e.to_string())?;
        }
        file.sync_all().map_err(|e| e.to_string())?;
        Ok::<_, String>(budget.skipped)
    })();
    let skipped = match result {
        Ok(skipped) => skipped,
        Err(e) => {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
    };
    for _ in 0..20 {
        let target = fileops::unique_path(dir, &name);
        // Umbenennen, das nie ersetzt (auch auf exFAT ohne harte Links).
        match fileops::rename_no_replace(&part, &target) {
            Ok(()) => return Ok((target, skipped)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                let _ = fs::remove_file(&part);
                return Err(e.to_string());
            }
        }
    }
    let _ = fs::remove_file(&part);
    Err("Kein freier Name für das Archiv".into())
}

/// Zählt beim Packen mit, damit ein riesiger Ordner nicht endlos läuft.
#[derive(Default)]
struct Budget {
    entries: usize,
    bytes: u64,
    skipped: usize,
    /// Mindestens ein Eintrag war für andere Benutzer nicht lesbar.
    private: bool,
}

/// Änderungszeit als ZIP-Zeitstempel (Ortszeit, wie Finder und zip).
fn zip_time(meta: &fs::Metadata) -> Option<zip::DateTime> {
    let secs = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let local = secs + crate::downloads::local_offset(secs);
    let (days, rest) = (local.div_euclid(86_400), local.rem_euclid(86_400));
    // Tage seit 1970 in ein Datum (Howard Hinnant, civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    zip::DateTime::from_date_and_time(
        u16::try_from(year).ok()?,
        month as u8,
        day as u8,
        (rest / 3600) as u8,
        (rest / 60 % 60) as u8,
        (rest % 60) as u8,
    )
    .ok()
}

fn add_to_zip<W: io::Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    path: &Path,
    name: &str,
    budget: &mut Budget,
) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{name}: {e}"))?;
    budget.entries += 1;
    if budget.entries > MAX_ENTRIES {
        return Err(format!("Zu viele Einträge, höchstens {MAX_ENTRIES}"));
    }
    let mut options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    if let Some(time) = zip_time(&meta) {
        options = options.last_modified_time(time);
    }
    if meta.file_type().is_symlink() {
        // Als Link speichern; Rustys Entpacken legt Links ohnehin nicht an.
        let target = fs::read_link(path).map_err(|e| format!("{name}: {e}"))?;
        zip.add_symlink(name, target.to_string_lossy(), options)
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o044 == 0 {
            budget.private = true;
        }
        options = options.unix_permissions(mode & 0o7777);
    }
    if meta.is_dir() {
        zip.add_directory(format!("{name}/"), options)
            .map_err(|e| e.to_string())?;
        // Lesefehler abbrechen statt ein unvollständiges Archiv als Erfolg
        // zu melden.
        let mut children = Vec::new();
        for child in fs::read_dir(path).map_err(|e| format!("{name}: {e}"))? {
            let child = child.map_err(|e| format!("{name}: {e}"))?;
            children.push(child.file_name());
            if children.len() > MAX_ENTRIES {
                return Err(format!("Zu viele Einträge, höchstens {MAX_ENTRIES}"));
            }
        }
        children.sort();
        for child in children {
            let child_name = format!("{name}/{}", child.to_string_lossy());
            add_to_zip(zip, &path.join(&child), &child_name, budget)?;
        }
        return Ok(());
    }
    if !meta.is_file() {
        // Pipes, Sockets, Geräte: Lesen könnte ewig warten.
        budget.skipped += 1;
        return Ok(());
    }
    // Ohne Links zu folgen und ohne an einer Pipe zu warten öffnen, dann
    // prüfen, ob es wirklich noch eine normale Datei ist (jemand könnte sie
    // inzwischen gegen einen Link getauscht haben).
    let mut open = fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = open.open(path).map_err(|e| format!("{name}: {e}"))?;
    let opened = file.metadata().map_err(|e| format!("{name}: {e}"))?;
    if !opened.is_file() {
        budget.skipped += 1;
        return Ok(());
    }
    budget.bytes = budget.bytes.saturating_add(opened.len());
    if budget.bytes > MAX_TOTAL {
        return Err(format!("Zu groß, höchstens {}", format_size(MAX_TOTAL)));
    }
    let options = options.large_file(opened.len() >= u64::from(u32::MAX));
    zip.start_file(name, options).map_err(|e| e.to_string())?;
    // Nicht mehr lesen als beim Öffnen da war: eine wachsende Datei
    // umginge sonst die Grenze.
    let mut limited = io::Read::take(file, opened.len());
    io::copy(&mut limited, zip).map_err(|e| format!("{name}: {e}"))?;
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

    #[test]
    fn packen_und_entpacken() {
        let dir = temp("pack");
        fs::create_dir_all(dir.join("Projekt/src")).unwrap();
        fs::write(dir.join("Projekt/src/main.rs"), b"fn main() {}").unwrap();
        fs::write(dir.join("Projekt/Lies mich.md"), "Grüße".as_bytes()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::os::unix::fs::symlink("/etc/passwd", dir.join("Projekt/link")).unwrap();
            // Eine Pipe darf das Packen nicht aufhalten.
            let fifo =
                std::ffi::CString::new(dir.join("Projekt/pipe").to_str().unwrap().as_bytes())
                    .unwrap();
            // SAFETY: gültiger, nullterminierter Pfad.
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            fs::set_permissions(dir.join("Projekt/src"), fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let (zip, skipped) = compress(&[dir.join("Projekt")]).unwrap();
        assert_eq!(zip, dir.join("Projekt.zip"));
        assert_eq!(skipped, usize::from(cfg!(unix)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Privates im Archiv: Archiv nur für den Besitzer.
            let mode = fs::metadata(&zip).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
            // Der Link steht als Link im Archiv, mit Datum statt 1980.
            let mut archive = zip::ZipArchive::new(fs::File::open(&zip).unwrap()).unwrap();
            let link = archive.by_name("Projekt/link").unwrap();
            assert!(link.is_symlink());
            assert!(link.last_modified().is_some_and(|t| t.year() > 2000));
        }
        // Kein Rest der Teildatei.
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!names.iter().any(|n| n.ends_with(".part")), "{names:?}");
        // Ein zweites Mal ersetzt nichts.
        let (again, _) = compress(&[dir.join("Projekt")]).unwrap();
        assert_eq!(again, dir.join("Projekt 2.zip"));
        // Entpacken ergibt denselben Inhalt.
        fs::rename(dir.join("Projekt"), dir.join("Original")).unwrap();
        let out = extract(&zip).unwrap();
        assert_eq!(fs::read(out.join("src/main.rs")).unwrap(), b"fn main() {}");
        assert_eq!(
            fs::read_to_string(out.join("Lies mich.md")).unwrap(),
            "Grüße"
        );
        assert!(out.join("link").symlink_metadata().is_err());
        // Mehrere Einträge: Archiv.zip.
        fs::write(dir.join("a.txt"), b"a").unwrap();
        fs::write(dir.join("b.txt"), b"b").unwrap();
        let (many, _) = compress(&[dir.join("a.txt"), dir.join("b.txt")]).unwrap();
        assert_eq!(many, dir.join("Archiv.zip"));
        let _ = fs::remove_dir_all(&dir);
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

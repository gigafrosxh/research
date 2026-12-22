//! Schreibt Dateien wie Verlauf und Tags in einem eigenen Thread, damit
//! große Dateien oder langsame Laufwerke das Fenster nicht anhalten.
//!
//! Alle Aufträge laufen über einen einzigen Thread und damit in der
//! Reihenfolge, in der sie abgeschickt wurden: Ein älterer Stand kann einen
//! neueren nie überschreiben. Jeder Auftrag wird in eine eindeutige
//! temporäre Datei geschrieben und dann umbenannt.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};

struct Job {
    path: PathBuf,
    bytes: Vec<u8>,
}

static WRITER: Mutex<Option<Sender<Job>>> = Mutex::new(None);
/// Zweites Fenster: nichts schreiben, sonst überschreiben sich zwei
/// laufende Rusty gegenseitig Verlauf und Tags.
static READONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Offene Sperrdatei der laufenden Instanz (bleibt bis zum Ende offen).
static LOCK: std::sync::OnceLock<fs::File> = std::sync::OnceLock::new();

/// Beansprucht das Datenverzeichnis für diese Instanz. `false`, wenn schon
/// ein anderes Rusty läuft: Dann schreibt diese Instanz nichts.
pub fn claim_instance(dir: &Path) -> bool {
    let _ = fs::create_dir_all(dir);
    let file = match fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"))
    {
        Ok(file) => file,
        // Ohne Sperrdatei (z. B. schreibgeschützt) lieber normal laufen.
        Err(_) => return true,
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = LOCK.set(file);
            true
        }
        Err(fs::TryLockError::WouldBlock) => {
            READONLY.store(true, Ordering::Relaxed);
            false
        }
        Err(fs::TryLockError::Error(_)) => true,
    }
}

/// Läuft schon ein anderes Rusty (diese Instanz speichert nichts)?
pub fn readonly() -> bool {
    READONLY.load(Ordering::Relaxed)
}
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Schreibt `bytes` atomar nach `path`: eindeutige temporäre Datei,
/// `sync_all`, dann umbenennen.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Gibt eine Datei zum Schreiben im Hintergrund ab. Fehler landen im
/// Protokoll; die Daten im Speicher bleiben gültig und werden beim
/// nächsten Speichern erneut geschrieben.
pub fn save_later(path: PathBuf, bytes: Vec<u8>) {
    if readonly() {
        return;
    }
    let mut guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let tx = guard.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for job in rx {
                if let Err(e) = write_atomic(&job.path, &job.bytes) {
                    eprintln!("Rusty: {} nicht gespeichert: {e}", job.path.display());
                }
            }
        });
        tx
    });
    if let Err(mpsc::SendError(job)) = tx.send(Job { path, bytes }) {
        // Thread weg (sollte nicht passieren): direkt schreiben.
        let _ = write_atomic(&job.path, &job.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_in_order() {
        let dir = std::env::temp_dir().join(format!("rusty-store-{}", std::process::id()));
        let path = dir.join("daten.json");
        for i in 0..50 {
            save_later(path.clone(), format!("{i}").into_bytes());
        }
        // Warten, bis der Thread fertig ist.
        for _ in 0..200 {
            if fs::read_to_string(&path).ok().as_deref() == Some("49") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "49");
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
        fs::remove_dir_all(&dir).unwrap();
    }
}

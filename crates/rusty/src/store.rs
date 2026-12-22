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

enum Job {
    Write {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    /// Meldet sich, sobald alles davor geschrieben ist.
    Flush(Sender<()>),
}

static WRITER: Mutex<Option<Sender<Job>>> = Mutex::new(None);
/// Dateien, deren letztes Schreiben scheiterte; siehe [`take_failed`].
static FAILED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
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
        Err(e) => {
            eprintln!(
                "Rusty: Sperrdatei nicht angelegt ({e}), zwei Fenster könnten sich überschreiben"
            );
            return true;
        }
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
        Err(fs::TryLockError::Error(e)) => {
            eprintln!("Rusty: Sperre nicht möglich ({e}), zwei Fenster könnten sich überschreiben");
            true
        }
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
    send(Job::Write { path, bytes });
}

fn send(job: Job) {
    let mut guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let tx = guard.get_or_insert_with(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for job in rx {
                match job {
                    Job::Write { path, bytes } => write_logged(&path, &bytes),
                    Job::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        tx
    });
    if let Err(mpsc::SendError(job)) = tx.send(job) {
        // Thread weg (sollte nicht passieren): direkt erledigen.
        match job {
            Job::Write { path, bytes } => write_logged(&path, &bytes),
            Job::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

fn write_logged(path: &Path, bytes: &[u8]) {
    let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    match write_atomic(path, bytes) {
        Ok(()) => failed.retain(|p| p != path),
        Err(e) => {
            eprintln!("Rusty: {} nicht gespeichert: {e}", path.display());
            if !failed.iter().any(|p| p == path) {
                failed.push(path.to_path_buf());
            }
        }
    }
}

/// Scheiterte das letzte Schreiben von `path`? Setzt die Meldung zurück;
/// der Aufrufer schreibt dann erneut.
pub fn take_failed(path: &Path) -> bool {
    let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    let before = failed.len();
    failed.retain(|p| p != path);
    failed.len() != before
}

/// Wartet, bis alles bisher Abgegebene geschrieben ist (höchstens
/// `timeout`). Beim Beenden, damit der Thread nicht mit dem Programm endet.
pub fn flush(timeout: std::time::Duration) {
    let (tx, rx) = mpsc::channel();
    send(Job::Flush(tx));
    if rx.recv_timeout(timeout).is_err() {
        eprintln!("Rusty: Speichern beim Beenden dauerte zu lange");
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
        flush(std::time::Duration::from_secs(10));
        assert!(!take_failed(&path));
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

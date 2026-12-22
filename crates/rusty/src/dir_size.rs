//! Größe von Ordnern im Hintergrund berechnen.
//!
//! Symbolische Links werden nicht verfolgt, Hardlinks (gleiche Datei unter
//! mehreren Namen) nur einmal gezählt. Der Zwischenstand ist jederzeit
//! abrufbar, damit der Explorer den Fortschritt zeigen kann.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui;

/// Zwischenstand oder Ergebnis einer Berechnung.
#[derive(Default)]
pub struct Progress {
    pub bytes: AtomicU64,
    pub files: AtomicU64,
    pub done: AtomicBool,
    /// Ordner, die nicht gelesen werden konnten (fehlende Rechte).
    pub skipped: AtomicU64,
    stop: AtomicBool,
}

impl Progress {
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
    pub fn files(&self) -> u64 {
        self.files.load(Ordering::Relaxed)
    }
    pub fn done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
    pub fn skipped(&self) -> u64 {
        self.skipped.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Berechnungen aller Ordner eines Explorer-Tabs.
#[derive(Default)]
pub struct DirSizes {
    jobs: Mutex<std::collections::HashMap<PathBuf, Arc<Progress>>>,
    /// Warteschlange für die wenigen Arbeits-Threads: Auch bei einer
    /// Auswahl von tausend Ordnern laufen höchstens `WORKERS` gleichzeitig.
    queue: Arc<Mutex<std::collections::VecDeque<Job>>>,
    workers: Arc<std::sync::atomic::AtomicUsize>,
}

type Job = (PathBuf, Arc<Progress>, egui::Context);

/// Höchstens so viele Ordner werden gleichzeitig vermessen.
const WORKERS: usize = 4;

impl DirSizes {
    /// Startet die Berechnung für `dir` (eine laufende wird neu gestartet).
    pub fn start(&self, ctx: &egui::Context, dir: &Path) {
        let progress = Arc::new(Progress::default());
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = jobs.insert(dir.to_path_buf(), progress.clone()) {
            old.cancel();
        }
        drop(jobs);
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back((dir.to_path_buf(), progress, ctx.clone()));
        if self.workers.fetch_add(1, Ordering::SeqCst) >= WORKERS {
            // Genug Threads unterwegs; einer davon holt den Auftrag ab.
            self.workers.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let queue = self.queue.clone();
        let workers = self.workers.clone();
        let spawned = std::thread::Builder::new()
            .name("rusty-dirsize".into())
            .spawn(move || {
                loop {
                    let job = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                    let Some((dir, progress, ctx)) = job else {
                        break;
                    };
                    if !progress.stop.load(Ordering::Relaxed) {
                        measure(&dir, &progress, &ctx);
                    }
                    progress.done.store(true, Ordering::Relaxed);
                    ctx.request_repaint();
                }
                workers.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            // Kein Thread zu bekommen: Auftrag als unvollständig beenden,
            // statt die Oberfläche abstürzen zu lassen.
            self.workers.fetch_sub(1, Ordering::SeqCst);
            let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, progress, ctx)) = queue.pop_back() {
                progress.skipped.fetch_add(1, Ordering::Relaxed);
                progress.done.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        }
    }

    pub fn get(&self, dir: &Path) -> Option<Arc<Progress>> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(dir)
            .cloned()
    }

    /// Alle laufenden Berechnungen abbrechen (z. B. beim Ordnerwechsel).
    pub fn cancel_all(&self) {
        let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        for job in jobs.values() {
            job.cancel();
        }
        jobs.clear();
    }
}

impl Drop for DirSizes {
    fn drop(&mut self) {
        self.cancel_all();
    }
}

fn measure(root: &Path, progress: &Progress, ctx: &egui::Context) {
    let mut stack = vec![root.to_path_buf()];
    let mut seen = std::collections::HashSet::new();
    let mut last_repaint = std::time::Instant::now();
    while let Some(dir) = stack.pop() {
        let Ok(items) = std::fs::read_dir(&dir) else {
            progress.skipped.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        for item in items {
            if progress.stop.load(Ordering::Relaxed) {
                return;
            }
            // Jeder unlesbare Eintrag macht das Ergebnis „unvollständig“.
            let Ok(item) = item else {
                progress.skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            let Ok(kind) = item.file_type() else {
                progress.skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(item.path());
                continue;
            }
            let Ok(meta) = item.metadata() else {
                progress.skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            if !first_link(&meta, &mut seen) {
                continue;
            }
            progress.bytes.fetch_add(meta.len(), Ordering::Relaxed);
            progress.files.fetch_add(1, Ordering::Relaxed);
        }
        if last_repaint.elapsed() > std::time::Duration::from_millis(200) {
            ctx.request_repaint();
            last_repaint = std::time::Instant::now();
        }
    }
}

/// `true` beim ersten Namen einer Datei; weitere Hardlinks zählen nicht.
#[cfg(unix)]
fn first_link(meta: &std::fs::Metadata, seen: &mut std::collections::HashSet<(u64, u64)>) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() <= 1 || seen.insert((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn first_link(_: &std::fs::Metadata, _: &mut std::collections::HashSet<(u64, u64)>) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zaehlt_dateien_und_hardlinks_einmal() {
        let dir = std::env::temp_dir().join(format!("rusty-size-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("eins"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join("a/b/zwei"), vec![0u8; 500]).unwrap();
        #[cfg(unix)]
        {
            std::fs::hard_link(dir.join("eins"), dir.join("a/link")).unwrap();
            std::os::unix::fs::symlink(&dir, dir.join("a/schleife")).unwrap();
        }
        let sizes = DirSizes::default();
        let ctx = egui::Context::default();
        sizes.start(&ctx, &dir);
        let p = sizes.get(&dir).unwrap();
        for _ in 0..200 {
            if p.done() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(p.done());
        assert_eq!(p.bytes(), 1500);
        assert_eq!(p.files(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

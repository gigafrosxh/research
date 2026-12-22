//! Suche nach Namen in einem Ordner und allen Unterordnern, im Hintergrund.
//!
//! Der Explorer filtert sonst nur den aktuellen Ordner. Mit dieser Suche
//! (Cmd+F zweimal oder der Schalter neben dem Filterfeld) werden auch alle
//! Unterordner durchsucht; Treffer erscheinen nach und nach.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui;

use crate::explorer::Entry;

/// Höchstens so viele Treffer.
pub const MAX_HITS: usize = 2000;
/// Höchstens so viele Einträge werden angesehen (große Laufwerke).
const MAX_VISITED: usize = 300_000;
/// Höchstens so tief wird abgestiegen.
const MAX_DEPTH: usize = 16;
/// Ordner, die fast nie gesucht sind und sehr groß werden können.
const SKIP_DIRS: [&str; 4] = ["node_modules", "target", ".git", "__pycache__"];

enum Msg {
    Hits(Vec<Entry>),
    /// Fertig; `true`, wenn eine Grenze erreicht wurde.
    Done(bool),
}

pub struct DeepSearch {
    pub query: String,
    pub root: PathBuf,
    pub show_hidden: bool,
    pub hits: Vec<Entry>,
    pub done: bool,
    /// Eine Grenze wurde erreicht, es gibt womöglich mehr Treffer.
    pub truncated: bool,
    rx: Receiver<Msg>,
    stop: Arc<AtomicBool>,
}

impl Drop for DeepSearch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl DeepSearch {
    pub fn start(ctx: &egui::Context, root: &Path, query: &str, show_hidden: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let needle = query.trim().to_lowercase();
        let thread_stop = stop.clone();
        let thread_root = root.to_path_buf();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let truncated = walk(&thread_root, &needle, show_hidden, &thread_stop, &tx, &ctx);
            let _ = tx.send(Msg::Done(truncated));
            ctx.request_repaint();
        });
        Self {
            query: query.to_owned(),
            root: root.to_path_buf(),
            show_hidden,
            hits: Vec::new(),
            done: false,
            truncated: false,
            rx,
            stop,
        }
    }

    /// Passt diese Suche noch zu Anfrage, Ordner und Einstellung?
    pub fn is_for(&self, root: &Path, query: &str, show_hidden: bool) -> bool {
        self.root == root && self.query == query && self.show_hidden == show_hidden
    }

    /// Neue Treffer übernehmen.
    pub fn poll(&mut self) {
        for msg in self.rx.try_iter() {
            match msg {
                Msg::Hits(hits) => self.hits.extend(hits),
                Msg::Done(truncated) => {
                    self.done = true;
                    self.truncated = truncated;
                }
            }
        }
    }
}

/// Durchsucht `root` breitenweise, damit nahe Treffer zuerst kommen.
fn walk(
    root: &Path,
    needle: &str,
    show_hidden: bool,
    stop: &AtomicBool,
    tx: &Sender<Msg>,
    ctx: &egui::Context,
) -> bool {
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
    let mut batch = Vec::new();
    let mut found = 0;
    let mut visited = 0;
    let mut last_send = std::time::Instant::now();
    // Nicht lesbare Ordner und das Tiefenlimit machen die Suche
    // unvollständig; das soll die Oberfläche auch so sagen.
    let mut incomplete = false;
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(items) = std::fs::read_dir(&dir) else {
            incomplete = true;
            continue;
        };
        for item in items {
            let Ok(item) = item else {
                incomplete = true;
                continue;
            };
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            visited += 1;
            if visited > MAX_VISITED {
                let _ = tx.send(Msg::Hits(batch));
                return true;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            let hidden = name.starts_with('.');
            if hidden && !show_hidden {
                continue;
            }
            // Symlinks nicht verfolgen: Schleifen und fremde Laufwerke.
            let Ok(kind) = item.file_type() else {
                incomplete = true;
                continue;
            };
            let is_dir = kind.is_dir();
            if name.to_lowercase().contains(needle) {
                let meta = item.metadata().ok();
                batch.push(Entry {
                    hidden,
                    size: meta.as_ref().map_or(0, |m| m.len()),
                    modified: meta.as_ref().and_then(|m| m.modified().ok()),
                    path: item.path(),
                    name: name.clone(),
                    is_dir,
                    git: None,
                });
                found += 1;
                if found >= MAX_HITS {
                    let _ = tx.send(Msg::Hits(batch));
                    return true;
                }
            }
            if is_dir && !SKIP_DIRS.contains(&name.as_str()) {
                if depth < MAX_DEPTH {
                    queue.push_back((item.path(), depth + 1));
                } else {
                    incomplete = true;
                }
            }
        }
        // Treffer gesammelt abgeben, höchstens etwa zehnmal pro Sekunde.
        if !batch.is_empty() && last_send.elapsed() > std::time::Duration::from_millis(100) {
            if tx.send(Msg::Hits(std::mem::take(&mut batch))).is_err() {
                return false;
            }
            ctx.request_repaint();
            last_send = std::time::Instant::now();
        }
    }
    let _ = tx.send(Msg::Hits(batch));
    incomplete
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findet_in_unterordnern() {
        let dir = std::env::temp_dir().join(format!("rusty-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(dir.join(".versteckt")).unwrap();
        std::fs::write(dir.join("a/b/Bericht.txt"), "").unwrap();
        std::fs::write(dir.join("bericht-alt.md"), "").unwrap();
        std::fs::write(dir.join("node_modules/x/bericht.js"), "").unwrap();
        std::fs::write(dir.join(".versteckt/bericht"), "").unwrap();
        let ctx = egui::Context::default();
        let mut search = DeepSearch::start(&ctx, &dir, "BERICHT", false);
        for _ in 0..200 {
            search.poll();
            if search.done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut names: Vec<_> = search.hits.iter().map(|e| e.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Bericht.txt", "bericht-alt.md"]);
        assert!(!search.truncated);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

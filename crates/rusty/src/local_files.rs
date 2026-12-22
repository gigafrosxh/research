//! Suche nach lokalen Dateien über ihren Namen.
//!
//! Läuft in einem Hintergrund-Thread und durchsucht den Benutzerordner.
//! Versteckte Ordner und typische Build-Ordner werden übersprungen, damit
//! die Suche auch in großen Projekten schnell bleibt.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// Ordner, die fast nie gesucht werden und sehr groß sein können.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "Library",
    ".git",
    "__pycache__",
    "build",
    "dist",
    ".cache",
];

/// Ein gefundener Eintrag.
#[derive(Clone, Debug, PartialEq)]
pub struct FileHit {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Grenzen einer Suche.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_results: usize,
    pub max_depth: usize,
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_results: 200,
            max_depth: 10,
            timeout: Duration::from_secs(4),
        }
    }
}

/// Bricht eine Hintergrundsuche ab, sobald es fallen gelassen wird.
pub struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Startet eine Suche im Hintergrund. Das Ergebnis kommt einmalig über den
/// Kanal, sobald die Suche fertig ist oder eine Grenze erreicht wurde. Wird
/// das zurückgegebene [`Cancel`] fallen gelassen, hört die Suche auf.
pub fn search_async(
    root: PathBuf,
    query: String,
    limits: Limits,
) -> (Receiver<Vec<FileHit>>, Cancel) {
    let (tx, rx) = mpsc::channel();
    let flag = Arc::new(AtomicBool::new(false));
    let thread_flag = flag.clone();
    std::thread::spawn(move || {
        let _ = tx.send(search_with_cancel(&root, &query, limits, &thread_flag));
    });
    (rx, Cancel(flag))
}

/// Sucht Dateien und Ordner, deren Name alle Wörter aus `query` enthält
/// (ohne Groß-/Kleinschreibung).
#[cfg(test)]
pub fn search(root: &Path, query: &str, limits: Limits) -> Vec<FileHit> {
    search_with_cancel(root, query, limits, &AtomicBool::new(false))
}

fn search_with_cancel(
    root: &Path,
    query: &str,
    limits: Limits,
    cancel: &AtomicBool,
) -> Vec<FileHit> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let start = Instant::now();
    let mut hits = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if hits.len() >= limits.max_results
            || start.elapsed() > limits.timeout
            || cancel.load(Ordering::Relaxed)
        {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            // Auch innerhalb großer Ordner auf Zeitlimit und Abbruch achten.
            if start.elapsed() > limits.timeout || cancel.load(Ordering::Relaxed) {
                break;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let is_dir = kind.is_dir();
            let lower = name.to_lowercase();
            if words.iter().all(|w| lower.contains(w.as_str())) {
                hits.push(FileHit {
                    path: entry.path(),
                    is_dir,
                });
                if hits.len() >= limits.max_results {
                    break;
                }
            }
            // Symlinks nicht verfolgen, sonst drohen Endlosschleifen.
            if is_dir
                && !kind.is_symlink()
                && depth < limits.max_depth
                && !SKIP_DIRS.contains(&name.as_str())
            {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    // Kurze Namen und Ordner zuerst: meist das Gesuchte.
    hits.sort_by_key(|h| {
        (
            !h.is_dir,
            h.path.file_name().map(|n| n.len()).unwrap_or(usize::MAX),
        )
    });
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findet_nach_namen_und_ueberspringt_build_ordner() {
        let root = std::env::temp_dir().join(format!("rusty-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Projekte/Rusty/target")).unwrap();
        std::fs::create_dir_all(root.join(".versteckt")).unwrap();
        std::fs::write(root.join("Projekte/Rusty/Notizen Rusty.md"), "").unwrap();
        std::fs::write(root.join("Projekte/Rusty/target/rusty.bin"), "").unwrap();
        std::fs::write(root.join(".versteckt/rusty.txt"), "").unwrap();

        let hits = search(&root, "RUSTY", Limits::default());
        let names: Vec<String> = hits
            .iter()
            .map(|h| h.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Rusty", "Notizen Rusty.md"]);

        let hits = search(&root, "notizen md", Limits::default());
        assert_eq!(hits.len(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }
}

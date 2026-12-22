//! Git-Status für den Datei-Explorer.
//!
//! Ruft das `git`-Programm auf, wenn es installiert ist. Fehlt Git oder ist
//! der Ordner kein Repository, bleibt die Git-Spalte einfach leer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::explorer::Entry;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    // Sicherheit: Ein fremdes Repository kann in seiner .git/config Programme
    // eintragen, die Git bei `status` ausführt (core.fsmonitor). Das schalten
    // wir hart ab. Ohne optionale Sperren verändern wir am Repository nichts.
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "--no-optional-locks",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Trägt den Git-Status in `entries` ein und gibt den aktuellen Branch zurück.
pub fn annotate(dir: &Path, entries: &mut [Entry]) -> Option<String> {
    let top = PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"])?.trim());
    let branch = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty());
    let raw = git(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=normal",
            "--",
            ".",
        ],
    )
    .unwrap_or_default();
    let changes = parse_porcelain(&raw);

    // Pfade in `entries` können über Symlinks anders aussehen als `top`.
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let top = top.canonicalize().unwrap_or(top);
    let Ok(rel_dir) = dir.strip_prefix(&top) else {
        return branch;
    };

    for entry in entries.iter_mut() {
        let rel = rel_dir.join(&entry.name);
        let rel = rel.to_string_lossy().replace('\\', "/");
        entry.git = if entry.is_dir {
            let prefix = format!("{rel}/");
            changes
                .iter()
                .filter(|(path, _)| *path == &rel || path.starts_with(&prefix))
                .map(|(_, code)| *code)
                .max_by_key(|code| priority(*code))
        } else {
            changes.get(&rel).copied()
        };
    }
    branch
}

/// Liest die Ausgabe von `git status --porcelain=v1 -z`.
pub fn parse_porcelain(raw: &str) -> HashMap<String, char> {
    let mut out = HashMap::new();
    let mut parts = raw.split('\0');
    while let Some(item) = parts.next() {
        if item.len() < 4 {
            continue;
        }
        // Die ersten drei Zeichen sind ASCII ("XY "), der Pfad kann Umlaute haben.
        let Some((code, path)) = item.split_at_checked(3) else {
            continue;
        };
        let mut chars = code.chars();
        let (x, y) = (chars.next().unwrap_or(' '), chars.next().unwrap_or(' '));
        let status = match (x, y) {
            ('?', '?') => '?',
            ('R' | 'C', _) | (_, 'R' | 'C') => {
                // Bei Umbenennungen und Kopien folgt der alte Pfad als eigenes Feld.
                parts.next();
                'R'
            }
            ('A', _) => 'A',
            ('D', _) | (_, 'D') => 'D',
            (' ', c) | (c, ' ') => c,
            (c, _) => c,
        };
        out.insert(path.trim_end_matches('/').to_owned(), status);
    }
    out
}

fn priority(code: char) -> u8 {
    match code {
        'M' => 4,
        'D' => 3,
        'A' => 2,
        '?' => 1,
        _ => 0,
    }
}

/// Lesbare Beschreibung eines Status-Buchstabens.
pub fn describe(code: char) -> &'static str {
    match code {
        'M' => "Geändert",
        'A' => "Hinzugefügt",
        'D' => "Gelöscht",
        'R' => "Umbenannt",
        '?' => "Nicht verfolgt",
        _ => "Geändert",
    }
}

#[cfg(test)]
mod tests {
    use super::parse_porcelain;

    #[test]
    fn porcelain_lesen() {
        let raw = " M src/main.rs\0A  neu.txt\0?? notizen/\0R  neu.rs\0alt.rs\0C  kopie.rs\0quelle.rs\0?? größe.txt\0";
        let map = parse_porcelain(raw);
        assert_eq!(map["src/main.rs"], 'M');
        assert_eq!(map["neu.txt"], 'A');
        assert_eq!(map["notizen"], '?');
        assert_eq!(map["neu.rs"], 'R');
        assert!(!map.contains_key("alt.rs"));
        assert_eq!(map["kopie.rs"], 'R');
        assert!(!map.contains_key("quelle.rs"));
        assert_eq!(map["größe.txt"], '?');
    }
}

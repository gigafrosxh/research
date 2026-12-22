//! Kommandozeile für Rustys Suchindex.
//!
//! ```text
//! rusty-crawl crawl [--max N] [--depth N] [URL ...]   Index aufbauen
//! rusty-crawl search WÖRTER ...                         Im Index suchen
//! rusty-crawl stats                                     Größe des Index
//! ```

use std::process::ExitCode;

use rusty_search::{CrawlConfig, CrawlEvent, DEFAULT_SEEDS, SearchIndex, StopHandle, crawl};
use url::Url;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let rest: Vec<String> = args.collect();
    let dir = SearchIndex::default_dir();
    let index = match SearchIndex::open(&dir) {
        Ok(i) => i,
        Err(e) => {
            eprintln!(
                "Index unter {} kann nicht geöffnet werden: {e}",
                dir.display()
            );
            return ExitCode::FAILURE;
        }
    };

    match command.as_str() {
        "crawl" => {
            let mut config = CrawlConfig::default();
            let mut seeds = Vec::new();
            let mut it = rest.into_iter();
            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--max" => {
                        config.max_pages = it
                            .next()
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(config.max_pages)
                    }
                    "--depth" => {
                        config.max_depth = it
                            .next()
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(config.max_depth)
                    }
                    "--any-host" => config.same_host = false,
                    url => match rusty_search::parse_seed(url) {
                        Some(u) => seeds.push(u),
                        None => eprintln!("Übersprungen: {url} (keine gültige http(s)-Adresse)"),
                    },
                }
            }
            if seeds.is_empty() {
                seeds = DEFAULT_SEEDS
                    .iter()
                    .filter_map(|s| Url::parse(s).ok())
                    .collect();
            }
            config.seeds = seeds;
            println!("Index: {}", dir.display());
            let result = crawl(
                &config,
                &index,
                &StopHandle::default(),
                |event| match event {
                    CrawlEvent::Indexed { url, title, count } => {
                        println!("[{count:>4}] {title} – {url}")
                    }
                    CrawlEvent::Skipped { url, reason } => {
                        println!("       übersprungen: {url} ({reason})")
                    }
                    CrawlEvent::Failed { url, error } => println!("       Fehler: {url} ({error})"),
                    CrawlEvent::Finished { indexed, .. } => {
                        println!("Fertig: {indexed} Seiten indexiert.")
                    }
                },
            );
            if let Err(e) = result {
                eprintln!("Fehler beim Schreiben des Index: {e}");
                return ExitCode::FAILURE;
            }
        }
        "search" => {
            let query = rest.join(" ");
            match index.search(&query, 0, 10) {
                Ok(results) => {
                    println!("{} Treffer in {} ms", results.total, results.took_ms);
                    for hit in results.hits {
                        println!("\n{}\n  {}\n  {}", hit.title, hit.url, hit.snippet);
                    }
                }
                Err(e) => {
                    eprintln!("Suche fehlgeschlagen: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        "stats" => println!("{} Seiten im Index unter {}", index.len(), dir.display()),
        _ => {
            eprintln!("Benutzung: rusty-crawl crawl [--max N] [--depth N] [--any-host] [URL ...]");
            eprintln!("           rusty-crawl search WÖRTER ...");
            eprintln!("           rusty-crawl stats");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

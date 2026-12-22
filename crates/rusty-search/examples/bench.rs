//! Kleiner Tempo-Test für Auswertung, Index und Suche.
//!
//! `cargo run --release -p rusty-search --example bench [seiten]`
//!
//! Erzeugt künstliche Seiten, wertet sie aus, indexiert sie im Speicher und
//! misst danach Suchanfragen. Die CI ruft das bei jedem Pull Request auf,
//! damit größere Verschlechterungen auffallen.

use std::time::Instant;

use rusty_search::extract::extract;
use rusty_search::index::SearchIndex;
use url::Url;

const WORDS: &[&str] = &[
    "rust",
    "servo",
    "browser",
    "speicher",
    "sicherheit",
    "crawler",
    "index",
    "suche",
    "ownership",
    "borrow",
    "compiler",
    "cargo",
    "tantivy",
    "layout",
    "webrender",
    "egui",
    "fenster",
    "datei",
    "ordner",
    "git",
    "kupfer",
    "ferris",
    "thread",
    "async",
    "tokio",
    "parser",
    "html",
    "css",
    "javascript",
    "netz",
    "anfrage",
    "antwort",
    "schnell",
];

/// Einfacher, reproduzierbarer Zufall (xorshift), damit keine Abhängigkeit
/// nötig ist.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize
    }

    fn words(&mut self, n: usize) -> String {
        (0..n)
            .map(|_| WORDS[self.next() % WORDS.len()])
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn main() {
    let pages: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(2000);
    let mut rng = Rng(0x5EED_F00D);

    let start = Instant::now();
    let html: Vec<(Url, String)> = (0..pages)
        .map(|i| {
            let url = Url::parse(&format!("https://beispiel.test/seite/{i}")).unwrap();
            let body = format!(
                "<html><head><title>{}</title><meta name=description content=\"{}\"></head>\
                 <body><h1>{}</h1><p>{}</p><a href=\"/seite/{}\">weiter</a></body></html>",
                rng.words(4),
                rng.words(12),
                rng.words(3),
                rng.words(300),
                i + 1
            );
            (url, body)
        })
        .collect();
    let generated = start.elapsed();

    let start = Instant::now();
    let parsed: Vec<_> = html.iter().map(|(url, body)| extract(url, body)).collect();
    let extract_time = start.elapsed();

    let index = SearchIndex::in_memory().expect("Index");
    let start = Instant::now();
    let mut writer = index.writer().expect("Writer");
    for page in &parsed {
        writer.add(page).expect("add");
    }
    writer.commit().expect("commit");
    index.refresh();
    let index_time = start.elapsed();

    let queries = 200;
    let start = Instant::now();
    let mut hits = 0u64;
    for _ in 0..queries {
        let q = rng.words(2);
        hits += index.search(&q, 0, 10).expect("search").total as u64;
    }
    let search_time = start.elapsed();

    println!("Seiten erzeugt:     {pages} in {generated:.2?}");
    println!(
        "HTML ausgewertet:   {:.2?} ({:.0} Seiten/s)",
        extract_time,
        pages as f64 / extract_time.as_secs_f64()
    );
    println!(
        "Indexiert:          {:.2?} ({:.0} Seiten/s)",
        index_time,
        pages as f64 / index_time.as_secs_f64()
    );
    println!(
        "Suchanfragen:       {queries} in {:.2?} ({:.2} ms je Anfrage, {hits} Treffer gesamt)",
        search_time,
        search_time.as_secs_f64() * 1000.0 / queries as f64
    );
    assert_eq!(index.len(), pages as u64, "alle Seiten im Index");
}

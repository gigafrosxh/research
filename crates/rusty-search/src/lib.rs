//! Rustys eigene Suchmaschine.
//!
//! - [`crawler`]: höflicher Web-Crawler, der `robots.txt` beachtet
//! - [`extract`]: holt Titel, Text und Links aus HTML
//! - [`index`]: lokaler Volltext-Index mit tantivy
//!
//! Alles läuft lokal auf dem eigenen Rechner; es werden keine Suchanfragen an
//! fremde Dienste geschickt.

pub mod crawler;
pub mod extract;
pub mod index;

pub use crawler::{CrawlConfig, CrawlEvent, StopHandle, crawl};
pub use extract::Page;
pub use index::{Hit, Results, SearchIndex};

/// Start-URLs, mit denen Rusty seinen Index aufbaut, wenn man nichts anderes
/// angibt: Seiten rund um Rust und das Web.
pub const DEFAULT_SEEDS: &[&str] = &[
    "https://www.rust-lang.org/",
    "https://doc.rust-lang.org/book/",
    "https://servo.org/",
    "https://blog.rust-lang.org/",
    "https://developer.mozilla.org/de/docs/Web/HTML",
];

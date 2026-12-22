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

/// Macht aus einer eingetippten Start-Adresse eine URL.
///
/// Ohne Schema wird `https://` ergänzt, bei `localhost` und IP-Adressen
/// `http://`. Wichtig: `Url::parse("localhost:8080")` würde sonst
/// `localhost` als Schema deuten.
pub fn parse_seed(input: &str) -> Option<url::Url> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let url = if input.contains("://") {
        url::Url::parse(input).ok()?
    } else {
        let host = input.split(['/', ':']).next().unwrap_or_default();
        let local = host == "localhost"
            || host.parse::<std::net::IpAddr>().is_ok()
            || input.starts_with('[');
        let scheme = if local { "http" } else { "https" };
        url::Url::parse(&format!("{scheme}://{input}")).ok()?
    };
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some()).then_some(url)
}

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

#[cfg(test)]
mod tests {
    use super::parse_seed;

    #[test]
    fn start_adressen() {
        let s = |i| parse_seed(i).map(|u| u.to_string());
        assert_eq!(s("example.org").as_deref(), Some("https://example.org/"));
        assert_eq!(
            s("localhost:8080").as_deref(),
            Some("http://localhost:8080/")
        );
        assert_eq!(
            s("127.0.0.1:8765/a").as_deref(),
            Some("http://127.0.0.1:8765/a")
        );
        assert_eq!(s("http://servo.org").as_deref(), Some("http://servo.org/"));
        assert_eq!(s("ftp://x.org"), None);
        assert_eq!(s("   "), None);
    }
}

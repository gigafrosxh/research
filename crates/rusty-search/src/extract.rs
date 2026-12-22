//! Holt aus einer HTML-Seite Titel, Beschreibung, sichtbaren Text und Links.

use std::collections::HashSet;

use ego_tree::iter::Edge;
use scraper::{ElementRef, Html, Node, Selector};
use url::Url;

/// Der verwertbare Inhalt einer Webseite.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub description: String,
    pub body: String,
    pub links: Vec<Url>,
    /// `false`, wenn die Seite per `<meta name="robots" content="noindex">`
    /// nicht in den Index will.
    pub indexable: bool,
    /// `false` bei `nofollow`: Links nicht weiterverfolgen.
    pub followable: bool,
}

/// Elemente, deren Text nie sichtbar ist.
const HIDDEN: &[&str] = &["script", "style", "noscript", "template", "svg", "head"];

/// Tiefer verschachteltes HTML wird nicht ausgewertet. Normale Seiten
/// liegen weit unter 100 Ebenen; bei zehntausenden Ebenen braucht der
/// HTML-Parser dagegen Sekunden bis Minuten.
pub const MAX_NESTING: usize = 1500;

/// Schätzt die größte Verschachtelungstiefe, ohne zu parsen: zählt
/// öffnende und schließende Tags, ohne leere Elemente wie `<br>` und ohne
/// selbstschließende Tags. Lieber etwas zu hoch als zu niedrig.
pub fn estimated_nesting(html: &str) -> usize {
    const VOID: &[&str] = &[
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];
    let bytes = html.as_bytes();
    let (mut depth, mut max) = (0usize, 0usize);
    let mut i = 0;
    while let Some(pos) = bytes[i..].iter().position(|&b| b == b'<') {
        i += pos + 1;
        let closing = bytes.get(i) == Some(&b'/');
        let start = if closing { i + 1 } else { i };
        let end = bytes[start..]
            .iter()
            .position(|b| !b.is_ascii_alphanumeric())
            .map_or(bytes.len(), |p| start + p);
        if end == start {
            continue;
        }
        let name = html[start..end].to_ascii_lowercase();
        if closing {
            depth = depth.saturating_sub(1);
        } else if !VOID.contains(&name.as_str()) {
            let self_closing = bytes[end..]
                .iter()
                .position(|&b| b == b'>')
                .is_some_and(|p| p > 0 && bytes[end + p - 1] == b'/');
            if !self_closing {
                depth += 1;
                max = max.max(depth);
            }
        }
        i = end;
    }
    max
}

/// Höchstzahl gesammelter Links pro Seite. Schützt vor Seiten mit
/// zehntausenden Links (Speicher, Warteschlange des Crawlers).
pub const MAX_LINKS: usize = 1000;

/// Wertet `html` aus, das unter `url` abgerufen wurde.
///
/// `Page::url` ist immer die abgerufene Adresse. Ein `<base href>` ändert
/// nur, wie relative Links aufgelöst werden, und gilt nur, wenn er auf
/// http(s) zeigt. So kann sich eine Seite nicht als fremde Adresse (oder
/// als `file://`) ausgeben.
pub fn extract(url: &Url, html: &str) -> Page {
    let doc = Html::parse_document(html);

    let title = select_text(&doc, "title").unwrap_or_default();
    let description = meta(&doc, "description").unwrap_or_default();
    let (indexable, followable) = robots_directives(&meta_all(&doc, "robots"));

    let link_base = Selector::parse("base[href]")
        .ok()
        .and_then(|s| doc.select(&s).next())
        .and_then(|b| b.value().attr("href"))
        .and_then(|href| url.join(href).ok())
        .filter(|b| matches!(b.scheme(), "http" | "https"))
        .unwrap_or_else(|| url.clone());

    let root = Selector::parse("body")
        .ok()
        .and_then(|s| doc.select(&s).next())
        .unwrap_or_else(|| doc.root_element());
    let body = collect_text(root);

    let mut links = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(sel) = Selector::parse("a[href]") {
        for a in doc.select(&sel) {
            if links.len() >= MAX_LINKS {
                break;
            }
            let rel = a.value().attr("rel").unwrap_or_default();
            if rel
                .split_whitespace()
                .any(|r| r.eq_ignore_ascii_case("nofollow"))
            {
                continue;
            }
            let Some(href) = a.value().attr("href") else {
                continue;
            };
            if let Some(link) = normalize_link(&link_base, href)
                && seen.insert(link.clone())
            {
                links.push(link);
            }
        }
    }

    Page {
        url: url.to_string(),
        title: collapse(&title),
        description: collapse(&description),
        body: collapse(&body),
        links,
        indexable,
        followable,
    }
}

/// Wertet Robots-Anweisungen aus (`<meta name="robots">` oder der Header
/// `X-Robots-Tag`): gibt `(indexable, followable)` zurück. Mehrere Werte
/// werden zusammengefasst; `none` heißt `noindex, nofollow`.
pub fn robots_directives<S: AsRef<str>>(values: &[S]) -> (bool, bool) {
    let mut index = true;
    let mut follow = true;
    for value in values {
        for token in value
            .as_ref()
            .split(|c: char| c == ',' || c.is_whitespace())
        {
            // Werte mit Doppelpunkt sind Parameter wie
            // "max-image-preview:none" oder ein Bot-Präfix ("otherbot:"):
            // nie als eigene Anweisung lesen.
            let token = token.trim();
            if token.contains(':') {
                continue;
            }
            match token.to_ascii_lowercase().as_str() {
                "noindex" => index = false,
                "nofollow" => follow = false,
                "none" => {
                    index = false;
                    follow = false;
                }
                _ => {}
            }
        }
    }
    (index, follow)
}

/// Macht aus einem `href` eine absolute http(s)-URL ohne Fragment.
pub fn normalize_link(base: &Url, href: &str) -> Option<Url> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let mut url = base.join(href).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

/// Sammelt den sichtbaren Text. Läuft iterativ über den Baum, damit auch
/// absurd tief verschachteltes HTML keinen Stack Overflow auslöst.
fn collect_text(root: ElementRef<'_>) -> String {
    let mut out = String::new();
    // Tiefe innerhalb eines unsichtbaren Elements (script, style, …).
    let mut hidden = 0usize;
    for edge in root.traverse() {
        match edge {
            Edge::Open(node) => match node.value() {
                Node::Element(e) => {
                    if hidden > 0 || HIDDEN.contains(&e.name()) {
                        hidden += 1;
                    } else if is_block(e.name()) {
                        out.push(' ');
                    }
                }
                Node::Text(text) if hidden == 0 => out.push_str(text),
                _ => {}
            },
            Edge::Close(node) => {
                if let Node::Element(e) = node.value() {
                    if hidden > 0 {
                        hidden -= 1;
                    } else if is_block(e.name()) {
                        out.push(' ');
                    }
                }
            }
        }
    }
    out
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "br"
            | "li"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "tr"
            | "td"
            | "th"
            | "section"
            | "article"
            | "pre"
            | "blockquote"
    )
}

fn select_text(doc: &Html, selector: &str) -> Option<String> {
    let sel = Selector::parse(selector).ok()?;
    doc.select(&sel).next().map(|e| e.text().collect())
}

/// Alle Werte von `<meta name="…">` mit diesem Namen.
fn meta_all(doc: &Html, name: &str) -> Vec<String> {
    let Ok(sel) = Selector::parse("meta[name][content]") else {
        return Vec::new();
    };
    doc.select(&sel)
        .filter(|m| {
            m.value()
                .attr("name")
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .filter_map(|m| m.value().attr("content"))
        .map(str::to_owned)
        .collect()
}

fn meta(doc: &Html, name: &str) -> Option<String> {
    let sel = Selector::parse("meta[name][content]").ok()?;
    doc.select(&sel)
        .find(|m| {
            m.value()
                .attr("name")
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .and_then(|m| m.value().attr("content"))
        .map(str::to_owned)
}

/// Fasst Leerraum zu einzelnen Leerzeichen zusammen.
pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<!doctype html><html><head>
        <title>  Rust   Programmiersprache </title>
        <meta name="description" content="Schnell und sicher.">
        <style>body{color:red}</style>
        </head><body>
        <h1>Willkommen</h1><p>Rust ist <b>schnell</b>.</p>
        <script>var geheim = 1;</script>
        <a href="/lernen#top">Lernen</a>
        <a href="https://docs.rs/">Doku</a>
        <a href="mailto:a@b.c">Mail</a>
        <a href="/werbung" rel="nofollow sponsored">Werbung</a>
        <a href="/lernen">Doppelt</a>
        </body></html>"#;

    #[test]
    fn titel_text_und_links() {
        let base = Url::parse("https://www.rust-lang.org/de/").unwrap();
        let page = extract(&base, HTML);
        assert_eq!(page.title, "Rust Programmiersprache");
        assert_eq!(page.description, "Schnell und sicher.");
        assert!(page.body.contains("Willkommen Rust ist schnell."));
        assert!(!page.body.contains("geheim"));
        assert!(!page.body.contains("color"));
        let links: Vec<_> = page.links.iter().map(Url::as_str).collect();
        assert_eq!(
            links,
            ["https://www.rust-lang.org/lernen", "https://docs.rs/"]
        );
        assert!(page.indexable && page.followable);
    }

    #[test]
    fn noindex_wird_erkannt() {
        let base = Url::parse("https://example.com/").unwrap();
        let page = extract(
            &base,
            r#"<html><head><meta name="ROBOTS" content="noindex, nofollow"></head></html>"#,
        );
        assert!(!page.indexable);
        assert!(!page.followable);
    }

    #[test]
    fn verschachtelung_wird_geschaetzt() {
        assert_eq!(estimated_nesting("<div><p>a<br>b</p><img src=x></div>"), 2);
        assert_eq!(estimated_nesting("<a/><b></b><c>"), 1);
        assert_eq!(estimated_nesting(&"<div>".repeat(5000)), 5000);
        assert_eq!(estimated_nesting("a < b"), 0);
    }

    #[test]
    fn tiefe_verschachtelung_ohne_absturz() {
        let base = Url::parse("https://example.com/").unwrap();
        let depth = 20_000;
        let html = format!("{}tief{}", "<div>".repeat(depth), "</div>".repeat(depth));
        let page = extract(&base, &html);
        assert!(page.body.contains("tief"));
    }

    #[test]
    fn base_href_aendert_nicht_die_seitenadresse() {
        let url = Url::parse("https://example.com/a/").unwrap();
        let page = extract(
            &url,
            r#"<html><head><base href="file:///etc/"></head><body><a href="x">x</a></body></html>"#,
        );
        assert_eq!(page.url, "https://example.com/a/");
        assert_eq!(page.links[0].as_str(), "https://example.com/a/x");

        let page = extract(
            &url,
            r#"<html><head><base href="https://cdn.example.org/"></head><body><a href="y">y</a></body></html>"#,
        );
        assert_eq!(page.url, "https://example.com/a/");
        assert_eq!(page.links[0].as_str(), "https://cdn.example.org/y");
    }

    #[test]
    fn robots_varianten() {
        assert_eq!(robots_directives(&["noindex\tnofollow"]), (false, false));
        assert_eq!(robots_directives(&["none"]), (false, false));
        assert_eq!(robots_directives(&["index", "noindex"]), (false, true));
        assert_eq!(
            robots_directives(&["otherbot: noarchive, nofollow"]),
            (true, false)
        );
        assert_eq!(
            robots_directives(&["max-image-preview:none, max-snippet:-1"]),
            (true, true)
        );
        let url = Url::parse("https://example.com/").unwrap();
        let page = extract(
            &url,
            r#"<meta name="robots" content="index"><meta name="robots" content="noindex">"#,
        );
        assert!(!page.indexable);
    }

    #[test]
    fn viele_links_werden_begrenzt() {
        let url = Url::parse("https://example.com/").unwrap();
        let html: String = (0..5000)
            .map(|i| format!("<a href=\"/{i}\">l</a>"))
            .collect();
        assert_eq!(extract(&url, &html).links.len(), MAX_LINKS);
    }
}

//! Holt aus einer HTML-Seite Titel, Beschreibung, sichtbaren Text und Links.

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

/// Wertet `html` aus, das unter `base` abgerufen wurde.
pub fn extract(base: &Url, html: &str) -> Page {
    let doc = Html::parse_document(html);

    let title = select_text(&doc, "title").unwrap_or_default();
    let description = meta(&doc, "description").unwrap_or_default();
    let robots = meta(&doc, "robots").unwrap_or_default().to_lowercase();

    // <base href> verschiebt die Basis für relative Links.
    let base = Selector::parse("base[href]")
        .ok()
        .and_then(|s| doc.select(&s).next())
        .and_then(|b| b.value().attr("href"))
        .and_then(|href| base.join(href).ok())
        .unwrap_or_else(|| base.clone());

    let mut body = String::new();
    let root = Selector::parse("body")
        .ok()
        .and_then(|s| doc.select(&s).next())
        .unwrap_or_else(|| doc.root_element());
    collect_text(root, &mut body);

    let mut links = Vec::new();
    if let Ok(sel) = Selector::parse("a[href]") {
        for a in doc.select(&sel) {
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
            if let Some(url) = normalize_link(&base, href) {
                if !links.contains(&url) {
                    links.push(url);
                }
            }
        }
    }

    Page {
        url: base.to_string(),
        title: collapse(&title),
        description: collapse(&description),
        body: collapse(&body),
        links,
        indexable: !robots.contains("noindex"),
        followable: !robots.contains("nofollow"),
    }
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

fn collect_text(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => {
                out.push_str(text);
            }
            Node::Element(e) => {
                if HIDDEN.contains(&e.name()) {
                    continue;
                }
                if let Some(child_el) = ElementRef::wrap(child) {
                    let block = matches!(
                        e.name(),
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
                            | "section"
                            | "article"
                            | "pre"
                            | "blockquote"
                    );
                    if block {
                        out.push(' ');
                    }
                    collect_text(child_el, out);
                    if block {
                        out.push(' ');
                    }
                }
            }
            _ => {}
        }
    }
}

fn select_text(doc: &Html, selector: &str) -> Option<String> {
    let sel = Selector::parse(selector).ok()?;
    doc.select(&sel).next().map(|e| e.text().collect())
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
}

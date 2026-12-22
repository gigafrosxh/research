//! Schlüsselwörter in der Adressleiste: „w Rust“ sucht in Wikipedia,
//! „gh servo“ auf GitHub. Die Liste lässt sich in den Einstellungen
//! bearbeiten; `%s` in der Adresse wird durch den Suchbegriff ersetzt.

use serde::{Deserialize, Serialize};

/// Höchstens so viele Schlüsselwörter.
pub const KEYWORD_LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keyword {
    /// Was man tippt, etwa „w“.
    pub key: String,
    /// Anzeigename, etwa „Wikipedia“.
    pub name: String,
    /// Adresse mit `%s` für den Suchbegriff.
    pub url: String,
}

fn k(key: &str, name: &str, url: &str) -> Keyword {
    Keyword {
        key: key.into(),
        name: name.into(),
        url: url.into(),
    }
}

pub fn defaults() -> Vec<Keyword> {
    vec![
        k(
            "w",
            "Wikipedia",
            "https://de.wikipedia.org/w/index.php?search=%s",
        ),
        k("gh", "GitHub", "https://github.com/search?q=%s"),
        k("rs", "docs.rs", "https://docs.rs/releases/search?query=%s"),
        k("crates", "crates.io", "https://crates.io/search?q=%s"),
        k(
            "mdn",
            "MDN Web Docs",
            "https://developer.mozilla.org/de/search?q=%s",
        ),
        k(
            "osm",
            "OpenStreetMap",
            "https://www.openstreetmap.org/search?query=%s",
        ),
    ]
}

/// Ist das Schlüsselwort benutzbar? Kurz, ohne Leerraum, Adresse mit
/// `%s` und http(s).
pub fn valid(keyword: &Keyword) -> bool {
    let key = keyword.key.trim();
    let url = keyword.url.trim();
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    !key.is_empty()
        && key.chars().count() <= 20
        && !key.chars().any(char::is_whitespace)
        && url.contains("%s")
        && (lower.starts_with("http://") || lower.starts_with("https://"))
        && url::Url::parse(&url.replace("%s", "x")).is_ok()
}

/// „w Rust Ownership“ → Wikipedia-Suche nach „Rust Ownership“. `None`,
/// wenn das erste Wort kein Schlüsselwort ist oder nichts folgt.
pub fn expand(keywords: &[Keyword], input: &str) -> Option<(url::Url, String)> {
    let (first, rest) = input.trim().split_once(char::is_whitespace)?;
    let query = rest.trim();
    if query.is_empty() {
        return None;
    }
    let keyword = keywords
        .iter()
        .find(|k| valid(k) && k.key.trim().eq_ignore_ascii_case(first))?;
    // Wie ein Formular: Leerzeichen als „+“, alles andere prozentkodiert,
    // damit der Begriff die Adresse nicht verändern kann (kein „&“, „#“ …).
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = url::Url::parse(&keyword.url.trim().replace("%s", &encoded)).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| (url, keyword.name.clone()))
}

/// Räumt eine geladene Liste auf: nur gültige, keine doppelten Kürzel.
pub fn sanitize(list: &mut Vec<Keyword>) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|k| valid(k) && seen.insert(k.key.trim().to_lowercase()));
    list.truncate(KEYWORD_LIMIT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schluesselwoerter_aufloesen() {
        let list = defaults();
        let (url, name) = expand(&list, "w Rust Ownership").unwrap();
        assert_eq!(name, "Wikipedia");
        assert_eq!(
            url.as_str(),
            "https://de.wikipedia.org/w/index.php?search=Rust+Ownership"
        );
        // Groß/klein egal, Sonderzeichen werden kodiert.
        let (url, _) = expand(&list, "GH a&b#c ä").unwrap();
        assert_eq!(url.as_str(), "https://github.com/search?q=a%26b%23c+%C3%A4");
        // Kein Schlüsselwort, kein Begriff, normale Suche.
        assert!(expand(&list, "rust ownership").is_none());
        assert!(expand(&list, "w").is_none());
        assert!(expand(&list, "w   ").is_none());
        assert!(expand(&list, "https://servo.org").is_none());
    }

    #[test]
    fn nur_gueltige_behalten() {
        let mut list = vec![
            k("x", "Ok", "https://x.at/?q=%s"),
            k("X", "Doppelt", "https://y.at/?q=%s"),
            k("", "Leer", "https://x.at/?q=%s"),
            k("a b", "Leerzeichen", "https://x.at/?q=%s"),
            k("j", "Böse", "javascript:alert('%s')"),
            k("n", "Ohne Platzhalter", "https://x.at/"),
        ];
        sanitize(&mut list);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Ok");
        assert!(expand(&[k("j", "Böse", "javascript:%s")], "j x").is_none());
    }
}

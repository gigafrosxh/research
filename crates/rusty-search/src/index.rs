//! Lokaler Volltext-Index auf Basis von tantivy.

use std::path::Path;

use tantivy::collector::{Count, TopDocs};
use tantivy::query::{AllQuery, BooleanQuery, Occur, Query, QueryParser, RegexQuery, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, STORED, STRING, Schema, TEXT, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term, doc};

use crate::extract::Page;

/// Ein Suchtreffer.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub url: String,
    pub title: String,
    pub snippet: String,
    pub score: f32,
}

/// Ergebnis einer Suche.
#[derive(Clone, Debug, Default)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub total: usize,
    pub took_ms: u128,
}

#[derive(Clone, Copy)]
struct Fields {
    url: Field,
    host: Field,
    title: Field,
    description: Field,
    body: Field,
}

/// Der Suchindex. Lesen geht jederzeit, Schreiben über [`SearchIndex::writer`].
pub struct SearchIndex {
    index: Index,
    reader: IndexReader,
    fields: Fields,
}

/// Speicher für den Schreib-Puffer von tantivy (50 MB).
const WRITER_HEAP: usize = 50_000_000;

fn schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let fields = Fields {
        url: b.add_text_field("url", STRING | STORED),
        host: b.add_text_field("host", STRING | STORED),
        title: b.add_text_field("title", TEXT | STORED),
        description: b.add_text_field("description", TEXT | STORED),
        body: b.add_text_field("body", TEXT | STORED),
    };
    (b.build(), fields)
}

impl SearchIndex {
    /// Öffnet den Index in `dir` oder legt ihn dort neu an.
    pub fn open(dir: &Path) -> tantivy::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let (schema, fields) = schema();
        let directory = tantivy::directory::MmapDirectory::open(dir)?;
        let index = Index::open_or_create(directory, schema)?;
        Self::from_index(index, fields)
    }

    /// Ein Index nur im Arbeitsspeicher, für Tests.
    pub fn in_memory() -> tantivy::Result<Self> {
        let (schema, fields) = schema();
        Self::from_index(Index::create_in_ram(schema), fields)
    }

    /// Standardort: `~/Library/Application Support/Rusty/index` auf macOS,
    /// `%APPDATA%\Rusty\index` auf Windows.
    pub fn default_dir() -> std::path::PathBuf {
        dirs::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("Rusty")
            .join("index")
    }

    fn from_index(index: Index, fields: Fields) -> tantivy::Result<Self> {
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()?;
        Ok(Self {
            index,
            reader,
            fields,
        })
    }

    /// Ein Schreiber zum Hinzufügen von Seiten. Es darf nur einen geben.
    ///
    /// Hält gerade noch ein anderer Schreiber die Sperre (z. B. ein Crawl,
    /// der eben erst beendet wurde und noch aufräumt), wird bis zu fünf
    /// Sekunden erneut versucht, statt sofort mit `LockBusy` zu scheitern.
    pub fn writer(&self) -> tantivy::Result<Writer> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match self.index.writer(WRITER_HEAP) {
                Ok(writer) => {
                    return Ok(Writer {
                        writer,
                        fields: self.fields,
                    });
                }
                Err(tantivy::TantivyError::LockFailure(_, _))
                    if std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// Anzahl der Seiten im Index.
    pub fn len(&self) -> u64 {
        self.reader.searcher().num_docs()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Liegt genau diese Adresse schon im Index?
    pub fn contains(&self, url: &str) -> bool {
        let query = TermQuery::new(
            Term::from_field_text(self.fields.url, url),
            IndexRecordOption::Basic,
        );
        self.reader
            .searcher()
            .search(&query, &Count)
            .is_ok_and(|n| n > 0)
    }

    /// Liest Änderungen sofort ein (sonst mit kurzer Verzögerung).
    pub fn refresh(&self) {
        let _ = self.reader.reload();
    }

    /// Sucht nach `query` und liefert höchstens `limit` Treffer ab `offset`.
    pub fn search(&self, query: &str, offset: usize, limit: usize) -> tantivy::Result<Results> {
        let start = std::time::Instant::now();
        let searcher = self.reader.searcher();
        let f = self.fields;
        let mut parser = QueryParser::for_index(&self.index, vec![f.title, f.description, f.body]);
        parser.set_field_boost(f.title, 3.0);
        parser.set_field_boost(f.description, 1.5);
        parser.set_conjunction_by_default();
        let (text, site) = split_site(query);
        // Ungültiger Host nach site: („site:/“, „site:<x>“) oder gar keine
        // Anfrage: nichts finden statt den ganzen Index zu liefern.
        if site.as_deref() == Some("") || (text.trim().is_empty() && site.is_none()) {
            return Ok(Results {
                hits: Vec::new(),
                total: 0,
                took_ms: start.elapsed().as_millis(),
            });
        }
        let (text_query, _errors) = parser.parse_query_lenient(&text);
        let text_query: Box<dyn Query> = if text.trim().is_empty() {
            Box::new(AllQuery)
        } else {
            text_query
        };
        // site:example.org: Host genau so oder eine Subdomain davon.
        let parsed: Box<dyn Query> = match site {
            Some(site) => {
                let pattern = format!("(.*\\.)?{}", regex_escape(&site));
                let host = RegexQuery::from_pattern(&pattern, f.host)?;
                Box::new(BooleanQuery::new(vec![
                    (Occur::Must, text_query),
                    (Occur::Must, Box::new(host)),
                ]))
            }
            None => text_query,
        };

        let (top, total) = searcher.search(
            &parsed,
            &(
                TopDocs::with_limit(limit)
                    .and_offset(offset)
                    .order_by_score(),
                Count,
            ),
        )?;
        let mut snippets = SnippetGenerator::create(&searcher, &*parsed, f.body)?;
        snippets.set_max_num_chars(220);

        let mut hits = Vec::with_capacity(top.len());
        for (score, address) in top {
            let doc: TantivyDocument = searcher.doc(address)?;
            let text = |field| {
                doc.get_first(field)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            let snippet = snippets.snippet_from_doc(&doc);
            let mut snippet_text = snippet.fragment().trim().to_owned();
            if snippet_text.is_empty() {
                snippet_text = text(f.description);
            }
            if snippet_text.is_empty() {
                snippet_text = text(f.body).chars().take(220).collect();
            }
            let url = text(f.url);
            let mut title = text(f.title);
            if title.is_empty() {
                title = url.clone();
            }
            hits.push(Hit {
                url,
                title,
                snippet: snippet_text,
                score,
            });
        }
        Ok(Results {
            hits,
            total,
            took_ms: start.elapsed().as_millis(),
        })
    }
}

/// Trennt `site:host` von der übrigen Anfrage. Gibt den Suchtext und den
/// Host zurück, so wie er im Index steht: klein, Umlaut-Domains als
/// Punycode, ohne Schema, Port, Pfad, `www.` und Punkt am Ende. Ein
/// ungültiger Host ergibt `Some("")` (keine Treffer).
pub fn split_site(query: &str) -> (String, Option<String>) {
    let mut site = None;
    let mut rest = Vec::new();
    for word in query.split_whitespace() {
        let value = word
            .get(..5)
            .filter(|p| p.eq_ignore_ascii_case("site:"))
            .map(|_| &word[5..]);
        match value {
            Some(value) if !value.is_empty() => site = Some(normalize_host(value)),
            _ => rest.push(word),
        }
    }
    (rest.join(" "), site)
}

/// Längster erlaubter Hostname (RFC 1035).
const MAX_HOST: usize = 253;

fn normalize_host(value: &str) -> String {
    let value = value.split_once("://").map_or(value, |(_, rest)| rest);
    if value.len() > MAX_HOST * 2 {
        return String::new();
    }
    let host = url::Url::parse(&format!("http://{value}"))
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    let host = host.trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.len() > MAX_HOST {
        return String::new();
    }
    host.to_owned()
}

/// Maskiert die Zeichen, die in einem regulären Ausdruck etwas bedeuten.
/// Andere Zeichen bleiben, wie sie sind (ein unnötig maskiertes `<` wäre
/// selbst ein Fehler).
fn regex_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Schreibt Seiten in den Index.
pub struct Writer {
    writer: IndexWriter,
    fields: Fields,
}

impl Writer {
    /// Fügt eine Seite hinzu und ersetzt dabei eine ältere Fassung derselben URL.
    pub fn add(&mut self, page: &Page) -> tantivy::Result<()> {
        let f = self.fields;
        self.writer
            .delete_term(Term::from_field_text(f.url, &page.url));
        // Wie bei der site:-Suche: ohne abschließenden Punkt.
        let host = url::Url::parse(&page.url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.trim_end_matches('.').to_owned()))
            .unwrap_or_default();
        self.writer.add_document(doc!(
            f.url => page.url.as_str(),
            f.host => host,
            f.title => page.title.as_str(),
            f.description => page.description.as_str(),
            f.body => page.body.as_str(),
        ))?;
        Ok(())
    }

    /// Entfernt eine Seite aus dem Index (z. B. weil sie jetzt `noindex`
    /// verlangt).
    pub fn remove(&mut self, url: &str) {
        self.writer
            .delete_term(Term::from_field_text(self.fields.url, url));
    }

    /// Schreibt alles Hinzugefügte dauerhaft weg.
    pub fn commit(&mut self) -> tantivy::Result<()> {
        self.writer.commit()?;
        Ok(())
    }

    /// Löscht den ganzen Index.
    pub fn clear(&mut self) -> tantivy::Result<()> {
        self.writer.delete_all_documents()?;
        self.writer.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(url: &str, title: &str, body: &str) -> Page {
        Page {
            url: url.into(),
            title: title.into(),
            body: body.into(),
            indexable: true,
            followable: true,
            ..Default::default()
        }
    }

    #[test]
    fn site_filter() {
        assert_eq!(
            split_site("rust site:https://www.Rust-Lang.org/learn buch"),
            ("rust buch".to_owned(), Some("rust-lang.org".to_owned()))
        );
        assert_eq!(split_site("site: x"), ("site: x".to_owned(), None));
        for (input, host) in [
            ("Site:Localhost:8080", "localhost"),
            ("site:müller.de", "xn--mller-kva.de"),
            ("site:example.com.", "example.com"),
            ("site:<x>", ""),
            ("site:/", ""),
        ] {
            assert_eq!(split_site(input).1.as_deref(), Some(host), "{input}");
        }
        let index = SearchIndex::in_memory().unwrap();
        let mut w = index.writer().unwrap();
        for (url, body) in [
            ("https://blog.rust-lang.org/a", "Rust Neuigkeiten"),
            ("https://www.rust-lang.org/b", "Rust lernen"),
            ("https://notrust-lang.org/c", "Rust woanders"),
            ("https://example.com/d", "Rust anderswo"),
        ] {
            w.add(&page(url, "Seite", body)).unwrap();
        }
        w.commit().unwrap();
        index.refresh();
        let r = index.search("rust site:rust-lang.org", 0, 10).unwrap();
        let mut urls: Vec<_> = r.hits.iter().map(|h| h.url.as_str()).collect();
        urls.sort();
        assert_eq!(
            urls,
            [
                "https://blog.rust-lang.org/a",
                "https://www.rust-lang.org/b"
            ]
        );
        assert!(index.contains("https://example.com/d"));
        assert!(!index.contains("https://example.com/"));
        // Nur site: ohne Suchwort listet alle Seiten des Hosts.
        assert_eq!(index.search("site:example.com", 0, 10).unwrap().total, 1);
        assert_eq!(
            index.search("site:EXAMPLE.com:443/", 0, 10).unwrap().total,
            1
        );
        // Leere Anfrage und ungültiger Host liefern nichts, keinen Fehler.
        assert_eq!(index.search("", 0, 10).unwrap().total, 0);
        assert_eq!(index.search("site:/", 0, 10).unwrap().total, 0);
        assert_eq!(index.search("rust site:<x>", 0, 10).unwrap().total, 0);
        let long = format!("site:{}", "a".repeat(5000));
        assert_eq!(index.search(&long, 0, 10).unwrap().total, 0);
    }

    #[test]
    fn finden_und_ersetzen() {
        let index = SearchIndex::in_memory().unwrap();
        let mut w = index.writer().unwrap();
        w.add(&page(
            "https://a.example/",
            "Rust Buch",
            "Das Rust Buch erklärt Ownership und Borrowing ausführlich.",
        ))
        .unwrap();
        w.add(&page(
            "https://b.example/",
            "Kochen",
            "Ein Rezept für Kaiserschmarrn.",
        ))
        .unwrap();
        w.commit().unwrap();
        index.refresh();
        assert_eq!(index.len(), 2);

        let r = index.search("ownership", 0, 10).unwrap();
        assert_eq!(r.total, 1);
        assert_eq!(r.hits[0].url, "https://a.example/");
        assert!(r.hits[0].snippet.to_lowercase().contains("ownership"));

        // Titel zählt mehr als Text.
        w.add(&page("https://c.example/", "Kaiserschmarrn", "Süß."))
            .unwrap();
        w.commit().unwrap();
        index.refresh();
        let r = index.search("kaiserschmarrn", 0, 10).unwrap();
        assert_eq!(r.hits[0].url, "https://c.example/");

        // Gleiche URL ersetzt den alten Eintrag.
        w.add(&page("https://a.example/", "Rust Buch 2", "Neu."))
            .unwrap();
        w.commit().unwrap();
        index.refresh();
        assert_eq!(index.len(), 3);
        assert_eq!(index.search("ownership", 0, 10).unwrap().total, 0);
    }

    #[test]
    fn kaputte_anfrage_ist_kein_fehler() {
        let index = SearchIndex::in_memory().unwrap();
        assert!(index.search("rust AND (", 0, 10).is_ok());
    }
}

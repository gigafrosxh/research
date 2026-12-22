//! Höflicher Web-Crawler.
//!
//! Regeln, an die sich der Crawler hält:
//! - `robots.txt` jedes Hosts wird gelesen und beachtet, auch `Crawl-delay`.
//! - Pro Host liegt mindestens [`CrawlConfig::delay`] zwischen zwei Abrufen.
//! - Nur HTML wird gelesen, höchstens [`MAX_BODY`] Bytes pro Seite.
//! - `noindex` und `nofollow` in Meta-Tags und Links werden respektiert.
//! - Der Crawler gibt sich als `RustyBot` mit Projekt-URL zu erkennen.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use texting_robots::Robot;
use ureq::ResponseExt;
use url::Url;

use crate::extract::{self, Page};
use crate::index::SearchIndex;

/// So meldet sich der Crawler bei Webservern.
pub const USER_AGENT: &str = concat!(
    "RustyBot/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/gigafrosxh/research)"
);
/// Name für die Regeln in `robots.txt`.
const ROBOT_NAME: &str = "RustyBot";
/// Größte Seite, die gelesen wird.
pub const MAX_BODY: u64 = 3 * 1024 * 1024;

/// Einstellungen für einen Crawl-Lauf.
#[derive(Clone, Debug)]
pub struct CrawlConfig {
    /// Start-URLs.
    pub seeds: Vec<Url>,
    /// Höchstens so viele Seiten abrufen.
    pub max_pages: usize,
    /// Höchstens so viele Klicks von einer Start-URL entfernt.
    pub max_depth: usize,
    /// Nur Links auf den Hosts der Start-URLs folgen.
    pub same_host: bool,
    /// Mindestabstand zwischen zwei Abrufen beim selben Host.
    pub delay: Duration,
    /// Zeitlimit pro Abruf.
    pub timeout: Duration,
}

impl Default for CrawlConfig {
    fn default() -> Self {
        Self {
            seeds: Vec::new(),
            max_pages: 200,
            max_depth: 3,
            same_host: true,
            delay: Duration::from_millis(1000),
            timeout: Duration::from_secs(15),
        }
    }
}

/// Meldungen während eines Laufs.
#[derive(Clone, Debug, PartialEq)]
pub enum CrawlEvent {
    /// Seite abgerufen und indexiert.
    Indexed {
        url: String,
        title: String,
        count: usize,
    },
    /// Seite übersprungen (robots.txt, kein HTML, noindex …).
    Skipped { url: String, reason: String },
    /// Abruf fehlgeschlagen.
    Failed { url: String, error: String },
    /// Lauf beendet.
    Finished { indexed: usize, stopped: bool },
}

/// Schalter, um einen laufenden Crawl anzuhalten.
#[derive(Clone, Default)]
pub struct StopHandle(Arc<AtomicBool>);

impl StopHandle {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Lässt einen Crawl laufen. Blockiert, bis er fertig ist; meldet jeden
/// Schritt über `on_event`.
pub fn crawl(
    config: &CrawlConfig,
    index: &SearchIndex,
    stop: &StopHandle,
    mut on_event: impl FnMut(CrawlEvent),
) -> tantivy::Result<usize> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_global(Some(config.timeout))
        .http_status_as_error(false)
        .build()
        .into();

    let allowed_hosts: HashSet<String> = config
        .seeds
        .iter()
        .filter_map(|u| u.host_str().map(str::to_owned))
        .collect();

    let mut frontier: VecDeque<(Url, usize)> =
        config.seeds.iter().cloned().map(|u| (u, 0)).collect();
    let mut seen: HashSet<String> = config.seeds.iter().map(|u| u.to_string()).collect();
    let mut robots: HashMap<String, Option<Robot>> = HashMap::new();
    let mut last_fetch: HashMap<String, Instant> = HashMap::new();

    // Gleicher Inhalt unter mehreren Adressen (z. B. "/" und "/index.html")
    // kommt nur einmal in den Index.
    let mut seen_content: HashSet<u64> = HashSet::new();
    let mut writer = index.writer()?;
    let mut indexed = 0usize;
    let mut fetched = 0usize;

    while let Some((url, depth)) = frontier.pop_front() {
        if stop.is_stopped() || fetched >= config.max_pages {
            break;
        }
        let Some(host) = url.host_str().map(str::to_owned) else {
            continue;
        };
        let origin = url.origin().ascii_serialization();

        // robots.txt einmal pro Host laden.
        let robot = robots
            .entry(origin.clone())
            .or_insert_with(|| fetch_robots(&agent, &origin));
        if let Some(robot) = robot {
            if !robot.allowed(url.as_str()) {
                on_event(CrawlEvent::Skipped {
                    url: url.to_string(),
                    reason: "robots.txt verbietet den Abruf".into(),
                });
                continue;
            }
        }
        let delay = robot
            .as_ref()
            .and_then(|r| r.delay)
            .map(|d| Duration::from_secs_f32(d.clamp(0.0, 30.0)))
            .unwrap_or(config.delay)
            .max(config.delay);

        // Höflich warten, wenn wir den Host gerade erst besucht haben.
        if let Some(last) = last_fetch.get(&host) {
            let wait = delay.saturating_sub(last.elapsed());
            if !wait.is_zero() {
                sleep_unless_stopped(wait, stop);
                if stop.is_stopped() {
                    break;
                }
            }
        }
        last_fetch.insert(host.clone(), Instant::now());
        fetched += 1;

        let page = match fetch_page(&agent, &url) {
            Ok(Some(page)) => page,
            Ok(None) => {
                on_event(CrawlEvent::Skipped {
                    url: url.to_string(),
                    reason: "kein HTML".into(),
                });
                continue;
            }
            Err(error) => {
                on_event(CrawlEvent::Failed {
                    url: url.to_string(),
                    error,
                });
                continue;
            }
        };

        if page.followable && depth < config.max_depth {
            for link in &page.links {
                let allowed =
                    !config.same_host || link.host_str().is_some_and(|h| allowed_hosts.contains(h));
                if allowed && seen.insert(link.to_string()) {
                    frontier.push_back((link.clone(), depth + 1));
                }
            }
        }

        let mut hasher = DefaultHasher::new();
        (&page.title, &page.body).hash(&mut hasher);
        if !seen_content.insert(hasher.finish()) {
            on_event(CrawlEvent::Skipped {
                url: url.to_string(),
                reason: "gleicher Inhalt wie eine andere Seite".into(),
            });
            continue;
        }

        if page.indexable {
            writer.add(&page)?;
            indexed += 1;
            on_event(CrawlEvent::Indexed {
                url: page.url.clone(),
                title: page.title.clone(),
                count: indexed,
            });
            if indexed % 20 == 0 {
                writer.commit()?;
            }
        } else {
            on_event(CrawlEvent::Skipped {
                url: url.to_string(),
                reason: "Seite will nicht in den Index (noindex)".into(),
            });
        }
    }

    writer.commit()?;
    index.refresh();
    on_event(CrawlEvent::Finished {
        indexed,
        stopped: stop.is_stopped(),
    });
    Ok(indexed)
}

fn sleep_unless_stopped(total: Duration, stop: &StopHandle) {
    let step = Duration::from_millis(50);
    let start = Instant::now();
    while start.elapsed() < total && !stop.is_stopped() {
        std::thread::sleep(step.min(total.saturating_sub(start.elapsed())));
    }
}

fn fetch_robots(agent: &ureq::Agent, origin: &str) -> Option<Robot> {
    let mut response = agent.get(&format!("{origin}/robots.txt")).call().ok()?;
    if response.status().as_u16() != 200 {
        // Keine robots.txt heißt: alles erlaubt.
        return None;
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_to_vec()
        .ok()?;
    Robot::new(ROBOT_NAME, &body).ok()
}

/// Ruft eine Seite ab. `Ok(None)` heißt: erreichbar, aber kein HTML.
fn fetch_page(agent: &ureq::Agent, url: &Url) -> Result<Option<Page>, String> {
    let mut response = agent.get(url.as_str()).call().map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    let is_html = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("text/html") || ct.contains("application/xhtml"));
    if !is_html {
        return Ok(None);
    }
    // Nach Weiterleitungen gilt die endgültige Adresse.
    let final_url = response
        .get_uri()
        .to_string()
        .parse::<Url>()
        .unwrap_or_else(|_| url.clone());
    let html = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_string()
        .map_err(|e| e.to_string())?;
    Ok(Some(extract::extract(&final_url, &html)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Winziger HTTP-Server für Tests, ganz ohne Internet.
    fn serve(pages: Vec<(&'static str, &'static str, &'static str)>) -> Url {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                // Rest der Kopfzeilen überspringen.
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut stream = stream;
                match pages.iter().find(|(p, _, _)| *p == path) {
                    Some((_, ct, body)) => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                    }
                    None => {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        );
                    }
                }
            }
        });
        Url::parse(&format!("http://{addr}/")).unwrap()
    }

    #[test]
    fn crawlt_folgt_links_und_beachtet_robots() {
        let base = serve(vec![
            (
                "/robots.txt",
                "text/plain",
                "User-agent: *\nDisallow: /privat\n",
            ),
            (
                "/",
                "text/html",
                r#"<title>Start</title><a href="/a">A</a><a href="/privat">P</a><a href="/bild.png">B</a>"#,
            ),
            (
                "/a",
                "text/html",
                r#"<title>Seite A</title><p>Kaiserschmarrn mit Rosinen</p><a href="/b">B</a>"#,
            ),
            (
                "/b",
                "text/html",
                r#"<head><meta name="robots" content="noindex"></head><title>B</title>"#,
            ),
            ("/privat", "text/html", "<title>Geheim</title>"),
            ("/bild.png", "image/png", "PNG"),
        ]);
        let index = SearchIndex::in_memory().unwrap();
        let config = CrawlConfig {
            seeds: vec![base.clone()],
            delay: Duration::from_millis(1),
            ..Default::default()
        };
        let mut events = Vec::new();
        let n = crawl(&config, &index, &StopHandle::default(), |e| events.push(e)).unwrap();

        assert_eq!(n, 2, "Start und A, nicht B (noindex), nicht privat");
        assert!(events.iter().any(|e| matches!(e,
            CrawlEvent::Skipped { url, .. } if url.ends_with("/privat"))));
        assert!(events.iter().any(|e| matches!(e,
            CrawlEvent::Skipped { reason, .. } if reason == "kein HTML")));
        let r = index.search("kaiserschmarrn", 0, 10).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].title, "Seite A");
        assert!(matches!(
            events.last(),
            Some(CrawlEvent::Finished {
                indexed: 2,
                stopped: false
            })
        ));
    }

    #[test]
    fn stop_haelt_sofort_an() {
        let base = serve(vec![("/", "text/html", "<title>x</title>")]);
        let index = SearchIndex::in_memory().unwrap();
        let stop = StopHandle::default();
        stop.stop();
        let config = CrawlConfig {
            seeds: vec![base],
            ..Default::default()
        };
        let n = crawl(&config, &index, &stop, |_| {}).unwrap();
        assert_eq!(n, 0);
    }
}

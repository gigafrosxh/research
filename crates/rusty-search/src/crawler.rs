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
use std::io::Read;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use texting_robots::Robot;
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
    /// Start-Adressen dürfen auf private oder lokale Netze zeigen (etwa
    /// `localhost:8080`, wenn jemand das selbst eingibt). Für automatisch
    /// abgerufene Adressen, etwa besuchte Seiten, muss das aus sein.
    pub private_seeds: bool,
    /// Seiten, deren endgültige Adresse (nach Weiterleitungen) schon im
    /// Index steht, nicht ersetzen. Für besuchte Seiten: Eine bewusst
    /// gecrawlte Seite darf nicht zum Verlaufseintrag werden.
    pub skip_existing: bool,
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
            private_seeds: true,
            skip_existing: false,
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

/// Höchstzahl Weiterleitungen pro Abruf.
const MAX_REDIRECTS: usize = 5;
/// Größte `robots.txt`, die gelesen wird (wie bei Google: 500 KiB, der Rest
/// wird ignoriert).
const MAX_ROBOTS: u64 = 500 * 1024;
/// Höchstzahl wartender Adressen. Schützt den Speicher bei riesigen Websites.
pub const MAX_FRONTIER: usize = 50_000;

/// Lässt einen Crawl laufen. Blockiert, bis er fertig ist; meldet jeden
/// Schritt über `on_event`.
pub fn crawl(
    config: &CrawlConfig,
    index: &SearchIndex,
    stop: &StopHandle,
    mut on_event: impl FnMut(CrawlEvent),
) -> tantivy::Result<usize> {
    let mut fetcher = Fetcher::new(config, stop);

    let mut frontier: VecDeque<(Url, usize)> =
        config.seeds.iter().cloned().map(|u| (u, 0)).collect();
    let mut seen: HashSet<String> = config.seeds.iter().map(|u| u.to_string()).collect();

    // Gleicher Inhalt unter mehreren Adressen (z. B. "/" und "/index.html")
    // kommt nur einmal in den Index.
    let mut seen_content: HashSet<u64> = HashSet::new();
    let mut writer = index.writer()?;
    let mut indexed = 0usize;

    while let Some((url, depth)) = frontier.pop_front() {
        if stop.is_stopped() || fetcher.fetched >= config.max_pages {
            break;
        }
        let page = match fetcher.fetch_page(&url) {
            Outcome::Page(page) => page,
            Outcome::Skipped(reason) => {
                on_event(CrawlEvent::Skipped {
                    url: url.to_string(),
                    reason,
                });
                continue;
            }
            Outcome::Failed(error) => {
                on_event(CrawlEvent::Failed {
                    url: url.to_string(),
                    error,
                });
                continue;
            }
            Outcome::Stopped => break,
        };

        if page.followable && depth < config.max_depth {
            for link in &page.links {
                if frontier.len() >= MAX_FRONTIER {
                    break;
                }
                if fetcher.guard.host_allowed(link) && seen.insert(link.to_string()) {
                    frontier.push_back((link.clone(), depth + 1));
                }
            }
        }

        if !page.indexable {
            // Seiten, die jetzt noindex verlangen, auch aus älteren Läufen
            // entfernen.
            writer.remove(&page.url);
            writer.remove(url.as_str());
            on_event(CrawlEvent::Skipped {
                url: url.to_string(),
                reason: "Seite will nicht in den Index (noindex)".into(),
            });
            continue;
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

        if config.skip_existing && index.contains(&page.url) {
            on_event(CrawlEvent::Skipped {
                url: url.to_string(),
                reason: "schon im Index".into(),
            });
            continue;
        }
        writer.add(&page)?;
        indexed += 1;
        on_event(CrawlEvent::Indexed {
            url: page.url.clone(),
            title: page.title.clone(),
            count: indexed,
        });
        if indexed.is_multiple_of(20) {
            writer.commit()?;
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

/// Ergebnis eines Seitenabrufs.
enum Outcome {
    Page(Page),
    Skipped(String),
    Failed(String),
    Stopped,
}

/// Was `robots.txt` für einen Host erlaubt.
enum Rules {
    /// Keine robots.txt (4xx): alles erlaubt.
    AllowAll,
    /// Server nicht erreichbar oder 5xx: vorerst nichts abrufen.
    DisallowAll,
    Robot(Box<Robot>),
}

impl Rules {
    fn allowed(&self, url: &Url) -> bool {
        match self {
            Rules::AllowAll => true,
            Rules::DisallowAll => false,
            Rules::Robot(r) => r.allowed(url.as_str()),
        }
    }

    fn delay(&self) -> Option<f32> {
        match self {
            Rules::Robot(r) => r.delay.filter(|d| d.is_finite()),
            _ => None,
        }
    }
}

/// Entscheidet, welche Adressen der Crawler überhaupt ansprechen darf.
struct Guard {
    same_host: bool,
    /// Hosts der Start-Adressen.
    seed_hosts: HashSet<String>,
    /// Start-Hosts, die auf private oder lokale Adressen zeigen. Nur diese
    /// dürfen privat sein: Wer `http://localhost:8080` selbst als Start
    /// angibt, will das. Links und Weiterleitungen dürfen den Crawler aber
    /// nicht ins lokale Netz schicken (SSRF).
    private_seed_hosts: HashSet<(String, u16)>,
}

impl Guard {
    fn new(config: &CrawlConfig) -> Self {
        let seed_hosts: HashSet<String> = config
            .seeds
            .iter()
            .filter_map(|u| u.host_str().map(str::to_owned))
            .collect();
        let private_seed_hosts = config
            .seeds
            .iter()
            .filter(|_| config.private_seeds)
            // Nur Hosts, die sich tatsächlich privat auflösen; ein
            // DNS-Fehler gibt nichts frei.
            .filter(|u| resolve(u).is_some_and(|ips| ips.iter().any(|ip| !is_public(*ip))))
            .filter_map(host_port)
            .collect();
        Self {
            same_host: config.same_host,
            seed_hosts,
            private_seed_hosts,
        }
    }

    /// Darf einem Link auf diese Adresse gefolgt werden (ohne DNS)?
    fn host_allowed(&self, url: &Url) -> bool {
        !self.same_host || url.host_str().is_some_and(|h| self.seed_hosts.contains(h))
    }

    /// Vollständige Prüfung direkt vor dem Verbinden, auch für jedes Ziel
    /// einer Weiterleitung.
    fn check(&self, url: &Url) -> Result<(), String> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("Schema {} wird nicht abgerufen", url.scheme()));
        }
        let Some(host) = url.host_str() else {
            return Err("Adresse ohne Host".into());
        };
        if !self.host_allowed(url) {
            return Err(format!("{host} gehört nicht zu den Start-Websites"));
        }
        let exempt = host_port(url).is_some_and(|hp| self.private_seed_hosts.contains(&hp));
        if !exempt && resolves_private(url) {
            return Err(format!("{host} zeigt auf eine lokale oder private Adresse"));
        }
        Ok(())
    }
}

/// Löst Namen auf wie ureq selbst, lässt aber nur öffentliche Adressen
/// durch (außer für ausdrücklich lokale Start-Adressen). Ein Proxy wird
/// nicht gefiltert: Dann löst er die Ziele auf, nicht Rusty.
#[derive(Debug)]
struct GuardResolver {
    private_ok: HashSet<(String, u16)>,
}

impl ureq::unversioned::resolver::Resolver for GuardResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        use ureq::unversioned::resolver::DefaultResolver;
        let all = DefaultResolver::default().resolve(uri, config, timeout)?;
        let host = uri.host().unwrap_or_default().trim_matches(['[', ']']);
        let port = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            });
        let is_proxy = config
            .proxy()
            .is_some_and(|p| p.host().trim_matches(['[', ']']) == host && p.port() == port);
        if is_proxy || self.private_ok.contains(&(host.to_owned(), port)) {
            return Ok(all);
        }
        let mut allowed = self.empty();
        for addr in all.iter().filter(|a| is_public(a.ip())) {
            allowed.push(*addr);
        }
        if allowed.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(allowed)
    }
}

/// Host und Port: Eine lokale Start-Adresse gibt nur genau diesen Port frei.
fn host_port(url: &Url) -> Option<(String, u16)> {
    // IPv6 ohne Klammern, wie der Resolver den Host sieht.
    let host = url.host_str()?.trim_matches(['[', ']']).to_owned();
    Some((host, url.port_or_known_default()?))
}

/// `true`, wenn die Adresse auf ein lokales oder privates Netz zeigt.
pub fn is_private_url(url: &Url) -> bool {
    resolves_private(url)
}

/// IP-Adressen des Hosts; `None`, wenn er sich nicht auflösen lässt.
fn resolve(url: &Url) -> Option<Vec<IpAddr>> {
    use std::net::ToSocketAddrs;
    let host = url.host()?;
    let port = url.port_or_known_default().unwrap_or(80);
    match host {
        url::Host::Ipv4(ip) => Some(vec![IpAddr::V4(ip)]),
        url::Host::Ipv6(ip) => Some(vec![IpAddr::V6(ip)]),
        url::Host::Domain(name) => (name, port)
            .to_socket_addrs()
            .ok()
            .map(|addrs| addrs.map(|a| a.ip()).collect()),
    }
}

/// `true`, wenn der Host auf mindestens eine nicht öffentliche IP zeigt
/// oder sich nicht auflösen lässt. Ein DNS-Fehler gilt als privat: Sonst
/// könnte ein Name bei der Prüfung scheitern und beim Abruf ins lokale
/// Netz zeigen.
fn resolves_private(url: &Url) -> bool {
    match resolve(url) {
        Some(ips) => ips.is_empty() || ips.iter().any(|ip| !is_public(*ip)),
        None => true,
    }
}

/// Öffentlich erreichbare Adresse? Schließt Loopback, private Netze,
/// Link-Local (inkl. Cloud-Metadaten 169.254.169.254), CGNAT,
/// Dokumentations- und Sondernetze aus.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xC0) == 64)
                || (o[0] == 198 && (o[1] & 0xFE) == 18)
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            let embedded = |hi: u16, lo: u16| {
                IpAddr::V4(std::net::Ipv4Addr::new(
                    (hi >> 8) as u8,
                    hi as u8,
                    (lo >> 8) as u8,
                    lo as u8,
                ))
            };
            // IPv4 in IPv6 verpackt: ::a.b.c.d (veraltet), NAT64
            // 64:ff9b::/96 und 6to4 2002::/16 auf die IPv4 prüfen.
            if seg[..6] == [0; 6] && !(v6.is_loopback() || v6.is_unspecified()) {
                return is_public(embedded(seg[6], seg[7]));
            }
            if seg[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return is_public(embedded(seg[6], seg[7]));
            }
            if seg[0] == 0x2002 {
                return is_public(embedded(seg[1], seg[2]));
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xFE00) == 0xFC00
                || (seg[0] & 0xFFC0) == 0xFE80
                || (seg[0] == 0x2001 && seg[1] == 0x0DB8))
        }
    }
}

/// Ruft Seiten ab und hält dabei robots.txt, Wartezeiten und die
/// Adressprüfung für jeden einzelnen Schritt ein, auch für Weiterleitungen.
struct Fetcher<'a> {
    agent: ureq::Agent,
    guard: Guard,
    robots: HashMap<String, Rules>,
    last_fetch: HashMap<String, Instant>,
    delay: Duration,
    stop: &'a StopHandle,
    /// Anzahl tatsächlicher Seitenabrufe (für `max_pages`).
    fetched: usize,
}

impl<'a> Fetcher<'a> {
    fn new(config: &CrawlConfig, stop: &'a StopHandle) -> Self {
        let guard = Guard::new(config);
        let agent_config = ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .timeout_global(Some(config.timeout))
            .http_status_as_error(false)
            // Weiterleitungen verfolgen wir selbst, um jedes Ziel zu prüfen.
            .max_redirects(0)
            // Ein Proxy löst Ziele selbst auf, an der Adressprüfung vorbei.
            // Nur wer es ausdrücklich will, crawlt über den System-Proxy.
            .proxy(if std::env::var_os("RUSTY_CRAWLER_PROXY").is_some() {
                ureq::Proxy::try_from_env()
            } else {
                None
            })
            .build();
        // Verbunden wird nur mit Adressen, die beim Verbinden selbst geprüft
        // wurden: Ein Name, der bei der Prüfung öffentlich war und beim
        // Abruf auf 127.0.0.1 zeigt (DNS-Rebinding), kommt so nicht durch.
        let agent = ureq::Agent::with_parts(
            agent_config,
            ureq::unversioned::transport::DefaultConnector::new(),
            GuardResolver {
                private_ok: guard.private_seed_hosts.clone(),
            },
        );
        Self {
            agent,
            guard,
            robots: HashMap::new(),
            last_fetch: HashMap::new(),
            delay: config.delay,
            stop,
            fetched: 0,
        }
    }

    fn fetch_page(&mut self, url: &Url) -> Outcome {
        let mut current = url.clone();
        for _ in 0..=MAX_REDIRECTS {
            if let Err(reason) = self.guard.check(&current) {
                return Outcome::Skipped(reason);
            }
            let origin = current.origin().ascii_serialization();
            if !self.robots.contains_key(&origin) {
                let rules = self.fetch_robots(&current);
                self.robots.insert(origin.clone(), rules);
            }
            let rules = &self.robots[&origin];
            if !rules.allowed(&current) {
                return Outcome::Skipped(match rules {
                    Rules::DisallowAll => "robots.txt nicht erreichbar, Abruf vertagt".into(),
                    _ => "robots.txt verbietet den Abruf".into(),
                });
            }
            let delay = rules
                .delay()
                .map(|d| Duration::from_secs_f32(d.clamp(0.0, 30.0)))
                .unwrap_or(self.delay)
                .max(self.delay);
            if !self.wait_for_host(&current, delay) {
                return Outcome::Stopped;
            }
            self.fetched += 1;

            let mut response = match self.agent.get(current.as_str()).call() {
                Ok(r) => r,
                Err(e) => return Outcome::Failed(e.to_string()),
            };
            let status = response.status().as_u16();
            if (300..400).contains(&status) {
                let next = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|loc| current.join(loc).ok());
                match next {
                    Some(next) => {
                        current = next;
                        continue;
                    }
                    None => return Outcome::Failed(format!("HTTP {status} ohne Ziel")),
                }
            }
            if !(200..300).contains(&status) {
                return Outcome::Failed(format!("HTTP {status}"));
            }
            let content_type = header(&response, "content-type").unwrap_or_default();
            let ct = content_type.to_ascii_lowercase();
            if !(ct.contains("text/html") || ct.contains("application/xhtml")) {
                return Outcome::Skipped("kein HTML".into());
            }
            let header_robots: Vec<String> = response
                .headers()
                .get_all("x-robots-tag")
                .iter()
                .filter_map(|v| v.to_str().ok().map(str::to_owned))
                .collect();
            let bytes = match response
                .body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_to_vec()
            {
                Ok(b) => b,
                Err(e) => return Outcome::Failed(e.to_string()),
            };
            let html = decode(&bytes, &content_type);
            if extract::estimated_nesting(&html) > extract::MAX_NESTING {
                return Outcome::Skipped("HTML zu tief verschachtelt".into());
            }
            let mut page = extract::extract(&current, &html);
            let (index, follow) = extract::robots_directives(&header_robots);
            page.indexable &= index;
            page.followable &= follow;
            return Outcome::Page(page);
        }
        Outcome::Failed(format!("mehr als {MAX_REDIRECTS} Weiterleitungen"))
    }

    /// Wartet den Mindestabstand zum letzten Abruf beim selben Host ab.
    /// `false`, wenn währenddessen gestoppt wurde.
    fn wait_for_host(&mut self, url: &Url, delay: Duration) -> bool {
        let host = url.host_str().unwrap_or_default().to_owned();
        if let Some(last) = self.last_fetch.get(&host) {
            let wait = delay.saturating_sub(last.elapsed());
            if !wait.is_zero() {
                sleep_unless_stopped(wait, self.stop);
            }
        }
        if self.stop.is_stopped() {
            return false;
        }
        self.last_fetch.insert(host, Instant::now());
        true
    }

    /// Lädt `robots.txt` für den Host von `url`, folgt dabei bis zu fünf
    /// geprüften Weiterleitungen. Regeln wie bei Google: 4xx heißt alles
    /// erlaubt, 5xx oder keine Verbindung heißt vorerst nichts erlaubt.
    fn fetch_robots(&mut self, url: &Url) -> Rules {
        let Ok(mut current) = url.join("/robots.txt") else {
            return Rules::AllowAll;
        };
        for _ in 0..=MAX_REDIRECTS {
            // Zeigt robots.txt auf ein Ziel, das wir nicht abrufen dürfen,
            // gilt die Website als gesperrt (nicht als „alles erlaubt“).
            if self.guard.check(&current).is_err() {
                return Rules::DisallowAll;
            }
            // Auch robots.txt zählt als Abruf beim Host (Wartezeit).
            if let Some(host) = current.host_str() {
                self.last_fetch.insert(host.to_owned(), Instant::now());
            }
            let mut response = match self.agent.get(current.as_str()).call() {
                Ok(r) => r,
                Err(_) => return Rules::DisallowAll,
            };
            let status = response.status().as_u16();
            match status {
                200..=299 => {
                    let mut body = Vec::new();
                    let read = response
                        .body_mut()
                        .with_config()
                        .limit(MAX_BODY)
                        .reader()
                        .take(MAX_ROBOTS)
                        .read_to_end(&mut body);
                    if read.is_err() {
                        return Rules::DisallowAll;
                    }
                    return match Robot::new(ROBOT_NAME, &body) {
                        Ok(robot) => Rules::Robot(Box::new(robot)),
                        Err(_) => Rules::AllowAll,
                    };
                }
                300..=399 => {
                    match header(&response, "location").and_then(|l| current.join(&l).ok()) {
                        Some(next) => current = next,
                        None => return Rules::AllowAll,
                    }
                }
                // 429: Der Server bittet um Pause, also vorerst nichts.
                429 => return Rules::DisallowAll,
                400..=499 => return Rules::AllowAll,
                _ => return Rules::DisallowAll,
            }
        }
        Rules::AllowAll
    }
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

/// Wandelt den Seiteninhalt in Text um. Zeichensatz aus dem Header, sonst
/// aus `<meta charset>` in den ersten 1024 Bytes, sonst UTF-8. Ein BOM geht
/// immer vor.
pub fn decode(bytes: &[u8], content_type: &str) -> String {
    let content_type = content_type.to_ascii_lowercase();
    let from_header = content_type
        .split(';')
        .filter_map(|p| p.trim().strip_prefix("charset="))
        .next()
        .map(|c| c.trim_matches(['"', '\'']).to_owned());
    let from_meta = || {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
        let i = head.find("charset=")?;
        let rest = head[i + 8..].trim_start_matches(['"', '\'']);
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(rest.len());
        Some(rest[..end].to_owned())
    };
    let label = from_header.or_else(from_meta);
    let encoding = label
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (text, _, _) = encoding.decode(bytes);
    text.into_owned()
}

fn sleep_unless_stopped(total: Duration, stop: &StopHandle) {
    let step = Duration::from_millis(50);
    let start = Instant::now();
    while start.elapsed() < total && !stop.is_stopped() {
        std::thread::sleep(step.min(total.saturating_sub(start.elapsed())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv6_host_ohne_klammern() {
        let url = Url::parse("http://[::1]:8080/a").unwrap();
        assert_eq!(host_port(&url), Some(("::1".to_owned(), 8080)));
    }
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
                    // "RAW": body ist die komplette Antwort samt Statuszeile.
                    Some((_, "RAW", raw)) => {
                        let _ = write!(stream, "{raw}");
                    }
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

    #[test]
    fn weiterleitung_ins_private_netz_wird_blockiert() {
        let base = serve(vec![
            (
                "/",
                "text/html",
                r#"<title>Start</title><a href="/weg">weg</a><a href="/zu-metadaten">m</a>"#,
            ),
            (
                "/weg",
                "RAW",
                "HTTP/1.1 302 Found\r\nLocation: http://10.0.0.1/admin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ),
            (
                "/zu-metadaten",
                "RAW",
                "HTTP/1.1 301 Moved\r\nLocation: http://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ),
        ]);
        let index = SearchIndex::in_memory().unwrap();
        let config = CrawlConfig {
            seeds: vec![base],
            same_host: false,
            delay: Duration::from_millis(1),
            timeout: Duration::from_secs(2),
            private_seeds: true,
            ..Default::default()
        };
        let mut events = Vec::new();
        crawl(&config, &index, &StopHandle::default(), |e| events.push(e)).unwrap();
        let blocked = events
            .iter()
            .filter(
                |e| matches!(e, CrawlEvent::Skipped { reason, .. } if reason.contains("private")),
            )
            .count();
        assert_eq!(blocked, 2, "{events:?}");
    }

    #[test]
    fn robots_mit_serverfehler_sperrt() {
        let base = serve(vec![
            (
                "/robots.txt",
                "RAW",
                "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            ),
            ("/", "text/html", "<title>Start</title>"),
        ]);
        let index = SearchIndex::in_memory().unwrap();
        let config = CrawlConfig {
            seeds: vec![base],
            delay: Duration::from_millis(1),
            ..Default::default()
        };
        let n = crawl(&config, &index, &StopHandle::default(), |_| {}).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn x_robots_tag_wird_beachtet() {
        // Ohne Content-Length: Der Körper endet mit dem Schließen der Verbindung.
        let base = serve(vec![
            (
                "/",
                "RAW",
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<title>M\u{fc}nchen</title><a href=\"/nein\">n</a>",
            ),
            (
                "/nein",
                "RAW",
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nX-Robots-Tag: none\r\nConnection: close\r\n\r\n<title>Nein</title>",
            ),
        ]);
        let index = SearchIndex::in_memory().unwrap();
        let config = CrawlConfig {
            seeds: vec![base],
            delay: Duration::from_millis(1),
            ..Default::default()
        };
        let mut events = Vec::new();
        let n = crawl(&config, &index, &StopHandle::default(), |e| events.push(e)).unwrap();
        assert_eq!(n, 1, "{events:?}");
        let r = index.search("münchen", 0, 10).unwrap();
        assert_eq!(r.hits.len(), 1);
        assert_eq!(r.hits[0].title, "München");
    }

    #[test]
    fn oeffentliche_und_private_adressen() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2002:7f00:1::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "140.82.112.3", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn zeichensatz_aus_header_ohne_gross_klein() {
        assert!(decode(b"Gr\xfc\xdfe", "text/html; Charset=ISO-8859-1").contains("Grüße"));
    }

    #[test]
    fn zeichensatz_aus_meta() {
        let bytes = b"<meta charset=\"windows-1252\"><p>Gr\xfc\xdfe</p>";
        assert!(decode(bytes, "text/html").contains("Grüße"));
        assert!(decode("Grüße".as_bytes(), "text/html").contains("Grüße"));
    }

    #[test]
    fn resolver_laesst_lokale_adressen_nur_fuer_freigegebene_zu() {
        use ureq::unversioned::resolver::Resolver;
        let config = ureq::Agent::config_builder().proxy(None).build();
        let timeout = || ureq::unversioned::transport::NextTimeout {
            after: std::time::Duration::from_secs(5).into(),
            reason: ureq::Timeout::Resolve,
            per_read: None,
            per_write: None,
        };
        let uri: ureq::http::Uri = "http://localhost:8080/".parse().unwrap();
        let strict = GuardResolver {
            private_ok: HashSet::new(),
        };
        assert!(strict.resolve(&uri, &config, timeout()).is_err());
        let open = GuardResolver {
            private_ok: HashSet::from([("localhost".to_owned(), 8080)]),
        };
        assert!(open.resolve(&uri, &config, timeout()).is_ok());
    }
}

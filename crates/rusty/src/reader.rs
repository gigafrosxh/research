//! Leseansicht: zeigt den Hauptinhalt einer Seite ohne Navigation,
//! Werbung und Seitenleisten in ruhiger Schrift im Rusty-Design.
//!
//! Den Inhalt liest ein Skript in der Seite aus (Servo hat keine eigene
//! Leseansicht). Es gibt Titel und Blöcke als JSON zurück; gezeichnet wird
//! in egui, damit die Ansicht zum restlichen Programm passt.

use serde::Deserialize;

/// Ein Stück Text, optional mit Link.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Span {
    pub text: String,
    #[serde(default)]
    pub href: Option<String>,
}

/// Ein Absatz, eine Überschrift, ein Listenpunkt …
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Block {
    /// h1–h4, p, li, quote oder pre.
    pub kind: String,
    pub spans: Vec<Span>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Article {
    pub title: String,
    #[serde(default)]
    pub site: String,
    pub blocks: Vec<Block>,
}

impl Article {
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| format!("Leseansicht: {e}"))
    }

    /// Geschätzte Lesezeit in Minuten (etwa 200 Wörter pro Minute).
    pub fn minutes(&self) -> usize {
        let words: usize = self
            .blocks
            .iter()
            .flat_map(|b| &b.spans)
            .map(|s| s.text.split_whitespace().count())
            .sum();
        words.div_ceil(200).max(1)
    }
}

/// Liest den Hauptinhalt aus: `article`, sonst `main`, sonst das größte
/// Element mit viel Absatztext. Navigation, Kopf- und Fußzeilen,
/// Seitenleisten und Formulare fallen weg. Gibt JSON als Text zurück.
pub const SCRIPT: &str = r##"(function () {
  const SKIP = "nav,header,footer,aside,form,script,style,noscript,iframe,button,[role=navigation],[role=banner],[role=contentinfo],[aria-hidden=true]";
  function score(el) {
    let n = 0;
    for (const p of el.querySelectorAll("p")) n += (p.textContent || "").trim().length;
    return n;
  }
  let root = document.querySelector("article") || document.querySelector("main") || document.querySelector("[role=main]");
  if (!root) {
    root = document.body;
    let best = 0;
    for (const el of document.querySelectorAll("div,section")) {
      const s = score(el);
      if (s > best * 1.3 && s > 200) { best = s; root = el; }
    }
  }
  const blocks = [];
  const LIMIT = 4000;
  function spans(el) {
    const out = [];
    function walk(node, href) {
      if (node.nodeType === 3) {
        const t = node.nodeValue.replace(/\s+/g, " ");
        if (t) out.push(href ? { text: t, href } : { text: t });
        return;
      }
      if (node.nodeType !== 1 || node.matches(SKIP)) return;
      let h = href;
      if (node.tagName === "A" && node.href && /^https?:/.test(node.href)) h = node.href;
      if (node.tagName === "BR") { out.push({ text: "\n" }); return; }
      for (const c of node.childNodes) walk(c, h);
    }
    walk(el, null);
    return out;
  }
  const kinds = { H1: "h1", H2: "h2", H3: "h3", H4: "h4", P: "p", LI: "li", BLOCKQUOTE: "quote", PRE: "pre" };
  for (const el of root.querySelectorAll("h1,h2,h3,h4,p,li,blockquote,pre")) {
    if (blocks.length >= LIMIT) break;
    if (el.closest(SKIP)) continue;
    // Verschachtelte Blöcke nur einmal: ein <p> im <li> zählt zum <li>.
    if (el.parentElement && el.parentElement.closest("li,blockquote,pre") && el.tagName !== "PRE") continue;
    const kind = kinds[el.tagName];
    let sp = kind === "pre" ? [{ text: el.textContent }] : spans(el);
    const text = sp.map(s => s.text).join("").trim();
    if (!text) continue;
    if (kind === "p" && text.length < 2) continue;
    blocks.push({ kind, spans: sp });
  }
  return JSON.stringify({ title: document.title || "", site: location.hostname, blocks });
})()"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liest_json() {
        let json = r#"{"title":"T","site":"x.org","blocks":[
            {"kind":"h1","spans":[{"text":"Titel"}]},
            {"kind":"p","spans":[{"text":"Ein "},{"text":"Link","href":"https://x.org/a"}]}
        ]}"#;
        let a = Article::parse(json).unwrap();
        assert_eq!(a.blocks.len(), 2);
        assert_eq!(
            a.blocks[1].spans[1].href.as_deref(),
            Some("https://x.org/a")
        );
        assert_eq!(a.minutes(), 1);
        assert!(Article::parse("kaputt").is_err());
    }
}

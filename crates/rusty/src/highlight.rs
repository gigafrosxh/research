//! Syntaxfarben und Markdown für die Vorschau im Explorer.
//!
//! Absichtlich klein: ein Tokenizer, der Schlüsselwörter, Typen,
//! Zeichenketten, Kommentare und Zahlen erkennt. Er muss nicht jede
//! Sprache exakt verstehen, nur beim Lesen helfen, und darf auf keinem
//! Text hängen bleiben oder abstürzen.

use std::ops::Range;
use std::path::Path;

use eframe::egui::{self, Color32, FontId, RichText, text::LayoutJob};

use crate::theme;

/// Art eines Abschnitts im Quelltext.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Keyword,
    Type,
    String,
    Comment,
    Number,
    /// Makros, Attribute, Dekoratoren und Tags.
    Meta,
}

/// Regeln einer Sprache.
pub struct Lang {
    pub name: &'static str,
    keywords: &'static [&'static str],
    types: &'static [&'static str],
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static [char],
    /// Großgeschriebene Wörter als Typ färben.
    capital_types: bool,
    /// Zeichen, das Makros/Attribute/Dekoratoren einleitet (`#`, `@`).
    meta_prefix: Option<char>,
    /// Bei Rust: `name!` ist ein Makro, `'a` ist eine Lebensdauer.
    rust_like: bool,
    /// Bei HTML/XML: alles in `<…>` ist ein Tag.
    markup: bool,
    /// Schlüssel vor `:` oder `=` färben (TOML, YAML, INI).
    keys: bool,
    /// `"""…"""` und `'''…'''` als mehrzeilige Zeichenketten (Python).
    triple_quotes: bool,
}

const RUST: Lang = Lang {
    name: "Rust",
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
        "true", "type", "unsafe", "use", "where", "while", "yield",
    ],
    types: &[
        "bool", "char", "f32", "f64", "i8", "i16", "i32", "i64", "i128", "isize", "str", "u8",
        "u16", "u32", "u64", "u128", "usize",
    ],
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: &['"'],
    capital_types: true,
    meta_prefix: Some('#'),
    rust_like: true,
    markup: false,
    keys: false,
    triple_quotes: false,
};

const C_LIKE_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "auto",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "constexpr",
    "continue",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "extends",
    "extern",
    "false",
    "final",
    "finally",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "inline",
    "instanceof",
    "interface",
    "namespace",
    "new",
    "null",
    "nullptr",
    "override",
    "package",
    "private",
    "protected",
    "public",
    "record",
    "return",
    "sealed",
    "sizeof",
    "static",
    "struct",
    "super",
    "switch",
    "synchronized",
    "template",
    "this",
    "throw",
    "throws",
    "true",
    "try",
    "typedef",
    "typename",
    "union",
    "using",
    "var",
    "virtual",
    "void",
    "volatile",
    "while",
    "yield",
];

const C_LIKE_TYPES: &[&str] = &[
    "boolean", "byte", "char", "double", "float", "int", "long", "short", "signed", "unsigned",
    "bool", "size_t", "int8_t", "int16_t", "int32_t", "int64_t", "uint8_t", "uint16_t", "uint32_t",
    "uint64_t",
];

const JAVA: Lang = Lang {
    name: "Java",
    keywords: C_LIKE_KEYWORDS,
    types: C_LIKE_TYPES,
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: &['"', '\''],
    capital_types: true,
    meta_prefix: Some('@'),
    rust_like: false,
    markup: false,
    keys: false,
    triple_quotes: false,
};

const C: Lang = Lang {
    name: "C/C++",
    meta_prefix: Some('#'),
    ..JAVA
};

const KOTLIN: Lang = Lang {
    name: "Kotlin",
    keywords: &[
        "as",
        "break",
        "class",
        "companion",
        "continue",
        "data",
        "do",
        "else",
        "enum",
        "false",
        "for",
        "fun",
        "if",
        "import",
        "in",
        "interface",
        "is",
        "lateinit",
        "null",
        "object",
        "open",
        "override",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "sealed",
        "super",
        "this",
        "throw",
        "true",
        "try",
        "val",
        "var",
        "when",
        "while",
    ],
    ..JAVA
};

const SWIFT: Lang = Lang {
    name: "Swift",
    keywords: &[
        "as",
        "break",
        "case",
        "catch",
        "class",
        "continue",
        "default",
        "defer",
        "do",
        "else",
        "enum",
        "extension",
        "false",
        "for",
        "func",
        "guard",
        "if",
        "import",
        "in",
        "init",
        "let",
        "nil",
        "private",
        "protocol",
        "public",
        "return",
        "self",
        "static",
        "struct",
        "switch",
        "throw",
        "throws",
        "true",
        "try",
        "var",
        "where",
        "while",
    ],
    ..JAVA
};

const GO: Lang = Lang {
    name: "Go",
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "false",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "nil",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "true",
        "type",
        "var",
    ],
    types: &[
        "bool", "byte", "error", "float32", "float64", "int", "int8", "int16", "int32", "int64",
        "rune", "string", "uint", "uint8", "uint16", "uint32", "uint64",
    ],
    quotes: &['"', '\'', '`'],
    meta_prefix: None,
    ..JAVA
};

const JS: Lang = Lang {
    name: "JavaScript",
    keywords: &[
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "null",
        "of",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "type",
        "typeof",
        "undefined",
        "var",
        "void",
        "while",
        "yield",
    ],
    types: &[
        "any", "boolean", "never", "number", "string", "unknown", "void",
    ],
    quotes: &['"', '\'', '`'],
    ..JAVA
};

const PYTHON: Lang = Lang {
    name: "Python",
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import",
        "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "self",
        "True", "try", "while", "with", "yield",
    ],
    types: &[
        "bool", "bytes", "dict", "float", "int", "list", "set", "str", "tuple",
    ],
    line_comments: &["#"],
    block_comment: None,
    quotes: &['"', '\''],
    capital_types: true,
    meta_prefix: Some('@'),
    rust_like: false,
    markup: false,
    keys: false,
    triple_quotes: true,
};

const SHELL: Lang = Lang {
    triple_quotes: false,
    name: "Shell",
    keywords: &[
        "case", "do", "done", "echo", "elif", "else", "end", "esac", "exit", "export", "fi", "for",
        "function", "if", "in", "local", "return", "set", "then", "while",
    ],
    types: &[],
    capital_types: false,
    meta_prefix: None,
    ..PYTHON
};

const TOML: Lang = Lang {
    name: "TOML",
    keywords: &["true", "false"],
    types: &[],
    line_comments: &["#"],
    block_comment: None,
    quotes: &['"', '\''],
    capital_types: false,
    meta_prefix: None,
    rust_like: false,
    markup: false,
    keys: true,
    triple_quotes: false,
};

const YAML: Lang = Lang {
    name: "YAML",
    keywords: &["true", "false", "null", "yes", "no"],
    ..TOML
};

const JSON: Lang = Lang {
    name: "JSON",
    keywords: &["true", "false", "null"],
    line_comments: &[],
    quotes: &['"'],
    keys: false,
    ..TOML
};

const CSS: Lang = Lang {
    name: "CSS",
    keywords: &["important", "inherit", "initial", "none", "auto"],
    types: &[],
    line_comments: &[],
    block_comment: Some(("/*", "*/")),
    quotes: &['"', '\''],
    capital_types: false,
    meta_prefix: Some('@'),
    rust_like: false,
    markup: false,
    keys: false,
    triple_quotes: false,
};

const MARKUP: Lang = Lang {
    name: "HTML/XML",
    keywords: &[],
    types: &[],
    line_comments: &[],
    block_comment: Some(("<!--", "-->")),
    quotes: &[],
    capital_types: false,
    meta_prefix: None,
    rust_like: false,
    markup: true,
    keys: false,
    triple_quotes: false,
};

/// Sprache nach Dateiname oder Endung.
pub fn lang_for(path: &Path) -> Option<&'static Lang> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    match name.as_str() {
        "cargo.lock" => return Some(&TOML),
        "makefile" | "dockerfile" | ".bashrc" | ".zshrc" | ".profile" => return Some(&SHELL),
        _ => {}
    }
    let ext = name.rsplit_once('.')?.1;
    Some(match ext {
        "rs" => &RUST,
        "java" => &JAVA,
        "kt" | "kts" => &KOTLIN,
        "swift" => &SWIFT,
        "go" => &GO,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "m" | "mm" | "cs" => &C,
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" => &JS,
        "py" | "pyw" => &PYTHON,
        "sh" | "bash" | "zsh" | "fish" => &SHELL,
        "toml" | "ini" | "cfg" | "conf" => &TOML,
        "yml" | "yaml" => &YAML,
        "json" | "jsonc" => &JSON,
        "css" | "scss" => &CSS,
        "html" | "htm" | "xml" | "svg" | "plist" | "xhtml" => &MARKUP,
        _ => return None,
    })
}

/// Ob die Datei Markdown ist.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdown"))
}

/// Zerlegt `text` in Abschnitte. Die Bereiche decken den Text lückenlos
/// und in Reihenfolge ab; jede Grenze liegt auf einer Zeichengrenze.
pub fn tokens(text: &str, lang: &Lang) -> Vec<(Range<usize>, Kind)> {
    let bytes = text.as_bytes();
    let mut out: Vec<(Range<usize>, Kind)> = Vec::new();
    let mut push = |range: Range<usize>, kind: Kind| {
        if range.is_empty() {
            return;
        }
        match out.last_mut() {
            Some((last, k)) if *k == kind && last.end == range.start => last.end = range.end,
            _ => out.push((range, kind)),
        }
    };
    let mut i = 0;
    let mut line_start = true;
    while i < text.len() {
        let rest = &text[i..];
        let c = rest.chars().next().unwrap_or(' ');
        // Kommentare.
        if let Some(prefix) = lang.line_comments.iter().find(|p| rest.starts_with(**p)) {
            // `#` in Shell/TOML nur am Wortanfang, nicht in `a#b` oder `$#`.
            let ok = *prefix != "#" || i == 0 || bytes[i - 1].is_ascii_whitespace();
            if ok {
                let end = rest.find('\n').map_or(text.len(), |n| i + n);
                push(i..end, Kind::Comment);
                i = end;
                continue;
            }
        }
        if let Some((open, close)) = lang.block_comment
            && rest.starts_with(open)
        {
            let end = if lang.rust_like {
                nested_comment_end(rest).map_or(text.len(), |n| i + n)
            } else {
                rest[open.len()..]
                    .find(close)
                    .map_or(text.len(), |n| i + open.len() + n + close.len())
            };
            push(i..end, Kind::Comment);
            i = end;
            continue;
        }
        if lang.markup && c == '<' {
            let end = rest.find('>').map_or(text.len(), |n| i + n + 1);
            markup_tag(&text[i..end], i, &mut push);
            i = end;
            line_start = false;
            continue;
        }
        if c == '\n' {
            push(i..i + 1, Kind::Plain);
            i += 1;
            line_start = true;
            continue;
        }
        if c.is_whitespace() {
            push(i..i + c.len_utf8(), Kind::Plain);
            i += c.len_utf8();
            continue;
        }
        // Rust-Lebensdauern und Zeichen: 'a, 'static, 'x', '\n'.
        if lang.rust_like && c == '\'' {
            let end = rust_quote(rest).map_or(i + 1, |n| i + n);
            let kind = if text[i..end].ends_with('\'') && end - i > 1 {
                Kind::String
            } else {
                Kind::Meta
            };
            push(i..end, kind);
            i = end;
            continue;
        }
        // Rohe Zeichenketten in Rust: r"…", r#"…"#, br"…".
        if lang.rust_like
            && let Some(n) = raw_string_end(rest)
        {
            push(i..i + n, Kind::String);
            i += n;
            line_start = false;
            continue;
        }
        if lang.triple_quotes
            && let Some(q) = ["\"\"\"", "'''"].into_iter().find(|q| rest.starts_with(*q))
        {
            let end = triple_end(rest, q).map_or(text.len(), |n| i + n);
            push(i..end, Kind::String);
            i = end;
            line_start = false;
            continue;
        }
        if lang.quotes.contains(&c) {
            let end = string_end(rest, c, lang.rust_like).map_or(text.len(), |n| i + n);
            push(i..end, Kind::String);
            i = end;
            line_start = false;
            continue;
        }
        if lang.meta_prefix == Some(c) {
            // `#[derive(...)]`, `#include`, `@Override`, `@media`.
            let end = if rest.starts_with("#[") || rest.starts_with("#![") {
                rest.find(']').map_or(text.len(), |n| i + n + 1)
            } else {
                i + c.len_utf8() + word_len(&rest[c.len_utf8()..])
            };
            push(i..end, Kind::Meta);
            i = end;
            continue;
        }
        if c.is_ascii_digit() {
            let n = rest
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '.'))
                .unwrap_or(rest.len());
            push(i..i + n, Kind::Number);
            i += n;
            continue;
        }
        if c.is_alphabetic() || c == '_' || (lang.keys && c == '-') {
            let mut n = word_len(rest);
            if lang.keys {
                n += rest[n..]
                    .find(|ch: char| !(ch.is_alphanumeric() || "_-.".contains(ch)))
                    .unwrap_or(rest.len() - n);
            }
            let word = &rest[..n];
            let after = rest[n..].trim_start_matches([' ', '\t']);
            let kind =
                if lang.keys && line_start && (after.starts_with('=') || after.starts_with(':')) {
                    Kind::Type
                } else if lang.rust_like
                    && rest[n..].starts_with('!')
                    && !rest[n..].starts_with("!=")
                    && !lang.keywords.contains(&word)
                {
                    Kind::Meta
                } else if lang.keywords.contains(&word) {
                    Kind::Keyword
                } else if lang.types.contains(&word)
                    || (lang.capital_types && word.chars().next().is_some_and(char::is_uppercase))
                {
                    Kind::Type
                } else {
                    Kind::Plain
                };
            let end = if kind == Kind::Meta && lang.rust_like {
                i + n + 1
            } else {
                i + n
            };
            push(i..end, kind);
            i = end;
            line_start = false;
            continue;
        }
        push(i..i + c.len_utf8(), Kind::Plain);
        i += c.len_utf8();
        line_start = false;
    }
    out
}

/// Ende eines verschachtelten Rust-Kommentars `/* /* */ */`.
fn nested_comment_end(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let (mut depth, mut i) = (0usize, 0usize);
    while i + 1 < bytes.len() {
        match (bytes[i], bytes[i + 1]) {
            (b'/', b'*') => {
                depth += 1;
                i += 2;
            }
            (b'*', b'/') => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Länge einer rohen Rust-Zeichenkette ab `r`/`br`, sonst `None`.
fn raw_string_end(s: &str) -> Option<usize> {
    let body = s.strip_prefix("br").or_else(|| s.strip_prefix('r'))?;
    let hashes = body.bytes().take_while(|b| *b == b'#').count();
    let rest = body[hashes..].strip_prefix('"')?;
    let close = format!("\"{}", "#".repeat(hashes));
    let prefix = s.len() - rest.len();
    Some(
        rest.find(&close)
            .map_or(s.len(), |n| prefix + n + close.len()),
    )
}

/// Länge eines Bezeichners in Bytes.
fn word_len(s: &str) -> usize {
    s.find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .unwrap_or(s.len())
}

/// Ende einer Zeichenkette ab dem öffnenden Zeichen, einschließlich des
/// schließenden. Ein Zeilenumbruch beendet sie, außer bei Backticks und
/// in Rust (dort gibt es mehrzeilige): So färbt ein fehlendes
/// Schlusszeichen nicht die ganze Datei.
fn string_end(s: &str, quote: char, multiline: bool) -> Option<usize> {
    let mut escaped = false;
    for (n, ch) in s.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some(n + ch.len_utf8());
        } else if ch == '\n' && quote != '`' && !multiline {
            return Some(n);
        }
    }
    None
}

/// `'x'`, `'\n'`, `'\u{1F600}'` oder eine Lebensdauer `'a`.
fn rust_quote(s: &str) -> Option<usize> {
    let mut chars = s.char_indices().skip(1);
    let (_, first) = chars.next()?;
    if first == '\\' {
        return s[1..].find('\'').map(|n| n + 2).filter(|&n| n <= 12);
    }
    let (n, second) = chars.next()?;
    if second == '\'' {
        return Some(n + 1);
    }
    // Lebensdauer.
    Some(1 + word_len(&s[1..]))
}

/// Tag `<name attr="wert">`: Name als Schlüsselwort, Werte als Zeichenkette.
fn markup_tag(tag: &str, offset: usize, push: &mut impl FnMut(Range<usize>, Kind)) {
    let mut i = 0;
    while i < tag.len() {
        let rest = &tag[i..];
        let c = rest.chars().next().unwrap_or(' ');
        if c == '"' || c == '\'' {
            let end = rest[1..].find(c).map_or(tag.len(), |n| i + n + 2);
            push(offset + i..offset + end, Kind::String);
            i = end;
        } else if c.is_alphabetic() {
            let n = rest
                .find(|ch: char| !(ch.is_alphanumeric() || "-_:".contains(ch)))
                .unwrap_or(rest.len());
            let before = tag[..i].trim_end();
            let kind = if before == "<" || before == "</" {
                Kind::Keyword
            } else {
                Kind::Type
            };
            push(offset + i..offset + i + n, kind);
            i += n;
        } else {
            push(offset + i..offset + i + c.len_utf8(), Kind::Meta);
            i += c.len_utf8();
        }
    }
}

/// Farbe für eine Art, passend zum aktuellen Design.
pub fn color(kind: Kind) -> Color32 {
    match kind {
        Kind::Plain => theme::text(),
        Kind::Keyword => theme::rust(),
        Kind::Type => theme::copper(),
        Kind::String => theme::green(),
        Kind::Comment => theme::text_dim(),
        Kind::Number => theme::violet(),
        Kind::Meta => theme::amber(),
    }
}

/// Gefärbter Quelltext mit Zeilennummern.
pub fn code_job(text: &str, lang: Option<&Lang>, size: f32) -> LayoutJob {
    let font = FontId::monospace(size);
    let mut job = LayoutJob::default();
    let lines = text.lines().count().max(1);
    let width = lines.to_string().len();
    let tokens = match lang {
        Some(lang) => tokens(text, lang),
        None => vec![(0..text.len(), Kind::Plain)],
    };
    let mut line = 1;
    let number = |job: &mut LayoutJob, line: usize| {
        job.append(
            &format!("{line:>width$}  "),
            0.0,
            egui::TextFormat::simple(font.clone(), theme::hairline().gamma_multiply(2.0)),
        );
    };
    number(&mut job, line);
    for (range, kind) in tokens {
        let format = egui::TextFormat {
            font_id: font.clone(),
            color: color(kind),
            italics: kind == Kind::Comment,
            ..Default::default()
        };
        // Zeilenweise anhängen, damit vor jeder Zeile ihre Nummer steht.
        let mut piece = &text[range];
        while let Some(n) = piece.find('\n') {
            job.append(&piece[..=n], 0.0, format.clone());
            piece = &piece[n + 1..];
            line += 1;
            number(&mut job, line);
        }
        job.append(piece, 0.0, format);
    }
    job
}

/// Ein Block eines Markdown-Texts.
#[derive(Debug, PartialEq)]
pub enum Block {
    Heading(u8, String),
    Paragraph(String),
    /// Einrückung, Aufzählungszeichen (`•` oder `3.`), Text.
    Item(usize, String, String),
    Quote(String),
    /// Sprache und Inhalt.
    Code(String, String),
    Rule,
}

/// Zerlegt Markdown in Blöcke. Unterstützt das Übliche einer README;
/// HTML bleibt Text.
pub fn markdown_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para = String::new();
    let mut lines = text.lines().peekable();
    let flush = |para: &mut String, blocks: &mut Vec<Block>| {
        if !para.trim().is_empty() {
            blocks.push(Block::Paragraph(std::mem::take(para).trim().to_owned()));
        }
        para.clear();
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        // Nur ASCII-Leerzeichen und Tabs zählen als Einrückung; andere
        // Leerzeichen (geschützt, CJK) sind mehrere Bytes lang.
        let indent = line
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .map(|b| if b == b'\t' { 4 } else { 1 })
            .sum::<usize>();
        if let Some((fence_char, fence_len)) = fence(trimmed) {
            flush(&mut para, &mut blocks);
            let lang = trimmed[fence_len..].trim().to_owned();
            let mut code = String::new();
            for l in lines.by_ref() {
                // Schließt nur ein Zaun aus demselben Zeichen, mindestens
                // so lang wie der öffnende, ohne Text dahinter.
                if fence(l.trim_start()).is_some_and(|(c, n)| c == fence_char && n >= fence_len)
                    && l.trim_start()
                        .trim_start_matches(fence_char)
                        .trim()
                        .is_empty()
                {
                    break;
                }
                code.push_str(l);
                code.push('\n');
            }
            code.pop();
            blocks.push(Block::Code(lang, code));
        } else if trimmed.is_empty() {
            flush(&mut para, &mut blocks);
        } else if let Some(level) = heading_level(trimmed) {
            flush(&mut para, &mut blocks);
            let text = closing_hashes(trimmed[level as usize..].trim());
            blocks.push(Block::Heading(level, text.to_owned()));
        } else if is_rule(trimmed) {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Rule);
        } else if let Some(rest) = trimmed.strip_prefix('>') {
            flush(&mut para, &mut blocks);
            let mut quote = rest.trim().to_owned();
            while let Some(next) = lines.peek().and_then(|l| l.trim_start().strip_prefix('>')) {
                quote.push(' ');
                quote.push_str(next.trim());
                lines.next();
            }
            blocks.push(Block::Quote(quote));
        } else if let Some((marker, rest)) = list_item(trimmed) {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Item(indent / 2, marker, rest.to_owned()));
        } else if para.is_empty() && lines.peek().is_some_and(|l| setext(l).is_some()) {
            let level = lines.next().and_then(setext).unwrap_or(1);
            blocks.push(Block::Heading(level, trimmed.trim().to_owned()));
        } else if indent >= 4 && para.is_empty() {
            let mut code = strip_code_indent(line).to_owned();
            while let Some(next) = lines
                .peek()
                .filter(|l| l.starts_with("    ") || l.starts_with('\t'))
            {
                code.push('\n');
                code.push_str(strip_code_indent(next));
                lines.next();
            }
            blocks.push(Block::Code(String::new(), code));
        } else {
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(trimmed.trim_end());
        }
    }
    flush(&mut para, &mut blocks);
    blocks
}

/// Zaun eines Codeblocks: Zeichen und Länge (mindestens drei).
fn fence(line: &str) -> Option<(char, usize)> {
    let c = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let n = line.bytes().take_while(|b| *b == c as u8).count();
    (n >= 3).then_some((c, n))
}

/// Entfernt vier Leerzeichen oder einen Tab am Zeilenanfang (beides ASCII,
/// also immer an einer Zeichengrenze).
fn strip_code_indent(line: &str) -> &str {
    line.strip_prefix("    ")
        .or_else(|| line.strip_prefix('\t'))
        .unwrap_or(line)
}

/// Schließende `#` einer Überschrift entfernen, aber nur, wenn davor ein
/// Leerzeichen steht: „C#“ bleibt „C#“.
fn closing_hashes(text: &str) -> &str {
    let without = text.trim_end_matches('#');
    if without.len() == text.len() {
        text
    } else if without.is_empty() || without.ends_with([' ', '\t']) {
        without.trim_end()
    } else {
        text
    }
}

fn heading_level(line: &str) -> Option<u8> {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    ((1..=6).contains(&n) && line[n..].starts_with([' ', '\t'])).then_some(n as u8)
}

fn setext(line: &str) -> Option<u8> {
    let t = line.trim();
    if t.len() >= 2 && t.bytes().all(|b| b == b'=') {
        Some(1)
    } else if t.len() >= 2 && t.bytes().all(|b| b == b'-') {
        Some(2)
    } else {
        None
    }
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3
        && (t.bytes().all(|b| b == b'-')
            || t.bytes().all(|b| b == b'*')
            || t.bytes().all(|b| b == b'_'))
}

fn list_item(line: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            // Aufgabenlisten: [ ] und [x].
            if let Some(r) = rest.strip_prefix("[ ] ") {
                return Some(("☐".into(), r));
            }
            if let Some(r) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                return Some(("☑".into(), r));
            }
            return Some(("•".into(), rest));
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((format!("{}.", &line[..digits]), r));
        }
    }
    None
}

/// Inline-Formatierung: `**fett**`, `*kursiv*`, `` `code` ``,
/// `[Text](Adresse)` (nur der Text) und `~~durch~~`.
pub fn inline_job(text: &str, size: f32, base: Color32, strong: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    let (mut bold, mut italic, mut strike) = (strong, false, false);
    let mut buf = String::new();
    let fmt = |bold: bool, italic: bool, strike: bool, code: bool| egui::TextFormat {
        font_id: if code {
            FontId::monospace(size * 0.92)
        } else {
            FontId::proportional(size)
        },
        color: if code {
            theme::copper()
        } else if bold {
            theme::text()
        } else {
            base
        },
        italics: italic,
        strikethrough: if strike {
            egui::Stroke::new(1.0, base)
        } else {
            egui::Stroke::NONE
        },
        background: if code {
            theme::field()
        } else {
            Color32::TRANSPARENT
        },
        ..Default::default()
    };
    let flush = |job: &mut LayoutJob, buf: &mut String, f: egui::TextFormat| {
        if !buf.is_empty() {
            job.append(buf, 0.0, f);
            buf.clear();
        }
    };
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '\\' && rest.len() > 1 {
            let next = rest[1..].chars().next().unwrap_or('\\');
            buf.push(next);
            rest = &rest[1 + next.len_utf8()..];
        } else if c == '`' {
            match window(&rest[1..], CODE_SPAN_MAX).find('`') {
                Some(n) => {
                    flush(&mut job, &mut buf, fmt(bold, italic, strike, false));
                    buf.push_str(&rest[1..1 + n]);
                    flush(&mut job, &mut buf, fmt(bold, italic, strike, true));
                    rest = &rest[n + 2..];
                }
                None => {
                    buf.push('`');
                    rest = &rest[1..];
                }
            }
        } else if rest.starts_with("**") || rest.starts_with("__") {
            flush(&mut job, &mut buf, fmt(bold, italic, strike, false));
            bold = !bold;
            rest = &rest[2..];
        } else if rest.starts_with("~~") {
            flush(&mut job, &mut buf, fmt(bold, italic, strike, false));
            strike = !strike;
            rest = &rest[2..];
        } else if (c == '*' || c == '_') && emphasis_ok(text, rest, c) {
            flush(&mut job, &mut buf, fmt(bold, italic, strike, false));
            italic = !italic;
            rest = &rest[1..];
        } else if (c == '[' || rest.starts_with("!["))
            && let Some((label, used)) = link(rest)
        {
            flush(&mut job, &mut buf, fmt(bold, italic, strike, false));
            buf.push_str(label);
            let mut f = fmt(bold, italic, strike, false);
            f.color = theme::rust();
            f.underline = egui::Stroke::new(1.0, theme::rust());
            flush(&mut job, &mut buf, f);
            rest = &rest[used..];
        } else {
            buf.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    flush(&mut job, &mut buf, fmt(bold, italic, strike, false));
    job
}

/// `_` mitten in einem Wort (snake_case) ist keine Betonung.
fn emphasis_ok(text: &str, rest: &str, c: char) -> bool {
    if c == '*' {
        return true;
    }
    let pos = text.len() - rest.len();
    let before = text[..pos].chars().next_back();
    let after = rest[1..].chars().next();
    !(before.is_some_and(char::is_alphanumeric) && after.is_some_and(char::is_alphanumeric))
}

/// `[Text](Adresse)` oder `![Alt](Bild)`: gibt Text und verbrauchte Länge.
/// Sucht nur in einem begrenzten Fenster: Sonst kosten viele `[` ohne
/// Gegenstück quadratisch viel Zeit.
fn link(s: &str) -> Option<(&str, usize)> {
    let start = if s.starts_with("![") { 2 } else { 1 };
    let close = window(&s[start..], LINK_TEXT_MAX).find("](")? + start;
    let end = window(&s[close + 2..], LINK_URL_MAX).find(')')? + close + 2;
    Some((&s[start..close], end + 1))
}

const LINK_TEXT_MAX: usize = 300;
const LINK_URL_MAX: usize = 2000;
const CODE_SPAN_MAX: usize = 1000;

/// Die ersten höchstens `max` Bytes von `s`, an einer Zeichengrenze.
fn window(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Zeichnet Markdown-Blöcke.
/// Ende einer Zeichenkette mit drei Anführungszeichen (Python), die bei
/// `rest[0]` beginnt; `\"""` beendet sie nicht.
fn triple_end(rest: &str, quote: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut i = 3;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        // Byteweise vergleichen: `rest[i..]` kann mitten in einem Umlaut
        // liegen.
        if bytes[i..].starts_with(quote.as_bytes()) {
            return Some(i + 3);
        }
        i += 1;
    }
    None
}

/// Zuletzt gebaute Text-Layouts der Markdown-Vorschau. Die Vorschau wird
/// in jedem Bild neu gezeichnet; ohne Zwischenspeicher würde jeder Absatz
/// jedes Mal neu zerlegt.
fn cached_job(key: impl std::hash::Hash, build: impl FnOnce() -> LayoutJob) -> LayoutJob {
    use std::hash::{BuildHasher, BuildHasherDefault};
    thread_local! {
        static JOBS: std::cell::RefCell<std::collections::HashMap<u64, LayoutJob>> =
            std::cell::RefCell::default();
    }
    let hash =
        BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(key);
    if let Some(job) = JOBS.with(|jobs| jobs.borrow().get(&hash).cloned()) {
        return job;
    }
    let job = build();
    JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        if jobs.len() >= 4096 {
            jobs.clear();
        }
        jobs.insert(hash, job.clone());
    });
    job
}

/// [`inline_job`] mit Zwischenspeicher.
fn inline_cached(text: &str, size: f32, base: Color32, strong: bool) -> LayoutJob {
    cached_job(
        (
            "inline",
            text,
            size.to_bits(),
            base,
            strong,
            theme::rust(),
            theme::field(),
        ),
        || inline_job(text, size, base, strong),
    )
}

pub fn markdown_ui(ui: &mut egui::Ui, blocks: &[Block]) {
    for block in blocks {
        match block {
            Block::Heading(level, text) => {
                let size = match level {
                    1 => 22.0,
                    2 => 18.0,
                    3 => 15.5,
                    _ => 14.0,
                };
                ui.add_space(if *level <= 2 { 8.0 } else { 4.0 });
                ui.add(egui::Label::new(inline_cached(text, size, theme::text(), true)).wrap());
                if *level <= 2 {
                    ui.separator();
                }
            }
            Block::Paragraph(text) => {
                ui.add(egui::Label::new(inline_cached(text, 13.5, theme::text(), false)).wrap());
                ui.add_space(4.0);
            }
            Block::Item(indent, marker, text) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(8.0 + *indent as f32 * 16.0);
                    ui.label(RichText::new(marker).color(theme::rust()));
                    ui.add(
                        egui::Label::new(inline_cached(text, 13.5, theme::text(), false)).wrap(),
                    );
                });
            }
            Block::Quote(text) => {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 4,
                        top: 2,
                        bottom: 2,
                    })
                    .stroke(egui::Stroke::NONE)
                    .show(ui, |ui| {
                        let rect = ui.max_rect();
                        ui.add(
                            egui::Label::new(inline_cached(text, 13.5, theme::text_dim(), false))
                                .wrap(),
                        );
                        ui.painter().vline(
                            rect.left() - 8.0,
                            rect.y_range(),
                            egui::Stroke::new(3.0, theme::hairline()),
                        );
                    });
            }
            Block::Code(lang, code) => {
                let lang = lang_for(Path::new(&format!("x.{}", lang_alias(lang))));
                egui::Frame::new()
                    .fill(theme::field())
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt(ui.next_auto_id())
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(cached_job(
                                        (
                                            "code",
                                            code,
                                            lang.map(|l| l.name),
                                            theme::text(),
                                            theme::rust(),
                                        ),
                                        || code_job_plain(code, lang, 12.0),
                                    ))
                                    .extend(),
                                );
                            });
                    });
                ui.add_space(4.0);
            }
            Block::Rule => {
                ui.separator();
            }
        }
    }
}

/// Wie [`code_job`], ohne Zeilennummern (für Codeblöcke in Markdown).
fn code_job_plain(text: &str, lang: Option<&Lang>, size: f32) -> LayoutJob {
    let font = FontId::monospace(size);
    let mut job = LayoutJob::default();
    let tokens = match lang {
        Some(lang) => tokens(text, lang),
        None => vec![(0..text.len(), Kind::Plain)],
    };
    for (range, kind) in tokens {
        job.append(
            &text[range],
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: color(kind),
                italics: kind == Kind::Comment,
                ..Default::default()
            },
        );
    }
    job
}

/// Namen hinter ``` auf Endungen abbilden.
fn lang_alias(name: &str) -> &str {
    match name.to_ascii_lowercase().as_str() {
        "rust" => "rs",
        "python" => "py",
        "javascript" => "js",
        "typescript" => "ts",
        "kotlin" => "kt",
        "shell" | "console" | "bash" | "zsh" | "fish" => "sh",
        "golang" => "go",
        "c++" => "cpp",
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds<'a>(text: &'a str, lang: &Lang) -> Vec<(&'a str, Kind)> {
        tokens(text, lang)
            .into_iter()
            .filter(|(_, k)| *k != Kind::Plain)
            .map(|(r, k)| (&text[r], k))
            .collect()
    }

    #[test]
    fn rust_wird_gefaerbt() {
        let k = kinds(
            "fn main() { let s: String = \"hi\"; // gruß\n println!(\"{}\", 42); }",
            &RUST,
        );
        assert!(k.contains(&("fn", Kind::Keyword)));
        assert!(k.contains(&("let", Kind::Keyword)));
        assert!(k.contains(&("String", Kind::Type)));
        assert!(k.contains(&("\"hi\"", Kind::String)));
        assert!(k.contains(&("// gruß", Kind::Comment)));
        assert!(k.contains(&("println!", Kind::Meta)));
        assert!(k.contains(&("42", Kind::Number)));
    }

    #[test]
    fn rust_lebensdauer_und_zeichen() {
        let k = kinds(
            "fn f<'a>(x: &'a str) -> char { 'x' } #[derive(Debug)]",
            &RUST,
        );
        assert!(k.contains(&("'a", Kind::Meta)));
        assert!(k.contains(&("'x'", Kind::String)));
        assert!(k.contains(&("#[derive(Debug)]", Kind::Meta)));
    }

    #[test]
    fn bereiche_decken_alles_ab() {
        // Auch kaputte Eingaben: offene Zeichenketten und Kommentare,
        // Mehrbyte-Zeichen, einzelne Anführungszeichen.
        let samples = [
            "\"offen",
            "/* offen",
            "'",
            "ä'ö\"ü",
            "<a href='x",
            "a#b # c",
            "\\",
            "x = 'y",
            "fn 'ä",
            "🦀'🦀'",
            "r#\"",
            "br##\"x\"#",
            "/*/*",
            "*/",
            "\"\"\"",
            "'''a",
            "````",
            "#[",
            "@",
            "1.2.3e5",
        ];
        for lang in [
            &RUST, &JAVA, &PYTHON, &SHELL, &TOML, &JSON, &MARKUP, &CSS, &GO, &JS,
        ] {
            for s in samples {
                let t = tokens(s, lang);
                let mut pos = 0;
                for (r, _) in &t {
                    assert_eq!(r.start, pos, "{s:?} in {}", lang.name);
                    assert!(s.is_char_boundary(r.end));
                    pos = r.end;
                }
                assert_eq!(pos, s.len(), "{s:?} in {}", lang.name);
            }
        }
    }

    #[test]
    fn toml_schluessel_und_kommentare() {
        let k = kinds(
            "[package]\nname = \"rusty\" # Name\nversion = \"0.14.0\"",
            &TOML,
        );
        assert!(k.contains(&("name", Kind::Type)));
        assert!(k.contains(&("\"rusty\"", Kind::String)));
        assert!(k.contains(&("# Name", Kind::Comment)));
    }

    #[test]
    fn html_tags() {
        let k = kinds("<a href=\"x\">Text</a><!-- k -->", &MARKUP);
        assert!(k.contains(&("a", Kind::Keyword)));
        assert!(k.contains(&("href", Kind::Type)));
        assert!(k.contains(&("\"x\"", Kind::String)));
        assert!(k.contains(&("<!-- k -->", Kind::Comment)));
        assert!(!k.iter().any(|(s, _)| *s == "Text"));
    }

    #[test]
    fn sprachen_nach_dateiname() {
        assert_eq!(lang_for(Path::new("main.rs")).map(|l| l.name), Some("Rust"));
        assert_eq!(
            lang_for(Path::new("App.JAVA")).map(|l| l.name),
            Some("Java")
        );
        assert_eq!(
            lang_for(Path::new("Cargo.lock")).map(|l| l.name),
            Some("TOML")
        );
        assert!(lang_for(Path::new("notiz.txt")).is_none());
        assert!(is_markdown(Path::new("README.md")));
    }

    #[test]
    fn markdown_bloecke() {
        let md = "# Titel\n\nEin *Absatz*\nüber zwei Zeilen.\n\n- eins\n  - zwei\n1. erst\n- [x] fertig\n\n> Zitat\n> weiter\n\n```rust\nfn x() {}\n```\n\n---\nUnter\n===\n";
        let b = markdown_blocks(md);
        assert_eq!(b[0], Block::Heading(1, "Titel".into()));
        assert_eq!(
            b[1],
            Block::Paragraph("Ein *Absatz* über zwei Zeilen.".into())
        );
        assert_eq!(b[2], Block::Item(0, "•".into(), "eins".into()));
        assert_eq!(b[3], Block::Item(1, "•".into(), "zwei".into()));
        assert_eq!(b[4], Block::Item(0, "1.".into(), "erst".into()));
        assert_eq!(b[5], Block::Item(0, "☑".into(), "fertig".into()));
        assert_eq!(b[6], Block::Quote("Zitat weiter".into()));
        assert_eq!(b[7], Block::Code("rust".into(), "fn x() {}".into()));
        assert_eq!(b[8], Block::Rule);
        assert_eq!(b[9], Block::Heading(1, "Unter".into()));
    }

    #[test]
    fn inline_formatierung() {
        let text = |job: &LayoutJob| job.text.clone();
        assert_eq!(
            text(&inline_job(
                "**fett** und *kursiv*",
                13.0,
                Color32::WHITE,
                false
            )),
            "fett und kursiv"
        );
        assert_eq!(
            text(&inline_job(
                "siehe [Doku](https://x.y) `code`",
                13.0,
                Color32::WHITE,
                false
            )),
            "siehe Doku code"
        );
        assert_eq!(
            text(&inline_job("snake_case_name", 13.0, Color32::WHITE, false)),
            "snake_case_name"
        );
        assert_eq!(
            text(&inline_job("offen ` und \\*", 13.0, Color32::WHITE, false)),
            "offen ` und *"
        );
    }

    #[test]
    fn review_funde_markdown() {
        // Kein Absturz bei mehrbyteigen Leerzeichen am Zeilenanfang.
        for text in [
            " \u{a0}\u{a0}x",
            "\u{3000}\u{3000}code",
            "    \u{a0}y\n \u{a0}z",
            "\tcode",
        ] {
            let _ = markdown_blocks(text);
        }
        // Überschrift „C#“ bleibt, schließende # fallen weg.
        assert_eq!(markdown_blocks("# C#")[0], Block::Heading(1, "C#".into()));
        assert_eq!(
            markdown_blocks("## Titel ##")[0],
            Block::Heading(2, "Titel".into())
        );
        // Vier Backticks enden nicht an drei.
        let b = markdown_blocks("````md\n```rust\nx\n```\n````");
        assert_eq!(b[0], Block::Code("md".into(), "```rust\nx\n```".into()));
        // Viele [ ohne Link bleiben schnell.
        let many = "[".repeat(64 * 1024);
        let start = std::time::Instant::now();
        let _ = inline_job(&many, 13.0, Color32::WHITE, false);
        assert!(start.elapsed() < std::time::Duration::from_millis(500));
    }

    #[test]
    fn review_funde_farben() {
        let k = kinds(
            "if !x { return !y; } let s = r#\"a\"b\"#; /* a /* b */ c */ z",
            &RUST,
        );
        assert!(k.contains(&("if", Kind::Keyword)));
        assert!(k.contains(&("return", Kind::Keyword)));
        assert!(k.contains(&("r#\"a\"b\"#", Kind::String)));
        assert!(k.contains(&("/* a /* b */ c */", Kind::Comment)));
        assert!(!k.iter().any(|(s, _)| *s == "z"));
        let p = kinds("x = \"\"\"zwei\nZeilen\"\"\" # k", &PYTHON);
        assert!(p.contains(&("\"\"\"zwei\nZeilen\"\"\"", Kind::String)));
    }

    #[test]
    fn python_maskierte_dreifach_anfuehrung() {
        assert_eq!(triple_end(r#""""a\"""b""" c"#, "\"\"\""), Some(12));
        assert_eq!(triple_end(r#""""ohne Ende"#, "\"\"\""), None);
        assert_eq!(triple_end("\"\"\"\\", "\"\"\""), None);
        let doc = "\"\"\"Gibt die Größe zurück.\"\"\" + x";
        assert_eq!(triple_end(doc, "\"\"\""), Some(doc.find(" +").unwrap()));
    }
}

//! The Markdown subset the Notes tab draws (headings, list items, checklists, links), read into [`Block`]s
//! that egui draws as plain text: a document never becomes a page and never runs anything. Also the notes
//! the first version kept in a game's profile, read once to move them into documents.

use serde_json::Value;

use super::context::Source;

/// A note as the first version kept it in the profile.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Note {
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) from: Source,
    /// Unix seconds
    pub(crate) when: u64,
}

impl Note {
    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            title: v["title"].as_str().unwrap_or_default().to_string(),
            text: v["text"].as_str()?.to_string(),
            from: if v["from"].as_str() == Some("AI") { Source::Ai } else { Source::Player },
            when: v["when"].as_u64().unwrap_or(0),
        })
    }
}

/// Part of a line: text, or a link to a web address.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Span {
    Text(String),
    Link { text: String, url: String },
}

/// One line of a note.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Block {
    /// `#`, `##`, `###`
    Heading(u8, Vec<Span>),
    /// `- ` or `* `
    Item(Vec<Span>),
    /// `- [ ] ` or `- [x] `: `item` is its number among the text's checklist items
    Check {
        ticked: bool,
        item: usize,
        spans: Vec<Span>,
    },
    Line(Vec<Span>),
    Blank,
}

/// Only web addresses become links; anything else (`javascript:`, `file:`) stays text.
pub(crate) fn web_address(url: &str) -> Option<&str> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    ((lower.starts_with("https://") || lower.starts_with("http://")) && !url.contains(char::is_whitespace))
        .then_some(url)
}

/// What the player typed in the address field, as an address to open: http and https only, and a bare host
/// (`example.com/path`) as https.
pub(crate) fn typed_address(text: &str) -> Result<String, String> {
    let text = text.trim();
    if let Some(url) = web_address(text) {
        return Ok(url.to_string());
    }
    if text.contains("://") || text.contains(':') && !text.contains('.') {
        return Err("only http and https addresses open".into());
    }
    let host = text.split('/').next().unwrap_or_default();
    if host.contains('.') && !text.contains(char::is_whitespace) && !host.starts_with('.') {
        return Ok(format!("https://{text}"));
    }
    Err("not a web address (search for words below)".into())
}

/// Reads a note's text.
pub(crate) fn blocks(text: &str) -> Vec<Block> {
    let mut items = 0;
    text.lines()
        .map(|line| {
            let t = line.trim();
            if t.is_empty() {
                return Block::Blank;
            }
            if let Some(ticked) = super::docs::is_check(line) {
                let item = items;
                items += 1;
                let rest = t[2..].get(3..).unwrap_or_default().trim();
                return Block::Check { ticked, item, spans: spans(rest) };
            }
            let hashes = t.chars().take_while(|c| *c == '#').count();
            if (1..=3).contains(&hashes) && t[hashes..].starts_with(' ') {
                return Block::Heading(hashes as u8, spans(t[hashes..].trim()));
            }
            if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                return Block::Item(spans(rest.trim()));
            }
            Block::Line(spans(t))
        })
        .collect()
}

/// `[text](address)` and bare web addresses as links, the rest as text.
fn spans(line: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut rest = line;
    let flush = |text: &mut String, out: &mut Vec<Span>| {
        if !text.is_empty() {
            out.push(Span::Text(std::mem::take(text)));
        }
    };
    while !rest.is_empty() {
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close + 2..].find(')')
            && let Some(url) = web_address(&rest[close + 2..close + 2 + end])
        {
            flush(&mut text, &mut out);
            out.push(Span::Link { text: rest[1..close].to_string(), url: url.to_string() });
            rest = &rest[close + 3 + end..];
            continue;
        }
        let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        if let Some(url) = web_address(&rest[..word_end]) {
            flush(&mut text, &mut out);
            out.push(Span::Link { text: url.to_string(), url: url.to_string() });
            rest = &rest[word_end..];
            continue;
        }
        let c = rest.chars().next().expect("not empty");
        text.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut text, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Span {
        Span::Text(s.into())
    }

    #[test]
    fn reads_headings_items_and_links_only() {
        let b = blocks(
            "## Boss: 기사\n- Dodge left, see [the map](https://x.test/map)\n\nRead https://a.test/b now\n#tag\n[run](javascript:alert(1))",
        );
        assert_eq!(b[0], Block::Heading(2, vec![text("Boss: 기사")]));
        assert_eq!(
            b[1],
            Block::Item(vec![
                text("Dodge left, see "),
                Span::Link { text: "the map".into(), url: "https://x.test/map".into() }
            ])
        );
        assert_eq!(b[2], Block::Blank);
        assert_eq!(
            b[3],
            Block::Line(vec![
                text("Read "),
                Span::Link { text: "https://a.test/b".into(), url: "https://a.test/b".into() },
                text(" now")
            ])
        );
        assert_eq!(b[4], Block::Line(vec![text("#tag")]));
        assert_eq!(b[5], Block::Line(vec![text("[run](javascript:alert(1))")]));
    }

    #[test]
    fn checklist_items_are_numbered() {
        let b = blocks("- [ ] key\n- note\n- [x] [map](https://m.test)");
        assert_eq!(b[0], Block::Check { ticked: false, item: 0, spans: vec![text("key")] });
        assert_eq!(b[1], Block::Item(vec![text("note")]));
        assert_eq!(
            b[2],
            Block::Check {
                ticked: true,
                item: 1,
                spans: vec![Span::Link { text: "map".into(), url: "https://m.test".into() }]
            }
        );
    }

    #[test]
    fn typed_addresses_are_web_addresses_only() {
        assert_eq!(typed_address(" https://a.test/x "), Ok("https://a.test/x".into()));
        assert_eq!(typed_address("fextralife.com/elden"), Ok("https://fextralife.com/elden".into()));
        assert!(typed_address("file:///etc/passwd").is_err());
        assert!(typed_address("javascript:alert(1)").is_err());
        assert!(typed_address("about:blank").is_err());
        assert!(typed_address("elden ring boss").is_err());
    }

    #[test]
    fn only_web_addresses_open() {
        assert_eq!(web_address(" https://a.test/x "), Some("https://a.test/x"));
        assert_eq!(web_address("HTTP://a.test"), Some("HTTP://a.test"));
        assert_eq!(web_address("file:///etc/passwd"), None);
        assert_eq!(web_address("javascript:alert(1)"), None);
        assert_eq!(web_address("https://a b"), None);
    }
}

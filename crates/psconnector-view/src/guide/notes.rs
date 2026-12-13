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

/// The site of a web address (`ko.wikipedia.org`), as a browser shows it while the address is not being
/// edited; anything else as it is.
pub(crate) fn site(text: &str) -> &str {
    let Some(url) = web_address(text) else { return text };
    let rest = &url[url.find("://").map_or(0, |i| i + 3)..];
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = match host.rfind(':') {
        Some(i) if !host.ends_with(']') && host[i + 1..].chars().all(|c| c.is_ascii_digit()) => &host[..i],
        _ => host,
    };
    if host.is_empty() { text } else { host }
}

/// What the player typed in the guide's one input.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Typed {
    /// An http or https address to open
    Address(String),
    /// Words to search for
    Words(String),
}

/// Reads the guide's input like a browser does: an http or https address opens, a bare host with a top-level
/// domain (`example.com/path`) opens as https, another scheme is refused, and anything else is searched.
pub(crate) fn typed(text: &str) -> Result<Typed, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("nothing typed".into());
    }
    if let Some(url) = web_address(text) {
        return Ok(Typed::Address(url.to_string()));
    }
    if !text.contains(char::is_whitespace) {
        // another scheme (file:, javascript:, about:, ...) is refused, not searched
        let scheme = text.split(':').next().unwrap_or_default();
        let has_scheme = text.contains(':')
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && !text[scheme.len() + 1..].starts_with(|c: char| c.is_ascii_digit());
        if text.contains("://") || has_scheme {
            return Err("only http and https addresses open".into());
        }
        let host = text.split('/').next().unwrap_or_default();
        let host_name = host.split(':').next().unwrap_or_default();
        let top = host_name.rsplit('.').next().unwrap_or_default();
        let ip = host_name.split('.').count() == 4 && host_name.split('.').all(|n| n.parse::<u8>().is_ok());
        let domain = host_name.contains('.')
            && !host_name.starts_with('.')
            && top.len() >= 2
            && top.chars().all(|c| c.is_ascii_alphabetic());
        if domain || ip {
            return Ok(Typed::Address(format!("https://{text}")));
        }
    }
    Ok(Typed::Words(text.to_string()))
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
        let address = |u: &str| Ok(Typed::Address(u.into()));
        let words = |w: &str| Ok(Typed::Words(w.into()));
        assert_eq!(typed(" https://a.test/x "), address("https://a.test/x"));
        assert_eq!(typed("fextralife.com/elden"), address("https://fextralife.com/elden"));
        assert_eq!(typed("localhost.test:8080/x"), address("https://localhost.test:8080/x"));
        assert!(typed("file:///etc/passwd").is_err());
        assert!(typed("javascript:alert(1)").is_err());
        assert!(typed("about:blank").is_err());
        assert!(typed("  ").is_err());
        assert_eq!(typed("elden ring boss"), words("elden ring boss"));
        assert_eq!(typed("malenia"), words("malenia"));
        assert_eq!(typed("boss: malenia"), words("boss: malenia"));
        assert_eq!(typed("v1.2"), words("v1.2"));
        assert_eq!(typed("192.168.0.2/x"), address("https://192.168.0.2/x"));
    }

    #[test]
    fn a_page_shows_as_its_site() {
        assert_eq!(site("https://ko.wikipedia.org/wiki/%EC%97%98"), "ko.wikipedia.org");
        assert_eq!(site("http://user@a.test:8080?q=1"), "a.test");
        assert_eq!(site("https://a.test#x"), "a.test");
        assert_eq!(site("elden ring"), "elden ring");
        assert_eq!(site(""), "");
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

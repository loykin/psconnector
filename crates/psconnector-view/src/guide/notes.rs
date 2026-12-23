//! Legacy profile notes, guide input and the Markdown parser shared by the reader and checklist tools.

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

/// Use the same extensions and source offsets for on-screen progress and MCP checklist edits.
pub(crate) fn markdown(text: &str) -> pulldown_cmark::Parser<'_> {
    pulldown_cmark::Parser::new_ext(text, egui_commonmark_backend::pulldown::parser_options())
}

pub(crate) fn tasks(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, bool)> + '_ {
    markdown(text).into_offset_iter().filter_map(|(event, span)| match event {
        pulldown_cmark::Event::TaskListMarker(done) => Some((span, done)),
        _ => None,
    })
}

/// The Markdown with each bare web address in its text as a link (`<address>`), as a reader expects; addresses
/// in code and in links stay as they are.
pub(crate) fn link_addresses(text: &str) -> String {
    use pulldown_cmark::{Event, Tag, TagEnd};
    // The parser cuts text at marks such as `_`: join what follows on in the source.
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    let mut skip = 0;
    for (event, span) in markdown(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => skip += 1,
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock) => skip -= 1,
            Event::Text(_) if skip == 0 => match runs.last_mut() {
                Some(run) if run.end == span.start => run.end = span.end,
                _ => runs.push(span),
            },
            _ => {}
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for run in runs {
        let mut at = run.start;
        while let Some(i) = ["https://", "http://"].iter().filter_map(|s| text[at..run.end].find(s)).min() {
            let start = at + i;
            let rest = &text[start..run.end];
            let mut url =
                &rest[..rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>')).unwrap_or(rest.len())];
            // punctuation after an address belongs to the sentence, and so does a bracket opened before it
            while let Some(c) = url.chars().last()
                && (matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'')
                    || (c == ')' && url.matches(')').count() > url.matches('(').count()))
            {
                url = &url[..url.len() - c.len_utf8()];
            }
            at = start + url.len();
            if url.ends_with('/') && url.matches('/').count() < 3 {
                continue;
            }
            out.push_str(&text[copied..start]);
            out.push('<');
            out.push_str(url);
            out.push('>');
            copied = at;
        }
    }
    out.push_str(&text[copied..]);
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_addresses_become_links_outside_code_and_links() {
        for (text, linked) in [
            ("참고: https://a.test/영웅_하늘의_궤적.", "참고: <https://a.test/영웅_하늘의_궤적>."),
            ("(see http://a.test/x_(y)), then", "(see <http://a.test/x_(y)>), then"),
            ("| a |\n|---|\n| https://a.test/b |", "| a |\n|---|\n| <https://a.test/b> |"),
            ("- [ ] https://a.test https://b.test", "- [ ] <https://a.test> <https://b.test>"),
        ] {
            assert_eq!(link_addresses(text), linked);
        }
        for same in [
            "`https://a.test`",
            "```\nhttps://a.test\n```",
            "[map](https://a.test)",
            "[https://a.test](https://a.test)",
            "<https://a.test>",
            "https:// alone",
        ] {
            assert_eq!(link_addresses(same), same);
        }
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

//! The guide pages read for one game: the newest [`KEPT`], each with how far down it was read.

use serde_json::{Value, json};

/// Pages kept per game.
pub(crate) const KEPT: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Page {
    pub(crate) url: String,
    pub(crate) title: String,
    /// How far down it was read, 0..1 of the page's height
    pub(crate) scroll: f32,
    /// Unix seconds
    pub(crate) when: u64,
}

impl Page {
    pub(crate) fn to_json(&self) -> Value {
        json!({"url": self.url, "title": self.title, "scroll": self.scroll, "when": self.when})
    }

    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            url: v["url"].as_str()?.to_string(),
            title: v["title"].as_str().unwrap_or_default().to_string(),
            scroll: v["scroll"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32,
            when: v["when"].as_u64().unwrap_or(0),
        })
    }
}

/// Newest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Memory {
    pub(crate) pages: Vec<Page>,
}

impl Memory {
    /// The page read last.
    pub(crate) fn last(&self) -> Option<&Page> {
        self.pages.first()
    }

    /// Puts a page read on top (once per address), keeping its title and scroll when they are not known
    /// yet, and drops the oldest past [`KEPT`].
    pub(crate) fn visit(&mut self, url: &str, title: Option<&str>, when: u64) {
        let old = self.pages.iter().position(|p| p.url == url).map(|i| self.pages.remove(i));
        let title = title.filter(|t| !t.is_empty()).map(str::to_string);
        let page = match old {
            Some(mut p) => {
                p.title = title.unwrap_or(p.title);
                p.when = when;
                p
            }
            None => Page { url: url.to_string(), title: title.unwrap_or_default(), scroll: 0.0, when },
        };
        self.pages.insert(0, page);
        self.pages.truncate(KEPT);
    }

    /// A page's title, once the page says it.
    pub(crate) fn set_title(&mut self, url: &str, title: &str) {
        if let Some(p) = self.pages.iter_mut().find(|p| p.url == url) {
            p.title = title.to_string();
        }
    }

    pub(crate) fn set_scroll(&mut self, url: &str, scroll: f32) {
        if let Some(p) = self.pages.iter_mut().find(|p| p.url == url) {
            p.scroll = scroll.clamp(0.0, 1.0);
        }
    }

    pub(crate) fn forget(&mut self, url: &str) {
        self.pages.retain(|p| p.url != url);
    }

    pub(crate) fn to_json(&self) -> Value {
        Value::Array(self.pages.iter().map(Page::to_json).collect())
    }

    pub(crate) fn from_json(v: &Value) -> Self {
        let mut pages: Vec<Page> =
            v.as_array().map(|a| a.iter().filter_map(Page::from_json).collect()).unwrap_or_default();
        pages.truncate(KEPT);
        Self { pages }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_five_once_each() {
        let mut m = Memory::default();
        for i in 0..7 {
            m.visit(&format!("https://a/{i}"), Some(&format!("page {i}")), i);
        }
        assert_eq!(m.pages.len(), KEPT);
        assert_eq!(m.last().unwrap().url, "https://a/6");
        assert_eq!(m.pages.last().unwrap().url, "https://a/2");
        // reading an old page again moves it to the top, keeping how far it was read
        m.set_scroll("https://a/3", 0.4);
        m.visit("https://a/3", None, 10);
        assert_eq!(m.pages.len(), KEPT);
        assert_eq!(m.last().map(|p| (p.title.as_str(), p.scroll, p.when)), Some(("page 3", 0.4, 10)));
        m.forget("https://a/3");
        assert_eq!(m.pages.len(), KEPT - 1);
        assert_eq!(Memory::from_json(&m.to_json()), m);
    }
}

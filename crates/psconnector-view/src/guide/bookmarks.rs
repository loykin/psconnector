//! The pages the player keeps for one game, in the player's order. Stored in the game's profile.

use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Bookmark {
    pub(crate) title: String,
    pub(crate) url: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Bookmarks {
    pub(crate) items: Vec<Bookmark>,
}

impl Bookmarks {
    /// Adds a page at the end; a page kept already only takes the new title (when one is given).
    pub(crate) fn add(&mut self, url: &str, title: &str) {
        let title = title.trim();
        match self.items.iter_mut().find(|b| b.url == url) {
            Some(b) if !title.is_empty() => b.title = title.to_string(),
            Some(_) => {}
            None => self.items.push(Bookmark {
                title: if title.is_empty() { url.to_string() } else { title.to_string() },
                url: url.to_string(),
            }),
        }
    }

    /// Removes the bookmark with this address, or else the one with this title; false if there is none.
    pub(crate) fn remove(&mut self, url_or_title: &str) -> bool {
        let key = url_or_title.trim();
        let at = self
            .items
            .iter()
            .position(|b| b.url == key)
            .or_else(|| self.items.iter().position(|b| b.title.eq_ignore_ascii_case(key)));
        at.map(|i| self.items.remove(i)).is_some()
    }

    pub(crate) fn rename(&mut self, index: usize, title: &str) {
        if let Some(b) = self.items.get_mut(index)
            && !title.trim().is_empty()
        {
            b.title = title.trim().to_string();
        }
    }

    /// Moves a bookmark one place up (`-1`) or down (`1`).
    pub(crate) fn shift(&mut self, index: usize, by: isize) {
        let to = index as isize + by;
        if index < self.items.len() && to >= 0 && (to as usize) < self.items.len() {
            self.items.swap(index, to as usize);
        }
    }

    pub(crate) fn sort_by_name(&mut self) {
        self.items.sort_by_key(|b| b.title.to_lowercase());
    }

    pub(crate) fn to_json(&self) -> Value {
        Value::Array(self.items.iter().map(|b| json!({"title": b.title, "url": b.url})).collect())
    }

    pub(crate) fn from_json(v: &Value) -> Self {
        let items = v
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|b| {
                        let url = super::web_address(b["url"].as_str()?)?.to_string();
                        Some(Bookmark { title: b["title"].as_str().unwrap_or(&url).to_string(), url })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { items }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_keep_the_players_order_once_each() {
        let mut b = Bookmarks::default();
        b.add("https://a.test/map", "Map");
        b.add("https://a.test/boss", "");
        b.add("https://a.test/map", "World map");
        assert_eq!(b.items.len(), 2);
        assert_eq!(b.items[0].title, "World map");
        assert_eq!(b.items[1].title, "https://a.test/boss", "an untitled page is called by its address");
        b.rename(1, "Bosses");
        b.shift(1, -1);
        assert_eq!(b.items[0].title, "Bosses");
        b.shift(0, -1);
        assert_eq!(b.items[0].title, "Bosses", "the first stays first");
        b.sort_by_name();
        assert_eq!(b.items[1].title, "World map");
        assert_eq!(Bookmarks::from_json(&b.to_json()), b);
        assert!(b.remove("world MAP"));
        assert!(b.remove("https://a.test/boss"));
        assert!(!b.remove("nothing"));
        // only web addresses are kept, whatever the file says
        let read = Bookmarks::from_json(&json!([{"title": "x", "url": "javascript:alert(1)"}]));
        assert!(read.items.is_empty());
    }
}

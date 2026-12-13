//! A game's Markdown documents: plain `.md` files in its folder (`games/<id>/notes/`), which the player can
//! also open and fill with any editor. Read and written by name only, inside that folder. Checklist items
//! (`- [ ]` / `- [x]`) can be ticked by their number among the document's items.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A document's name as a file name: what was given, without `.md`, if it is a plain name.
pub(crate) fn doc_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let name = name.strip_suffix(".md").unwrap_or(name).trim();
    if name.is_empty() {
        return Err("the document has no name".into());
    }
    if name.starts_with('.')
        || name.chars().any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control())
        || name.chars().count() > 120
    {
        return Err(format!("not a plain document name: {name}"));
    }
    Ok(name.to_string())
}

/// Where a checklist item's box is in a line: the index of the character inside `[ ]`, and whether it is
/// ticked.
fn check_box(line: &str) -> Option<(usize, bool)> {
    let indent = line.len() - line.trim_start().len();
    let rest = &line[indent..];
    let after = rest.strip_prefix("- ").or_else(|| rest.strip_prefix("* "))?;
    let ticked = match after.get(..3)? {
        "[ ]" => false,
        "[x]" | "[X]" => true,
        _ => return None,
    };
    let tail = after[3..].trim_end_matches(['\n', '\r']);
    (tail.is_empty() || tail.starts_with(' ')).then_some((indent + 3, ticked))
}

/// Whether a line is a checklist item, and its state.
pub(crate) fn is_check(line: &str) -> Option<bool> {
    check_box(line).map(|(_, ticked)| ticked)
}

/// Ticks (`Some(true)`), clears (`Some(false)`) or turns (`None`) checklist item `item` (0 is the first) of
/// a text. Returns the new text and the item's state, or None if there is no such item.
pub(crate) fn tick(text: &str, item: usize, set: Option<bool>) -> Option<(String, bool)> {
    let mut seen = 0;
    let mut out = String::with_capacity(text.len());
    let mut state = None;
    for line in text.split_inclusive('\n') {
        if let Some((at, ticked)) = check_box(line) {
            if seen == item {
                let now = set.unwrap_or(!ticked);
                out.push_str(&line[..at]);
                out.push(if now { 'x' } else { ' ' });
                out.push_str(&line[at + 1..]);
                state = Some(now);
                seen += 1;
                continue;
            }
            seen += 1;
        }
        out.push_str(line);
    }
    state.map(|s| (out, s))
}

/// The line of checklist item `item`: its byte range in `text` and where its box is.
fn item_line(text: &str, item: usize) -> Option<(usize, &str, usize)> {
    let mut seen = 0;
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if let Some((at, _)) = check_box(line) {
            if seen == item {
                return Some((start, line, at));
            }
            seen += 1;
        }
        start += line.len();
    }
    None
}

/// One line of item text: no line breaks.
fn one_line(words: &str) -> String {
    words.split(['\n', '\r']).map(str::trim).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The words of checklist item `item`.
pub(crate) fn item_text(text: &str, item: usize) -> Option<String> {
    let (_, line, at) = item_line(text, item)?;
    Some(line[at + 2..].trim().to_string())
}

/// Gives checklist item `item` new words, keeping its box. None if there is no such item.
pub(crate) fn edit_item(text: &str, item: usize, words: &str) -> Option<String> {
    let (start, line, at) = item_line(text, item)?;
    let end = if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let words = one_line(words);
    let mut out = String::with_capacity(text.len() + words.len());
    out.push_str(&text[..start]);
    out.push_str(&line[..at + 2]);
    if !words.is_empty() {
        out.push(' ');
        out.push_str(&words);
    }
    out.push_str(end);
    out.push_str(&text[start + line.len()..]);
    Some(out)
}

/// Removes checklist item `item`'s line. None if there is no such item.
pub(crate) fn remove_item(text: &str, item: usize) -> Option<String> {
    let (start, line, _) = item_line(text, item)?;
    Some(format!("{}{}", &text[..start], &text[start + line.len()..]))
}

/// Adds an unticked checklist item after item `after` (with its indent and bullet), or at the end of the
/// text when `after` is None. None if there is no such item or no words.
pub(crate) fn add_item(text: &str, after: Option<usize>, words: &str) -> Option<String> {
    let words = one_line(words);
    if words.is_empty() {
        return None;
    }
    match after {
        Some(item) => {
            let (start, line, at) = item_line(text, item)?;
            let end = start + line.len();
            let mut out = text[..end].to_string();
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&line[..at - 1]);
            out.push_str(&format!("[ ] {words}\n"));
            out.push_str(&text[end..]);
            Some(out)
        }
        None => {
            let mut out = text.to_string();
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&format!("- [ ] {words}\n"));
            Some(out)
        }
    }
}

/// One game's documents.
pub(crate) struct Docs {
    dir: PathBuf,
}

impl Docs {
    pub(crate) fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        Ok(self.dir.join(format!("{}.md", doc_name(name)?)))
    }

    /// The documents' names, by name.
    pub(crate) fn list(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                (path.extension()? == "md" && path.is_file()).then_some(())?;
                let name = path.file_stem()?.to_str()?.to_string();
                doc_name(&name).ok()
            })
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    pub(crate) fn read(&self, name: &str) -> Result<String, String> {
        std::fs::read_to_string(self.path(name)?).map_err(|e| format!("cannot read {name}: {e}"))
    }

    /// When the file last changed (to see changes made outside).
    pub(crate) fn modified(&self, name: &str) -> Option<SystemTime> {
        std::fs::metadata(self.path(name).ok()?).and_then(|m| m.modified()).ok()
    }

    /// Creates or replaces a document.
    pub(crate) fn write(&self, name: &str, text: &str) -> Result<(), String> {
        let path = self.path(name)?;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("cannot write {name}: {e}"))
    }

    /// Adds text at the end of a document (made if there is none), on a line of its own.
    pub(crate) fn append(&self, name: &str, text: &str) -> Result<(), String> {
        let mut all = self.read(name).unwrap_or_default();
        if !all.is_empty() && !all.ends_with('\n') {
            all.push('\n');
        }
        if !all.is_empty() {
            all.push('\n');
        }
        all.push_str(text.trim_end());
        all.push('\n');
        self.write(name, &all)
    }

    pub(crate) fn rename(&self, from: &str, to: &str) -> Result<String, String> {
        let to = doc_name(to)?;
        let (a, b) = (self.path(from)?, self.path(&to)?);
        if b.exists() && !to.eq_ignore_ascii_case(&doc_name(from)?) {
            return Err(format!("there is a document called {to} already"));
        }
        std::fs::rename(a, b).map_err(|e| format!("cannot rename {from}: {e}"))?;
        Ok(to)
    }

    /// Removes a document: into `trash` where there is one, else deleted.
    pub(crate) fn delete(&self, name: &str, trash: Option<&Path>) -> Result<(), String> {
        let path = self.path(name)?;
        if let Some(trash) = trash {
            let mut to = trash.join(format!("{}.md", doc_name(name)?));
            let mut n = 2;
            while to.exists() {
                to = trash.join(format!("{} {n}.md", doc_name(name)?));
                n += 1;
            }
            if std::fs::rename(&path, &to).is_ok() {
                return Ok(());
            }
        }
        std::fs::remove_file(&path).map_err(|e| format!("cannot delete {name}: {e}"))
    }

    /// Ticks, clears or turns a checklist item; returns its new state.
    pub(crate) fn tick(&self, name: &str, item: usize, set: Option<bool>) -> Result<bool, String> {
        let text = self.read(name)?;
        let (text, state) = tick(&text, item, set).ok_or_else(|| format!("{name} has no checklist item {item}"))?;
        self.write(name, &text)?;
        Ok(state)
    }

    /// Changes a document's text with `f` (None: nothing to change) and writes it back.
    pub(crate) fn change(&self, name: &str, f: impl FnOnce(&str) -> Option<String>) -> Result<(), String> {
        let text = self.read(name)?;
        let text = f(&text).ok_or_else(|| format!("{name} changed; try again"))?;
        self.write(name, &text)
    }

    /// A name not taken yet, from `base`.
    pub(crate) fn free_name(&self, base: &str) -> String {
        let base = doc_name(base).unwrap_or_else(|_| "Note".into());
        let taken = self.list();
        let mut name = base.clone();
        let mut n = 2;
        while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_file_names() {
        assert_eq!(doc_name(" Boss tips.md "), Ok("Boss tips".into()));
        assert_eq!(doc_name("공략"), Ok("공략".into()));
        for bad in ["", ".md", "../x", "a/b", "a\\b", ".hidden", "c:x"] {
            assert!(doc_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checklist_items_tick_by_number() {
        let text = "# Run\n- [ ] key\n- plain\n  * [x] map\n- [ ]\n-[ ] not an item\n";
        assert_eq!(is_check("- [ ] key"), Some(false));
        assert_eq!(is_check("-[ ] not"), None);
        let (t, on) = tick(text, 0, None).unwrap();
        assert!(on);
        assert!(t.contains("- [x] key"));
        let (t, on) = tick(&t, 1, None).unwrap();
        assert!(!on);
        assert!(t.contains("  * [ ] map"));
        let (t, on) = tick(&t, 2, Some(true)).unwrap();
        assert!(on);
        assert!(t.contains("- [x]\n"));
        assert!(tick(&t, 3, None).is_none());
        assert_eq!(t.lines().count(), text.lines().count());
    }

    #[test]
    fn checklist_items_change_in_place() {
        let text = "# Run\n- [ ] key\n  * [x] map\nend";
        assert_eq!(item_text(text, 1).as_deref(), Some("map"));
        assert_eq!(edit_item(text, 0, "gold\nkey ").unwrap(), "# Run\n- [ ] gold key\n  * [x] map\nend");
        assert_eq!(edit_item(text, 1, "").unwrap(), "# Run\n- [ ] key\n  * [x]\nend");
        assert_eq!(remove_item(text, 0).unwrap(), "# Run\n  * [x] map\nend");
        assert_eq!(add_item(text, Some(1), "boss").unwrap(), "# Run\n- [ ] key\n  * [x] map\n  * [ ] boss\nend");
        assert_eq!(add_item("- [ ] a", Some(0), "b").unwrap(), "- [ ] a\n- [ ] b\n");
        assert_eq!(add_item("# Run", None, "a").unwrap(), "# Run\n- [ ] a\n");
        assert!(add_item(text, None, "  ").is_none());
        assert!(edit_item(text, 2, "x").is_none());
        assert!(remove_item(text, 2).is_none());
        assert_eq!(edit_item("- [ ] a\r\n", 0, "b").unwrap(), "- [ ] b\r\n");
    }

    #[test]
    fn documents_are_files_in_the_folder() {
        let dir = std::env::temp_dir().join(format!("psconnector-docs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let docs = Docs::at(dir.join("notes"));
        assert!(docs.list().is_empty());
        docs.write("Route", "- [ ] key").unwrap();
        docs.append("Route", "Found the key.").unwrap();
        assert_eq!(docs.read("route.md").unwrap(), "- [ ] key\n\nFound the key.\n");
        assert!(docs.tick("Route", 0, None).unwrap());
        assert_eq!(docs.free_name("Route"), "Route 2");
        // a file the player drops in is a document too
        std::fs::write(dir.join("notes/Bosses.md"), "# Bosses").unwrap();
        std::fs::write(dir.join("notes/image.png"), "x").unwrap();
        assert_eq!(docs.list(), vec!["Bosses".to_string(), "Route".into()]);
        assert!(docs.rename("Route", "Bosses").is_err());
        assert_eq!(docs.rename("Route", "Main route"), Ok("Main route".into()));
        let trash = dir.join("trash");
        std::fs::create_dir_all(&trash).unwrap();
        docs.delete("Main route", Some(&trash)).unwrap();
        assert!(trash.join("Main route.md").exists());
        assert_eq!(docs.list(), vec!["Bosses".to_string()]);
        assert!(docs.read("../secret").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

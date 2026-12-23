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

/// Replace only the marker, preserving the original Markdown and line endings.
pub(crate) fn tick(text: &str, item: usize, set: Option<bool>) -> Option<(String, bool)> {
    let (range, was) = super::notes::tasks(text).nth(item)?;
    let now = set.unwrap_or(!was);
    let mut out = text.to_string();
    out.replace_range(range, if now { "[x]" } else { "[ ]" });
    Some((out, now))
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct NotebookState {
    pub(crate) pins: std::collections::BTreeSet<String>,
    pub(crate) draft: Option<Draft>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Draft {
    /// The name and contents when editing began. A missing original means a new note.
    pub(crate) original: Option<(String, String)>,
    pub(crate) title: String,
    pub(crate) body: String,
}

impl Draft {
    /// The body's first line without heading marks: the name of a note saved without a title.
    pub(crate) fn first_line(&self) -> &str {
        self.body.trim_start().lines().next().unwrap_or("").trim_start_matches('#').trim()
    }

    pub(crate) fn save(&self, docs: &Docs) -> Result<String, String> {
        if self.body.trim().is_empty() && self.title.trim().is_empty() {
            return Err("Write something first.".into());
        }
        if let Some((name, before)) = &self.original {
            docs.replace_unchanged(name, before, &self.body)?;
            return Ok(name.clone());
        }
        let name = if self.title.trim().is_empty() {
            docs.free_name(&self.first_line().chars().take(60).collect::<String>())
        } else {
            doc_name(&self.title)?
        };
        docs.create(&name, &self.body)?;
        Ok(name)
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

    pub(crate) fn replace_unchanged(&self, name: &str, before: &str, after: &str) -> Result<(), String> {
        if self.read(name)? != before {
            return Err("The note changed outside the editor. Save a copy to keep both versions.".into());
        }
        self.write(name, after)
    }

    fn create(&self, name: &str, text: &str) -> Result<(), String> {
        use std::io::Write;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        if self.list().iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(format!("A note named {name} already exists."));
        }
        let path = self.path(name)?;
        let mut file = std::fs::File::create_new(&path).map_err(|e| format!("Cannot create {name}: {e}"))?;
        file.write_all(text.as_bytes()).map_err(|e| format!("Cannot write {name}: {e}"))
    }

    pub(crate) fn notebook(&self) -> Result<NotebookState, String> {
        match std::fs::read(self.dir.join(".notebook.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(NotebookState::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub(crate) fn store_notebook(&self, state: &NotebookState) -> Result<(), String> {
        let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let tmp = self.dir.join(".notebook.tmp");
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(tmp, self.dir.join(".notebook.json")))
            .map_err(|e| format!("Could not save the draft and pins: {e}"))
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
    fn rendered_tasks_and_mcp_ignore_code() {
        let text = "```md\n- [ ] example\n```\n\n1. [ ] 퀘스트\r\n   - [x] **보스**\r\n";
        assert_eq!(tick(text, 0, None).unwrap().0, text.replace("1. [ ]", "1. [x]"));
        assert_eq!(tick(text, 1, None).unwrap().0, text.replace("[x]", "[ ]"));
        assert!(tick(text, 2, None).is_none());
    }

    #[test]
    fn draft_recovery_is_per_game_and_preserves_external_changes() {
        let root = std::env::temp_dir().join(format!("psconnector-drafts-{}", std::process::id()));
        let docs = Docs::at(root.join("one"));
        let mut state = NotebookState {
            draft: Some(Draft { body: "## 공략\n- [ ] 열쇠".into(), ..Default::default() }),
            ..Default::default()
        };
        state.pins.insert("공략".into());
        docs.store_notebook(&state).unwrap();
        assert!(docs.list().is_empty());
        assert!(Docs::at(root.join("two")).notebook().unwrap().draft.is_none());
        let saved = docs.notebook().unwrap();
        assert!(saved.pins.contains("공략"));
        let mut draft = saved.draft.unwrap();
        assert_eq!(draft.save(&docs).unwrap(), "공략");
        assert_eq!(draft.save(&docs).unwrap(), "공략 2");
        draft.title = "공략".into();
        assert!(draft.save(&docs).is_err());
        draft.original = Some((draft.title.clone(), draft.body.clone()));
        docs.append("공략", "AI").unwrap();
        assert!(draft.save(&docs).is_err());
        assert!(docs.read("공략").unwrap().contains("AI"));
        std::fs::remove_dir_all(root).unwrap();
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

//! A game's Markdown documents: plain `.md` files in its folder (`games/<id>/notes/`), which the player can
//! also open and fill with any editor, or with AI Chat on the notes disk. Read and written by name only. Checklist items
//! (`- [ ]` / `- [x]`) can be ticked by their number among the document's items.

use std::path::{Path, PathBuf};
#[cfg(feature = "ai-chat")]
use std::sync::Arc;
use std::sync::MutexGuard;
use std::time::SystemTime;

#[cfg(feature = "ai-chat")]
use super::shelf::{Shelf, State};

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

fn file(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.md"))
}

/// A document with text added at its end, as a paragraph of its own.
pub(crate) fn appended(text: &str, more: &str) -> String {
    let mut all = text.to_owned();
    if !all.is_empty() && !all.ends_with('\n') {
        all.push('\n');
    }
    if !all.is_empty() {
        all.push('\n');
    }
    all.push_str(more.trim_end());
    all.push('\n');
    all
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
            docs.free_name(&plain_name(self.first_line()))
        } else {
            doc_name(&self.title)?
        };
        docs.create(&name, &self.body)?;
        Ok(name)
    }
}

/// A file name for a text: its first line, without what a file name cannot have.
pub(crate) fn plain_name(text: &str) -> String {
    let line = text.trim_start().lines().next().unwrap_or_default();
    let clean: String =
        line.chars().map(|c| if "/\\:*?\"<>|#`".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let words = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.trim_start_matches(['.', '-', ' ']).chars().take(60).collect();
    doc_name(&short).unwrap_or_else(|_| "Note".into())
}

/// One game's documents: files in a folder, or on the notes disk with the game's chat ([`Shelf`]).
#[derive(Clone)]
pub(crate) struct Docs {
    at: At,
}

#[derive(Clone)]
enum At {
    Folder(PathBuf),
    #[cfg(feature = "ai-chat")]
    Shelf(Arc<Shelf>),
}

/// Whether the documents can be used yet.
#[derive(Debug, PartialEq)]
pub(crate) enum Ready {
    Yes,
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    Opening,
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    No(String),
}

impl Docs {
    pub(crate) fn at(dir: PathBuf) -> Self {
        Self { at: At::Folder(dir) }
    }

    #[cfg(feature = "ai-chat")]
    pub(crate) fn on(shelf: Arc<Shelf>) -> Self {
        Self { at: At::Shelf(shelf) }
    }

    /// What tells one game's documents from another's.
    pub(crate) fn place(&self) -> PathBuf {
        match &self.at {
            At::Folder(dir) => dir.clone(),
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => Path::new("disk").join(s.game()),
        }
    }

    /// The folder the player can open, when they are plain files.
    pub(crate) fn folder(&self) -> Option<&Path> {
        match &self.at {
            At::Folder(dir) => Some(dir),
            #[cfg(feature = "ai-chat")]
            At::Shelf(_) => None,
        }
    }

    pub(crate) fn ready(&self) -> Ready {
        match &self.at {
            At::Folder(_) => Ready::Yes,
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => match s.state() {
                State::Ready => Ready::Yes,
                State::Opening => Ready::Opening,
                State::Failed(e) => Ready::No(e),
            },
        }
    }

    /// Blocks until they are read. Not for the window's thread.
    pub(crate) fn wait(&self) -> Result<(), String> {
        match &self.at {
            At::Folder(_) => Ok(()),
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.wait(),
        }
    }

    /// Why the last changes are not saved.
    pub(crate) fn unsaved(&self) -> Option<String> {
        match &self.at {
            At::Folder(_) => None,
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.unsaved(),
        }
    }

    /// Opens or saves again after it did not work.
    pub(crate) fn retry(&self) {
        match &self.at {
            At::Folder(_) => {}
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.retry(),
        }
    }

    /// Held over a change made of a read and a write: the player, the AI in the panel and one outside may
    /// change the same note.
    fn edit(&self) -> Option<MutexGuard<'_, ()>> {
        match &self.at {
            At::Folder(_) => None,
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => Some(s.edit.lock().unwrap_or_else(|e| e.into_inner())),
        }
    }

    /// The documents' names, by name.
    #[cfg_attr(not(feature = "ai-chat"), allow(clippy::infallible_destructuring_match))]
    pub(crate) fn list(&self) -> Vec<String> {
        let dir = match &self.at {
            At::Folder(dir) => dir,
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => return s.list(),
        };
        let mut names: Vec<String> = std::fs::read_dir(dir)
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
        let name = doc_name(name)?;
        match &self.at {
            At::Folder(dir) => {
                std::fs::read_to_string(file(dir, &name)).map_err(|e| format!("cannot read {name}: {e}"))
            }
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.read(&name),
        }
    }

    /// When it last changed (to see changes made outside).
    pub(crate) fn modified(&self, name: &str) -> Option<SystemTime> {
        let name = doc_name(name).ok()?;
        match &self.at {
            At::Folder(dir) => std::fs::metadata(file(dir, &name)).and_then(|m| m.modified()).ok(),
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.modified(&name),
        }
    }

    /// Creates or replaces a document.
    pub(crate) fn write(&self, name: &str, text: &str) -> Result<(), String> {
        let name = doc_name(name)?;
        match &self.at {
            At::Folder(dir) => {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                std::fs::write(file(dir, &name), text).map_err(|e| format!("cannot write {name}: {e}"))
            }
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.write(&name, text),
        }
    }

    /// Adds text at the end of a document (made if there is none), on a line of its own.
    pub(crate) fn append(&self, name: &str, text: &str) -> Result<(), String> {
        let _edit = self.edit();
        self.write(name, &appended(&self.read(name).unwrap_or_default(), text))
    }

    pub(crate) fn rename(&self, from: &str, to: &str) -> Result<String, String> {
        let to = doc_name(to)?;
        let from = doc_name(from)?;
        match &self.at {
            At::Folder(dir) => {
                let (a, b) = (file(dir, &from), file(dir, &to));
                if b.exists() && !to.eq_ignore_ascii_case(&from) {
                    return Err(format!("there is a document called {to} already"));
                }
                std::fs::rename(a, b).map_err(|e| format!("cannot rename {from}: {e}"))?;
            }
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.rename(&from, &to)?,
        }
        Ok(to)
    }

    /// Deletes a document (into the system's trash where there is one).
    pub(crate) fn delete(&self, name: &str) -> Result<(), String> {
        self.delete_with(name, crate::platform::files::delete)
    }

    #[cfg(all(test, feature = "ai-chat"))]
    pub(crate) fn delete_for_test(&self, name: &str) {
        self.delete_with(name, |p| std::fs::remove_file(p)).unwrap();
    }

    fn delete_with(&self, name: &str, delete: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<(), String> {
        let name = doc_name(name)?;
        let failed = |e: std::io::Error| format!("cannot delete {name}: {e}");
        match &self.at {
            At::Folder(dir) => delete(&file(dir, &name)).map_err(failed),
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => {
                // the trash takes files: it gets one with the note, from where the player can take it back
                let dir = std::env::temp_dir().join(format!("psconnector-{}", std::process::id()));
                let copy = file(&dir, &name);
                let text = s.read(&name)?;
                let trash = || {
                    std::fs::create_dir_all(&dir)?;
                    std::fs::write(&copy, text)?;
                    delete(&copy)
                };
                trash().map_err(failed)?;
                s.remove(&name)
            }
        }
    }

    /// Ticks, clears or turns a checklist item; returns its new state.
    pub(crate) fn tick(&self, name: &str, item: usize, set: Option<bool>) -> Result<bool, String> {
        let _edit = self.edit();
        let text = self.read(name)?;
        let (text, state) = tick(&text, item, set).ok_or_else(|| format!("{name} has no checklist item {item}"))?;
        self.write(name, &text)?;
        Ok(state)
    }

    pub(crate) fn replace_unchanged(&self, name: &str, before: &str, after: &str) -> Result<(), String> {
        let _edit = self.edit();
        if self.read(name)? != before {
            return Err("The note changed outside the editor. Save a copy to keep both versions.".into());
        }
        self.write(name, after)
    }

    pub(crate) fn create(&self, name: &str, text: &str) -> Result<(), String> {
        let _edit = self.edit();
        if self.list().iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(format!("A note named {name} already exists."));
        }
        match &self.at {
            At::Folder(dir) => {
                use std::io::Write;
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                let mut file = std::fs::File::create_new(file(dir, &doc_name(name)?))
                    .map_err(|e| format!("Cannot create {name}: {e}"))?;
                file.write_all(text.as_bytes()).map_err(|e| format!("Cannot write {name}: {e}"))
            }
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.write(&doc_name(name)?, text),
        }
    }

    pub(crate) fn notebook(&self) -> Result<NotebookState, String> {
        let bytes = match &self.at {
            At::Folder(dir) => match std::fs::read(dir.join(".notebook.json")) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.to_string()),
            },
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => s.notebook()?,
        };
        bytes.map_or_else(|| Ok(NotebookState::default()), |b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    }

    #[cfg_attr(not(feature = "ai-chat"), allow(clippy::infallible_destructuring_match))]
    pub(crate) fn store_notebook(&self, state: &NotebookState) -> Result<(), String> {
        let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
        let dir = match &self.at {
            At::Folder(dir) => dir,
            #[cfg(feature = "ai-chat")]
            At::Shelf(s) => return s.store_notebook(bytes),
        };
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let tmp = dir.join(".notebook.tmp");
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(tmp, dir.join(".notebook.json")))
            .map_err(|e| format!("Could not save the draft and pins: {e}"))
    }

    /// Copies the Markdown files in `from` in as new notes; how many. One that is here already is left out.
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))] // files in a folder need no import
    pub(crate) fn import(&self, from: &Path) -> Result<usize, String> {
        let others = Docs::at(from.to_owned());
        let mut n = 0;
        for name in others.list() {
            let text = others.read(&name)?;
            if self.read(&name).is_ok_and(|have| have == text) {
                continue;
            }
            self.create(&self.free_name(&name), &text)?;
            n += 1;
        }
        Ok(n)
    }

    /// Writes notes (`only` one, or all) as files into `to`, over none that is there; how many.
    #[cfg_attr(not(feature = "ai-chat"), allow(dead_code))]
    pub(crate) fn export(&self, to: &Path, only: Option<&str>) -> Result<usize, String> {
        let there = Docs::at(to.to_owned());
        let names = only.map_or_else(|| self.list(), |n| vec![n.to_owned()]);
        for name in &names {
            there.create(&there.free_name(name), &self.read(name)?)?;
        }
        Ok(names.len())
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
    fn a_note_is_named_by_its_first_line() {
        assert_eq!(plain_name("## **Boss**: how?\ntext"), "Boss how");
        assert_eq!(plain_name("- [ ] 열쇠"), "[ ] 열쇠");
        assert_eq!(plain_name("..."), "Note");
        assert_eq!(plain_name(""), "Note");
    }

    #[test]
    fn notes_come_in_and_go_out_as_files() {
        let root = std::env::temp_dir().join(format!("psconnector-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (docs, other) = (Docs::at(root.join("a")), Docs::at(root.join("b")));
        docs.write("Route", "north").unwrap();
        other.write("Route", "south").unwrap();
        other.write("Boss", "fire").unwrap();
        assert_eq!(docs.import(&root.join("b")), Ok(2));
        assert_eq!(docs.list(), ["Boss", "Route", "Route 2"]);
        assert_eq!(docs.read("Route 2").unwrap(), "south");
        assert_eq!(docs.export(&root.join("b"), Some("Boss")), Ok(1));
        assert_eq!(other.read("Boss 2").unwrap(), "fire");
        std::fs::remove_dir_all(root).unwrap();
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
        assert!(docs.delete_with("Main route", |_| Err(std::io::ErrorKind::Other.into())).is_err());
        assert_eq!(docs.list().len(), 2, "kept when it cannot be deleted");
        docs.delete_with("Main route", |path| std::fs::remove_file(path)).unwrap();
        assert_eq!(docs.list(), vec!["Bosses".to_string()]);
        assert!(docs.read("../secret").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

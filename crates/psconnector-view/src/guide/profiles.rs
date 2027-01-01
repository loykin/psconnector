//! One file per game the player has chosen, `games/<id>.json` in the settings folder: its name and other
//! names, the guide pages read ([`Memory`]), bookmarks and when it was played; its documents are files in
//! `games/<id>/notes/` ([`Docs`]). The game is the key that
//! keeps one game's history apart from another's; nothing about a game is in the code.
//! Keys this version does not know (later steps add screen regions and prints) are kept as they are.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::bookmarks::Bookmarks;
use super::docs::Docs;
use super::memory::Memory;
use super::notes::Note;

/// One time the game was chosen in a session, and for how long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Play {
    /// Unix seconds
    pub(crate) start: u64,
    pub(crate) secs: u64,
}

/// Plays kept per game.
const PLAYS_KEPT: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Profile {
    /// The file's name, from the name the game was first given
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) other_names: Vec<String>,
    pub(crate) memory: Memory,
    /// Notes the first version kept here, until they are moved into documents
    legacy_notes: Vec<Note>,
    /// Oldest first
    pub(crate) plays: Vec<Play>,
    pub(crate) bookmarks: Bookmarks,
    /// What the file holds besides the above
    extra: Map<String, Value>,
}

impl Profile {
    /// Whether `name` is one of its names, or the one it was first given.
    pub(crate) fn was_called(&self, name: &str) -> bool {
        self.is_called(name) || id_for(name) == self.id
    }

    pub(crate) fn new(name: &str) -> Self {
        Self {
            id: id_for(name),
            name: name.trim().to_string(),
            other_names: Vec::new(),
            memory: Memory::default(),
            legacy_notes: Vec::new(),
            plays: Vec::new(),
            bookmarks: Bookmarks::default(),
            extra: Map::new(),
        }
    }

    /// Whether `name` is this game's name or one of its other names.
    pub(crate) fn is_called(&self, name: &str) -> bool {
        let name = name.trim();
        self.name.eq_ignore_ascii_case(name) || self.other_names.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// When it was last chosen (Unix seconds; 0 if never).
    pub(crate) fn last_played(&self) -> u64 {
        self.plays.last().map_or(0, |p| p.start)
    }

    /// A play that started now.
    pub(crate) fn start_play(&mut self, now: u64) {
        self.plays.push(Play { start: now, secs: 0 });
        let over = self.plays.len().saturating_sub(PLAYS_KEPT);
        self.plays.drain(..over);
    }

    /// The play that started at `start` lasted until `now`.
    pub(crate) fn end_play(&mut self, start: u64, now: u64) {
        if let Some(p) = self.plays.iter_mut().rev().find(|p| p.start == start) {
            p.secs = now.saturating_sub(start);
        }
    }

    fn to_json(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("name".into(), self.name.clone().into());
        m.insert("other_names".into(), self.other_names.clone().into());
        m.insert("pages".into(), self.memory.to_json());
        let plays = self.plays.iter().map(|p| serde_json::json!({"start": p.start, "secs": p.secs})).collect();
        m.insert("plays".into(), Value::Array(plays));
        m.insert("bookmarks".into(), self.bookmarks.to_json());
        Value::Object(m)
    }

    fn from_json(id: &str, v: Value) -> Option<Self> {
        let Value::Object(mut m) = v else { return None };
        let name = m.remove("name")?.as_str()?.to_string();
        let strings = |v: Option<Value>| -> Vec<String> {
            v.and_then(|v| v.as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()))
                .unwrap_or_default()
        };
        let other_names = strings(m.remove("other_names"));
        let memory = Memory::from_json(&m.remove("pages").unwrap_or_default());
        let legacy_notes = m
            .remove("notes")
            .and_then(|n| n.as_array().map(|a| a.iter().filter_map(Note::from_json).collect()))
            .unwrap_or_default();
        let plays = m
            .remove("plays")
            .and_then(|n| {
                n.as_array().map(|a| {
                    a.iter()
                        .filter_map(|p| {
                            Some(Play { start: p["start"].as_u64()?, secs: p["secs"].as_u64().unwrap_or(0) })
                        })
                        .collect()
                })
            })
            .unwrap_or_default();
        let bookmarks = Bookmarks::from_json(&m.remove("bookmarks").unwrap_or_default());
        Some(Self { id: id.to_string(), name, other_names, memory, legacy_notes, plays, bookmarks, extra: m })
    }
}

/// A file name from a game's name: lower case letters and digits (any script), the rest as `-`.
pub(crate) fn id_for(name: &str) -> String {
    let mut id = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            id.push(c);
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-').to_string();
    if id.is_empty() { "game".into() } else { id }
}

/// The games known on this computer.
pub(crate) struct Profiles {
    dir: PathBuf,
    pub(crate) games: Vec<Profile>,
    /// Whether documents are on the notes disk: the player's own games are, those of a test are files
    #[cfg(feature = "ai-chat")]
    on_disk: bool,
}

impl Profiles {
    /// The games folder (Settings → Folders).
    pub(crate) fn load() -> Self {
        #[allow(unused_mut)]
        let mut games = Self::at(crate::folders::Folder::Games.path());
        #[cfg(feature = "ai-chat")]
        {
            games.on_disk = crate::agent::notes::Disk::available();
        }
        games
    }

    /// Reads every profile in `dir` (none if it does not exist yet).
    pub(crate) fn at(dir: PathBuf) -> Self {
        let mut games: Vec<Profile> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                let id = path.file_stem()?.to_str()?.to_string();
                if path.extension()? != "json" {
                    return None;
                }
                let v = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
                Profile::from_json(&id, v)
            })
            .collect();
        games.sort_by_key(|g| g.name.to_lowercase());
        let profiles = Self {
            dir,
            games,
            #[cfg(feature = "ai-chat")]
            on_disk: false,
        };
        profiles.move_legacy_notes();
        profiles
    }

    pub(crate) fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// A game's documents.
    pub(crate) fn docs(&self, p: &Profile) -> Docs {
        #[cfg(feature = "ai-chat")]
        if let Some(shelf) = self.shelf(p) {
            return Docs::on(shelf);
        }
        Docs::at(self.dir.join(&p.id).join("notes"))
    }

    /// What a game has on the notes disk; its folder of notes from before is copied there once.
    #[cfg(feature = "ai-chat")]
    pub(crate) fn shelf(&self, p: &Profile) -> Option<std::sync::Arc<super::shelf::Shelf>> {
        use super::shelf::Shelf;
        let before = self.dir.join(&p.id).join("notes");
        self.on_disk.then(|| Shelf::open(crate::agent::notes::Disk::standard(), &p.id, &before))
    }

    /// Moves notes the first version kept in a profile into documents, once: each becomes a file named by
    /// its title, and the profile is written without them.
    fn move_legacy_notes(&self) {
        for p in self.games.iter().filter(|p| !p.legacy_notes.is_empty()) {
            let docs = self.docs(p);
            let moved = p.legacy_notes.iter().all(|n| {
                let name = docs.free_name(if n.title.trim().is_empty() { "Note" } else { &n.title });
                docs.write(&name, &format!("{}\n", n.text.trim_end())).is_ok()
            });
            if moved {
                let mut p = p.clone();
                p.legacy_notes.clear();
                self.save(&p);
                log::info!("guide: moved the notes of {} into {}", p.name, docs.place().display());
            }
        }
    }

    /// The games, played last first (never played ones last, by name).
    pub(crate) fn recent(&self) -> Vec<&Profile> {
        let mut games: Vec<&Profile> = self.games.iter().collect();
        games.sort_by_key(|g| std::cmp::Reverse(g.last_played()));
        games
    }

    /// Gives the game called `name` another name, unless another game already has it.
    pub(crate) fn add_other_name(&mut self, name: &str, other: &str) -> Result<(), String> {
        let other = other.trim();
        if other.is_empty() {
            return Err("the name is empty".into());
        }
        if let Some(g) = self.find(other) {
            return if g.is_called(name) { Ok(()) } else { Err(format!("\"{other}\" is already {}", g.name)) };
        }
        let p = self.find_mut(name).ok_or_else(|| format!("no game called {name}"))?;
        p.other_names.push(other.to_string());
        let p = p.clone();
        self.save(&p);
        Ok(())
    }

    /// Changes the name of the game called `name`; its pages, bookmarks and notes stay with it. Refused when
    /// another game has the new name.
    pub(crate) fn rename(&mut self, name: &str, new: &str) -> Result<(), String> {
        let new = new.trim();
        if new.is_empty() {
            return Err("the name is empty".into());
        }
        let id = self.find(name).ok_or_else(|| format!("no game called {name}"))?.id.clone();
        if let Some(g) = self.find(new).filter(|g| g.id != id) {
            return Err(format!("\"{new}\" is already {}", g.name));
        }
        let p = self.games.iter_mut().find(|g| g.id == id).expect("just found");
        p.name = new.to_string();
        p.other_names.retain(|n| !n.eq_ignore_ascii_case(new));
        let p = p.clone();
        self.save(&p);
        self.games.sort_by_key(|g| g.name.to_lowercase());
        Ok(())
    }

    pub(crate) fn find(&self, name: &str) -> Option<&Profile> {
        self.games.iter().find(|g| g.is_called(name))
    }

    pub(crate) fn find_mut(&mut self, name: &str) -> Option<&mut Profile> {
        self.games.iter_mut().find(|g| g.is_called(name))
    }

    /// The game called `name`, made (and saved) if it is new.
    pub(crate) fn named(&mut self, name: &str) -> &mut Profile {
        if self.find(name).is_none() {
            let mut p = Profile::new(name);
            // two names that make the same file name stay two games
            let base = p.id.clone();
            let mut n = 2;
            while self.games.iter().any(|g| g.id == p.id) {
                p.id = format!("{base}-{n}");
                n += 1;
            }
            self.save(&p);
            self.games.push(p);
            self.games.sort_by_key(|g| g.name.to_lowercase());
        }
        self.find_mut(name).expect("just made")
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Writes one game's file.
    pub(crate) fn save(&self, p: &Profile) {
        if let Err(e) = write(&self.path(&p.id), &p.to_json()) {
            log::warn!("cannot save the guide profile {}: {e}", p.id);
        }
    }

    /// Forgets a whole game: its file is removed, and its folder of documents goes to the system's trash
    /// (deleted where there is none).
    pub(crate) fn forget(&mut self, name: &str) {
        if let Some(i) = self.games.iter().position(|g| g.is_called(name)) {
            let p = self.games.remove(i);
            #[cfg(feature = "ai-chat")]
            if let Some(shelf) = self.shelf(&p) {
                shelf.forget();
            }
            let _ = std::fs::remove_file(self.path(&p.id));
            let folder = self.dir.join(&p.id);
            if folder.exists()
                && let Err(e) = crate::platform::files::delete(&folder)
            {
                log::warn!("{}: its documents stay in {}: {e}", p.name, folder.display());
            }
        }
    }
}

fn write(path: &Path, v: &Value) -> std::io::Result<()> {
    psconnector_protocol::settings::write(path, &format!("{v:#}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("psconnector-guide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn file_names_come_from_the_name() {
        assert_eq!(id_for("Like a Dragon: Infinite Wealth"), "like-a-dragon-infinite-wealth");
        assert_eq!(id_for(" 용과 같이 8 "), "용과-같이-8");
        assert_eq!(id_for("../.."), "game");
    }

    #[test]
    fn a_profile_reads_back_as_saved_and_keeps_unknown_keys() {
        let dir = temp_dir("roundtrip");
        let mut ps = Profiles::at(dir.clone());
        assert!(ps.games.is_empty());
        let p = ps.named("Astro Bot");
        p.other_names.push("アストロボット".into());
        p.memory.visit("https://guide.test/1", Some("World 1"), 100);
        p.memory.set_scroll("https://guide.test/1", 0.5);
        p.bookmarks.add("https://guide.test/map", "Map");
        p.start_play(1000);
        p.end_play(1000, 1600);
        ps.save(ps.find("astro bot").unwrap());
        // a key from a later version survives a save by this one
        let path = dir.join("astro-bot.json");
        let mut raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        raw["regions"] = serde_json::json!([[0.1, 0.1, 0.3, 0.2]]);
        std::fs::write(&path, raw.to_string()).unwrap();

        let mut again = Profiles::at(dir.clone());
        let p = again.find("アストロボット").expect("found by another name").clone();
        assert_eq!(p.name, "Astro Bot");
        assert_eq!(p.memory.last().map(|p| (p.title.as_str(), p.scroll)), Some(("World 1", 0.5)));
        assert_eq!(p.plays, vec![Play { start: 1000, secs: 600 }]);
        assert_eq!(p.bookmarks.items.len(), 1);
        again.save(&p);
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw["regions"].is_array());

        // the same file name for another game gets a number
        assert_eq!(again.named("astro-bot!").id, "astro-bot-2");
        again.forget("Astro Bot");
        assert!(!path.exists());
        assert_eq!(Profiles::at(dir.clone()).games.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_renamed_game_keeps_what_it_has() {
        let dir = temp_dir("rename");
        let mut ps = Profiles::at(dir.clone());
        ps.named("Astro Bto").bookmarks.add("https://guide.test/map", "Map");
        ps.named("Elden Ring");
        let docs = ps.docs(ps.find("Astro Bto").unwrap()).place();
        assert!(ps.rename("Astro Bto", "elden ring").is_err(), "another game's name");
        assert!(ps.rename("Astro Bto", " ").is_err());
        ps.rename("Astro Bto", " Astro Bot ").unwrap();
        let again = Profiles::at(dir.clone());
        assert!(again.find("Astro Bto").is_none());
        let p = again.find("Astro Bot").unwrap();
        assert_eq!(p.bookmarks.items.len(), 1);
        assert_eq!(again.docs(p).place(), docs, "the notes stay where they are");
        assert_eq!(again.games.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notes_of_the_first_version_move_into_documents_once() {
        let dir = temp_dir("legacy");
        std::fs::create_dir_all(&dir).unwrap();
        let old = serde_json::json!({"name": "Astro Bot", "notes": [
            {"title": "Tip", "text": "- jump", "from": "AI", "when": 7},
            {"title": "Tip", "text": "- run", "from": "player", "when": 8},
            {"title": "", "text": "untitled", "from": "player", "when": 9},
        ]});
        std::fs::write(dir.join("astro-bot.json"), old.to_string()).unwrap();
        let ps = Profiles::at(dir.clone());
        let docs = ps.docs(ps.find("Astro Bot").unwrap());
        assert_eq!(docs.list(), vec!["Note".to_string(), "Tip".into(), "Tip 2".into()]);
        assert_eq!(docs.read("Tip 2").unwrap(), "- run\n");
        let raw: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("astro-bot.json")).unwrap()).unwrap();
        assert!(raw.get("notes").is_none(), "moved once: the profile no longer has them");
        Profiles::at(dir.clone());
        assert_eq!(docs.list().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! One file per game the player has chosen, `games/<id>.json` in the settings folder: its name and other
//! names, the guide pages read ([`Memory`]), the notes and when it was played. The game is the key that
//! keeps one game's history apart from another's; nothing about a game is in the code.
//! Keys this version does not know (later steps add screen regions and prints) are kept as they are.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::bookmarks::Bookmarks;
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
    pub(crate) notes: Vec<Note>,
    /// Oldest first
    pub(crate) plays: Vec<Play>,
    pub(crate) bookmarks: Bookmarks,
    /// What the file holds besides the above
    extra: Map<String, Value>,
}

impl Profile {
    pub(crate) fn new(name: &str) -> Self {
        Self {
            id: id_for(name),
            name: name.trim().to_string(),
            other_names: Vec::new(),
            memory: Memory::default(),
            notes: Vec::new(),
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
        m.insert("notes".into(), Value::Array(self.notes.iter().map(Note::to_json).collect()));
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
        let notes = m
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
        Some(Self { id: id.to_string(), name, other_names, memory, notes, plays, bookmarks, extra: m })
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
}

impl Profiles {
    /// `games/` in the settings folder.
    pub(crate) fn load() -> Self {
        Self::at(psconnector_protocol::settings::dir().join("games"))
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
        Self { dir, games }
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
        if let Err(e) = write(&self.dir, &self.path(&p.id), &p.to_json()) {
            log::warn!("cannot save the guide profile {}: {e}", p.id);
        }
    }

    /// Forgets a whole game: its file is removed.
    pub(crate) fn forget(&mut self, name: &str) {
        if let Some(i) = self.games.iter().position(|g| g.is_called(name)) {
            let p = self.games.remove(i);
            let _ = std::fs::remove_file(self.path(&p.id));
        }
    }
}

fn write(dir: &Path, path: &Path, v: &Value) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(path, format!("{v:#}\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guide::context::Source;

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
        p.notes.push(Note { title: "Tip".into(), text: "- jump".into(), from: Source::Ai, when: 7 });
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
        assert_eq!(p.notes.len(), 1);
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
}

//! The macros an AI writes for the player (ADR 0007): saved in the macros folder, read, and given back what they were.
//! An AI changes only what [`made_by_ai`] says is an AI's. Of the player's own it can read how they work.
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::script::{DATA, Script, plain, replace};
use super::{MACRO_FILE, MacroDef, load_macros, made_by_ai, options, parts, remove_folder};
use crate::guide::docs::plain_name;
use crate::platform::files as disk;

const SCRIPT: &str = "main.py";
/// Bytes of a script, or of a file read
const LONGEST: usize = 64 << 10;
/// Files of a macro that are named to the AI
const NAMED: usize = 100;

/// How a macro is written, for the AI to read first.
pub(crate) fn guide() -> String {
    const HELPER: &str = include_str!("../../../../python/psconnector.py");
    // what follows is how find() and ocr() do it
    let helper = HELPER.split("\n# ------------------------------------------------------------").next();
    format!(
        "{}\n\nThe whole of psconnector.py that a script uses:\n\n{}",
        include_str!("../../../../macros/README.md"),
        helper.unwrap_or(HELPER)
    )
}

/// What an AI gives to save.
pub(crate) struct Draft<'a> {
    pub(crate) name: &'a str,
    pub(crate) about: Option<&'a str>,
    pub(crate) script: &'a str,
    /// None leaves what the macro has
    pub(crate) needs: Option<Vec<String>>,
    pub(crate) limit_min: Option<u32>,
    /// What the player chooses before a run, as in `macro.json`; an empty list takes them away
    pub(crate) options: Option<Value>,
    /// More files, which must be new to the macro
    pub(crate) files: Vec<(String, Vec<u8>)>,
}

/// What an AI writes of a macro, as it was at one time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Version {
    json: String,
    script: String,
}

/// A macro saved by an AI. `before` is None for a new one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    /// Its folder's name
    pub(crate) name: String,
    pub(crate) before: Option<Version>,
    pub(crate) after: Version,
}

/// A macro as the player is shown it before they approve something.
pub(crate) struct Shown {
    pub(crate) def: MacroDef,
    /// Of a script's files
    pub(crate) digest: Option<String>,
    /// The script, or the command of one of the player's own
    pub(crate) runs: Option<String>,
}

/// The macros there are, for an AI. Folders are looked at anew each time: the player may change them meanwhile.
#[derive(Clone)]
pub(crate) struct Kept {
    sources: Vec<PathBuf>,
    added: Vec<PathBuf>,
}

/// One change at a time: an answer and the player's Undo may come together.
static CHANGING: Mutex<()> = Mutex::new(());

impl Kept {
    pub(crate) fn now() -> Self {
        Self { sources: crate::folders::macro_sources(), added: crate::folders::added_macros() }
    }

    #[cfg(test)]
    pub(crate) fn at(folder: &Path) -> Self {
        Self { sources: vec![folder.to_path_buf()], added: Vec::new() }
    }

    fn all(&self) -> Vec<MacroDef> {
        // the only failure of the whole list that matters here is that it is empty
        load_macros(&self.sources, &self.added).unwrap_or_default()
    }

    /// The folder new macros go to, as recordings do.
    fn root(&self) -> Result<&Path, String> {
        let root = self.sources.iter().find(|p| !p.is_file());
        root.map(PathBuf::as_path).ok_or_else(|| "There is no macros folder to save into.".into())
    }

    pub(crate) fn list(&self) -> Value {
        let one = |m: MacroDef| {
            let v = m.dir.as_deref().and_then(|d| text_of(&d.join(MACRO_FILE)).ok());
            let v: Value = v.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let kind = match (&m.script, &m.recording) {
                (Some(_), _) => "script in Pocketbox",
                (_, Some(_)) => "recording",
                _ => "the player's own command",
            };
            json!({"name": m.name, "kind": kind, "yours": self.is_ais(&m), "about": v["about"], "options": v["options"]})
        };
        self.all().into_iter().map(one).collect()
    }

    /// Whether an AI may change it.
    fn is_ais(&self, m: &MacroDef) -> bool {
        m.dir.as_deref().is_some_and(|d| d.parent() == self.root().ok() && made_by_ai(d).is_ok())
    }

    /// A file of a macro; without one, its description and the names of its files.
    pub(crate) fn read(&self, name: &str, file: Option<&str>) -> Result<String, String> {
        let m = self.find(name).ok_or_else(|| format!("There is no macro called {name}."))?;
        let dir = m.dir.as_deref().ok_or("This macro is a line in the player's list and has no files.")?;
        let mut names = Vec::new();
        files(dir, "", 0, &mut names);
        let Some(file) = file.filter(|f| *f != MACRO_FILE) else {
            let mut v: Value = serde_json::from_str(&text_of(&dir.join(MACRO_FILE))?).map_err(|e| e.to_string())?;
            // there may be a password in one
            if let Some(env) = v.get_mut("env").and_then(Value::as_object_mut) {
                env.values_mut().for_each(|v| *v = "(not shown)".into());
            }
            let (can, other): (Vec<_>, Vec<_>) = names.into_iter().partition(|n| readable(n));
            return Ok(json!({"macro.json": v, "files": can, "other_files": other}).to_string());
        };
        // only as listed: no way out of the folder
        if !readable(file) || !names.iter().any(|n| n == file) {
            return Err(format!("{file} is not a file of this macro that you can read."));
        }
        text_of(&dir.join(file))
    }

    fn find(&self, name: &str) -> Option<MacroDef> {
        let name = name.trim().to_lowercase();
        let folder = |m: &MacroDef| m.dir.as_ref().and_then(|d| Some(d.file_name()?.to_string_lossy().to_lowercase()));
        let all = self.all();
        let named = all.iter().find(|m| m.name.to_lowercase() == name);
        named.or_else(|| all.iter().find(|m| folder(m).as_ref() == Some(&name))).cloned()
    }

    /// A picture of a macro, such as a screen its script kept.
    pub(crate) fn picture(&self, name: &str, file: &str) -> Result<Vec<u8>, String> {
        let dir = self.find(name).and_then(|m| m.dir).ok_or_else(|| format!("There is no macro called {name}."))?;
        let mut names = Vec::new();
        files(&dir, "", 0, &mut names);
        let listed = file.ends_with(".png") && names.iter().any(|n| n == file);
        let small = listed && dir.join(file).metadata().is_ok_and(|m| m.len() < 8 << 20);
        let bytes = small.then(|| std::fs::read(dir.join(file)).ok()).flatten();
        bytes.ok_or_else(|| format!("{file} is not a picture of this macro that you can see."))
    }

    /// What the name an AI wants for a macro means.
    pub(crate) fn draft(&self, name: &str) -> Result<String, String> {
        match self.find(name) {
            Some(m) if self.is_ais(&m) => Ok(format!("{} is yours: read it, then change it.", m.name)),
            Some(m) => Err(own(&m)),
            None if name.trim().is_empty() => Err("A macro needs a name.".into()),
            None => Ok(format!("{} is a new macro.", plain_name(name))),
        }
    }

    /// The folder of an AI's macro.
    pub(crate) fn folder(&self, name: &str) -> Result<PathBuf, String> {
        let m = self.find(name).ok_or_else(|| format!("There is no macro called {name}. Save it first."))?;
        if self.is_ais(&m) { m.dir.ok_or_else(|| "It has no folder.".into()) } else { Err(own(&m)) }
    }

    /// A macro to run.
    pub(crate) fn to_run(&self, name: &str) -> Result<Shown, String> {
        let def = self.find(name).ok_or_else(|| format!("There is no macro called {name}."))?;
        let (digest, runs) = match (&def.script, &def.recording) {
            (Some(folder), _) => {
                let script = Script::read(folder).map_err(|e| format!("{e:#}"))?;
                (Some(script.digest()), Some(script.source()))
            }
            (None, Some(_)) => (None, None),
            (None, None) => (None, Some(def.cmd.clone())),
        };
        Ok(Shown { def, digest, runs })
    }

    /// Whether a macro is still what was shown.
    pub(crate) fn is_as_shown(&self, shown: &Shown) -> bool {
        self.to_run(&shown.def.name).is_ok_and(|now| now.def == shown.def && now.digest == shown.digest)
    }

    /// An AI's macro to delete, which may be one that does not run.
    pub(crate) fn to_delete(&self, name: &str) -> Result<Shown, String> {
        let def = self.find(name).ok_or_else(|| format!("There is no macro called {name}."))?;
        if !self.is_ais(&def) {
            return Err(format!("{} is the player's own macro, which only they can delete.", def.name));
        }
        let script = def.script.as_deref().and_then(|folder| Script::read(folder).ok());
        Ok(Shown { digest: script.as_ref().map(Script::digest), runs: None, def })
    }

    /// Deletes it, to the trash where there is one, if it is still what was shown.
    pub(crate) fn delete(&self, shown: &Shown) -> Result<(), String> {
        let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        let now = self.to_delete(&shown.def.name)?;
        if now.def != shown.def || now.digest != shown.digest {
            return Err("The macro changed meanwhile. It stays.".into());
        }
        let dir = now.def.dir.ok_or("It has no folder.")?;
        // a test leaves nothing in the trash
        remove_folder(
            &dir,
            &self.sources,
            |dir| {
                if cfg!(test) { std::fs::remove_dir_all(dir) } else { disk::delete(dir) }
            },
        )
    }

    /// Adds a picture to an AI's macro. False when there is no such macro yet.
    pub(crate) fn add(&self, name: &str, file: &str, png: &[u8]) -> Result<bool, String> {
        let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        if !file.ends_with(".png") || !plain(file) {
            return Err(format!("{file} is not a plain file name ending in .png."));
        }
        if self.find(name).is_none() {
            return Ok(false);
        }
        let dir = self.folder(name)?;
        add_new(&dir, &[(file.into(), png.to_vec())])?;
        Ok(true)
    }

    /// Writes a new macro, or changes one an AI made.
    pub(crate) fn save(&self, draft: &Draft) -> Result<Saved, String> {
        let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        if draft.script.trim().is_empty() || draft.script.len() > LONGEST || draft.script.contains('\0') {
            return Err("The script is empty or longer than 64 KB.".into());
        }
        if draft.about.is_some_and(|a| a.chars().count() > 300) {
            return Err("about is longer than 300 characters.".into());
        }
        if let Some(needs) = &draft.needs {
            parts::named(needs).map_err(|e| e.to_string())?;
        }
        if let Some(o) = &draft.options {
            options::read(o)?;
        }
        let root = self.root()?;
        let (dir, before) = match self.find(draft.name) {
            Some(m) if self.is_ais(&m) => {
                let dir = m.dir.ok_or("It has no folder.")?;
                let before = version(&dir)?;
                (dir, Some(before))
            }
            Some(m) => return Err(own(&m)),
            None if draft.name.trim().is_empty() => return Err("A macro needs a name.".into()),
            None => (root.join(plain_name(draft.name)), None),
        };
        let mut v: Map<String, Value> = match &before {
            Some(b) => serde_json::from_str(&b.json).map_err(|e| format!("{MACRO_FILE}: {e}"))?,
            None => Map::new(),
        };
        v.insert("by".into(), "ai".into());
        v.insert("script".into(), SCRIPT.into());
        if let Some(about) = draft.about {
            v.insert("about".into(), about.trim().into());
        }
        if let Some(needs) = &draft.needs {
            v.insert("needs".into(), json!(needs));
        }
        if let Some(limit) = draft.limit_min {
            v.insert("limit_min".into(), limit.into());
        }
        match &draft.options {
            Some(Value::Array(none)) if none.is_empty() => drop(v.remove("options")),
            Some(o) => drop(v.insert("options".into(), o.clone())),
            None => {}
        }
        let json = format!("{:#}\n", Value::Object(v));
        let after = Version { json, script: draft.script.into() };
        if before.is_none() {
            std::fs::create_dir_all(root).map_err(|e| format!("cannot make the macros folder: {e}"))?;
            // fails for anything that is there, also a link
            std::fs::create_dir(&dir).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => "A folder with this name is there. Choose another name.".into(),
                _ => format!("cannot make the macro's folder: {e}"),
            })?;
        }
        if let Err(e) = add_new(&dir, &draft.files).and_then(|()| put(&dir, &after)) {
            // no half of a new one stays
            if before.is_none() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(e);
        }
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(Saved { name, before, after })
    }

    /// The folder of an AI's macro that is still as `saved` left it.
    fn unchanged(&self, saved: &Saved) -> Result<PathBuf, String> {
        let gone = "The macro changed since. It stays as it is.";
        // it was kept with the chat: a name and not a path
        let plain = Path::new(&saved.name).file_name().is_some_and(|n| n == saved.name.as_str());
        if !plain {
            return Err(gone.into());
        }
        let dir = self.root()?.join(&saved.name);
        made_by_ai(&dir).map_err(|_| gone)?;
        (version(&dir)? == saved.after).then_some(dir).ok_or_else(|| gone.into())
    }

    pub(crate) fn undoable(&self, saved: &Saved) -> bool {
        saved.before.is_some() && self.unchanged(saved).is_ok()
    }

    /// Gives a macro what it had before `saved`.
    pub(crate) fn undo(&self, saved: &Saved) -> Result<(), String> {
        let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        let before = saved.before.as_ref().ok_or("The macro was new.")?;
        put(&self.unchanged(saved)?, before)
    }
}

fn own(m: &MacroDef) -> String {
    format!("{} is the player's own macro. Save yours under another name.", m.name)
}

/// Puts files there that are new. One that is there already with the same content is fine.
fn add_new(dir: &Path, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    for (name, bytes) in files {
        let path = dir.join(name);
        if path.symlink_metadata().is_ok() {
            let same =
                path.symlink_metadata().is_ok_and(|m| m.is_file()) && std::fs::read(&path).is_ok_and(|b| b == *bytes);
            if same {
                continue;
            }
            return Err(format!("The macro has a file {name} already. Choose another name."));
        }
        replace(dir, name, bytes).map_err(|e| format!("{e:#}"))?;
    }
    Ok(())
}

fn readable(name: &str) -> bool {
    name.ends_with(".py") || name == "README.md" || name == MACRO_FILE
}

/// The names of the files in `dir`, without links and what is hidden.
fn files(dir: &Path, under: &str, depth: usize, names: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
    // its own files before those in folders, and what the script kept last
    entries.sort_by_key(|e| (e.file_type().is_ok_and(|t| t.is_dir()), e.file_name() == DATA, e.file_name()));
    for entry in entries {
        let (Ok(kind), name) = (entry.file_type(), entry.file_name()) else { continue };
        let Some(name) = name.to_str().filter(|n| !n.starts_with('.') && *n != "__pycache__") else { continue };
        if names.len() >= NAMED {
            return;
        }
        if kind.is_file() {
            names.push(format!("{under}{name}"));
        } else if kind.is_dir() && depth < 3 {
            files(&entry.path(), &format!("{under}{name}/"), depth + 1, names);
        }
    }
}

/// The text of a real file, not of what a link leads to.
fn text_of(path: &Path) -> Result<String, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(format!("{name} is not a file."));
    }
    let mut bytes = Vec::new();
    let read = File::open(path).and_then(|f| f.take(LONGEST as u64 + 1).read_to_end(&mut bytes));
    read.map_err(|e| format!("{name}: {e}"))?;
    if bytes.len() > LONGEST {
        return Err(format!("{name} is longer than 64 KB."));
    }
    String::from_utf8(bytes).map_err(|_| format!("{name} is not text."))
}

fn version(dir: &Path) -> Result<Version, String> {
    Ok(Version { json: text_of(&dir.join(MACRO_FILE))?, script: text_of(&dir.join(SCRIPT))? })
}

/// Writes both files. Each takes the place of the old one whole, and a link's place without following it.
fn put(dir: &Path, v: &Version) -> Result<(), String> {
    // a folder is a macro once it has its macro.json, so that comes last
    [(SCRIPT, &v.script), (MACRO_FILE, &v.json)]
        .into_iter()
        .try_for_each(|(name, text)| replace(dir, name, text.as_bytes()).map_err(|e| format!("{e:#}")))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("psconnector-keep-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("macros")).unwrap();
        root
    }

    fn draft<'a>(name: &'a str, script: &'a str) -> Draft<'a> {
        Draft { name, about: None, script, needs: None, limit_min: None, options: None, files: Vec::new() }
    }

    /// Every file under a folder with what is in it, and where links lead.
    fn all_of(dir: &Path) -> Vec<(PathBuf, String)> {
        let mut all = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let (path, kind) = (e.path(), e.file_type().unwrap());
            if kind.is_symlink() {
                all.push((path.clone(), format!("-> {}", std::fs::read_link(&path).unwrap().display())));
            } else if kind.is_dir() {
                all.push((path.clone(), "folder".into()));
                all.extend(all_of(&path));
            } else {
                all.push((path.clone(), std::fs::read_to_string(&path).unwrap()));
            }
        }
        all.sort();
        all
    }

    #[test]
    fn a_macro_is_saved_changed_and_given_back() {
        let root = folder("saved");
        let kept = Kept::at(&root.join("macros"));
        let new = Draft {
            about: Some("Carves"),
            needs: Some(vec!["text".into()]),
            limit_min: Some(30),
            options: Some(json!([{"key": "rows", "min": 1, "max": 9}])),
            ..draft("Carving: row 1", "print(1)")
        };
        let first = kept.save(&new).unwrap();
        assert_eq!((first.name.as_str(), first.before.is_none()), ("Carving row 1", true));
        assert!(!kept.undoable(&first));
        let m = super::super::read_macro(&root.join("macros/Carving row 1")).unwrap();
        assert!(m.by_ai && m.script.is_some() && m.plan.limit_min == 30);
        assert!(m.options.len() == 1 && m.plan.values["rows"] == 1);
        assert_eq!(
            kept.list()[0],
            json!({"name": "Carving row 1", "kind": "script in Pocketbox", "yours": true, "about": "Carves",
                "options": [{"key": "rows", "min": 1, "max": 9}]})
        );

        assert!(!kept.read("Carving row 1", None).unwrap().contains("env"));

        // what is not given stays, also what the player put there
        let path = root.join("macros/Carving row 1/macro.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v["env"] = json!({"GOAL": "secret"});
        v["name"] = "Shown".into();
        std::fs::write(&path, v.to_string()).unwrap();
        let second = kept.save(&draft("shown", "print(2)")).unwrap();
        assert_eq!(second.name, "Carving row 1");
        let seen = kept.read("Shown", None).unwrap();
        assert!(seen.contains("GOAL") && seen.contains("\"text\"") && !seen.contains("secret"), "{seen}");
        assert_eq!(kept.read("Shown", Some("main.py")).unwrap(), "print(2)");
        assert!(kept.undoable(&second));
        kept.undo(&second).unwrap();
        assert_eq!(kept.read("Shown", Some("main.py")).unwrap(), "print(1)");
        assert!(kept.undo(&second).is_err());

        // one the player changed since stays as it is
        let third = kept.save(&draft("Shown", "print(3)")).unwrap();
        std::fs::write(root.join("macros/Carving row 1/main.py"), "print('mine')").unwrap();
        assert!(!kept.undoable(&third) && kept.undo(&third).is_err());
        assert_eq!(kept.read("Shown", Some("main.py")).unwrap(), "print('mine')");
        assert!(!all_of(&root).iter().any(|(p, _)| p.to_string_lossy().ends_with(".new")));
        for bad in [draft("x", " "), draft("", "a"), draft("x", &"a".repeat(LONGEST + 1))] {
            assert!(kept.save(&bad).is_err());
        }
        assert!(kept.save(&Draft { needs: Some(vec!["curl".into()]), ..draft("x", "a") }).is_err());
        assert!(!root.join("macros/x").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_link_and_the_players_own_macro_survive_every_attempt() {
        let root = folder("own");
        let macros = root.join("macros");
        let write = |file: &str, text: &str| {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let ais = r#"{"script":"main.py","by":"ai"}"#;
        write("macros/farm/macro.json", r#"{"name":"My farm","cmd":"python3 farm.py","env":{"KEY":"secret"}}"#);
        write("macros/farm/farm.py", "farm");
        write("macros/farm/notes.txt", "private");
        write("macros/plain/file.txt", "no macro");
        write("macros/mine/macro.json", r#"{"script":"main.py"}"#);
        write("macros/mine/main.py", "mine");
        // elsewhere, and said to be an AI's: reached by a link or added from the bar
        write("repo/macro.json", ais);
        write("repo/main.py", "repo");
        write("added/macro.json", ais);
        write("added/main.py", "added");
        symlink(root.join("repo"), macros.join("linked")).unwrap();
        // a real folder whose files are links
        write("target.json", ais);
        write("target.py", "target");
        std::fs::create_dir(macros.join("hollow")).unwrap();
        symlink(root.join("target.json"), macros.join("hollow/macro.json")).unwrap();
        symlink(root.join("target.py"), macros.join("hollow/main.py")).unwrap();
        write("macros/half/macro.json", ais);
        symlink(root.join("target.py"), macros.join("half/main.py")).unwrap();
        symlink(root.join("nowhere"), macros.join("dangling")).unwrap();

        let kept = Kept { added: vec![root.join("added")], ..Kept::at(&macros) };
        let before = all_of(&root);
        for name in [
            "My farm", "MY FARM", "farm", "plain", "mine", "linked", "repo", "added", "hollow", "half", "dangling",
            "../repo", "/linked", "./farm",
        ] {
            let did = kept.save(&draft(name, "changed"));
            // a name that is a path becomes a plain one, which may be free
            if let Ok(s) = &did {
                assert!(["repo"].contains(&s.name.as_str()) && s.before.is_none(), "{name}: {s:?}");
                std::fs::remove_dir_all(macros.join(&s.name)).unwrap();
            }
            let v = |script: &str| Version { json: ais.into(), script: script.into() };
            for script in ["farm", "mine", "repo", "added", "target"] {
                let saved = Saved { name: name.into(), before: Some(v("changed")), after: v(script) };
                assert!(!kept.undoable(&saved) && kept.undo(&saved).is_err(), "{name}");
            }
            assert_eq!(all_of(&root), before, "{name}");
        }
        assert!(kept.list().as_array().unwrap().iter().filter(|m| m["name"] != "half").all(|m| m["yours"] == false));

        // reading: how it works, and nothing else
        let seen = kept.read("My farm", None).unwrap();
        assert!(seen.contains("python3 farm.py") && !seen.contains("secret"), "{seen}");
        assert_eq!(kept.read("My farm", Some("farm.py")).unwrap(), "farm");
        for file in ["notes.txt", "../mine/main.py", "/etc/passwd", "../../target.py", "gone.py"] {
            assert!(kept.read("My farm", Some(file)).is_err(), "{file}");
        }
        assert!(kept.read("half", Some("main.py")).is_err() && kept.read("hollow", None).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_guide_has_what_a_script_can_call() {
        let guide = guide();
        for word in ["\"script\"", "text-kor", "def find(", "def ocr(", "def should_stop("] {
            assert!(guide.contains(word), "{word}");
        }
        assert!(!guide.contains("def _alike"));
    }
}

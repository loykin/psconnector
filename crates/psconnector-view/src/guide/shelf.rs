//! What is kept with one game on the notes disk: its notes, their pins and draft, and its chat. A game is one
//! conversation, whichever AI answers. The disk is read once into memory and every change is written behind
//! it, so nothing here waits for a guest except [`Shelf::wait`] and [`flush`].

use crate::macros::keep::Saved as SavedMacro;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use super::docs::{doc_name, plain_name};
use crate::agent::Stop;
use crate::agent::card::Card;
use crate::agent::notes::{Change, Disk, Saved};

/// Changes this close together are written at once (typing a draft)
const QUIET: Duration = Duration::from_millis(700);
/// but none waits longer than this.
const AT_MOST: Duration = Duration::from_secs(4);
/// The guest's file names take 255 bytes.
const NAME_BYTES: usize = 240;
/// Questions kept in a chat
const TURNS_KEPT: usize = 200;
/// Of these the notes as they were before an AI changed them are kept, to undo it
const TURNS_UNDONE: usize = 10;

const NOTEBOOK: &str = "notebook.json";
const CHAT: &str = "chat.json";
/// The chats before it, each by the number of its first question
const CHATS: &str = "chats/";
/// A chat this version cannot read, kept beside the new one
const CHAT_ASIDE: &str = "chat-unread.json";
/// There once the notes from before the disk are on it
const IMPORTED: &str = "imported";

/// The game's conversation.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Talk {
    pub(crate) turns: Vec<Said>,
    /// The number of the next question
    next: u64,
    /// Where each AI is in it, by its name
    threads: BTreeMap<String, Thread>,
    /// The AIs whose session from before was taken over; not again after a new chat
    adopted: BTreeSet<String>,
    /// When it was last asked something, in Unix seconds; 0 for one from before this was kept
    at: u64,
    /// The one chat before this that earlier versions kept, read to be put with the others
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<Box<Talk>>,
}

/// One of the game's chats, for the player to choose from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    /// None is the chat now
    pub(crate) id: Option<u64>,
    /// Its first question
    pub(crate) title: String,
    pub(crate) questions: usize,
    /// Unix seconds, 0 when not known
    pub(crate) at: u64,
}

/// An AI's own session, and the last question it knows of (none: it has not been told what others said).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Thread {
    id: String,
    seen: Option<u64>,
    /// The sign-in it was started with; another account does not go on with it
    #[serde(default)]
    account: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Said {
    pub(crate) n: u64,
    pub(crate) question: String,
    /// The AI asked
    pub(crate) by: String,
    #[serde(default)]
    pub(crate) did: Vec<Did>,
    #[serde(default)]
    changed: Vec<Changed>,
    /// The app's settings changed for it, to give them back
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) settings: Vec<crate::options::Change>,
    /// The macros saved for it, as they were before and after
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) macros: Vec<SavedMacro>,
    pub(crate) reply: Reply,
}

/// A note the player had, as it was before and after an AI changed it for one question.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Changed {
    name: String,
    before: String,
    after: String,
}

/// An answer that came, and where the AI is with it.
pub(crate) struct Answered {
    pub(crate) session: String,
    /// The sign-in it was given with
    pub(crate) account: String,
    pub(crate) text: String,
}

/// What an AI did on the way to its answer. Notes are named, so the chat shows them as they are now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Did {
    Screen,
    /// Used the controller
    Played,
    Read(String),
    Wrote(String),
    /// Looked at how a macro works
    ReadMacro(String),
    SavedMacro(String),
    /// Recorded the screen and what was pressed
    Watched,
    /// For macros
    Installed(String),
    /// Tried a macro against a recording, and whether it did the same
    Tested(String, bool),
    /// Started a macro, which the player approved
    Ran(String),
    StoppedMacro(String),
    /// With the player's approval
    DeletedMacro(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Reply {
    Working,
    Done(String),
    Failed(String),
    /// By the player
    Stopped,
}

impl Talk {
    /// The session of `ai` to go on with, and what was said to other AIs since it last answered.
    pub(crate) fn thread(&self, ai: &str, account: &str) -> (Option<String>, Vec<Said>) {
        let thread = self.threads.get(ai).filter(|t| t.account == account);
        let missed = |t: &&Said| {
            matches!(t.reply, Reply::Done(_)) && thread.and_then(|own| own.seen).is_none_or(|seen| t.n > seen)
        };
        (thread.map(|t| t.id.clone()), self.turns.iter().filter(missed).cloned().collect())
    }

    /// Its answers call a note by its new name. False when none names it.
    fn note_renamed(&mut self, from: &str, to: &str) -> bool {
        let mut any = false;
        for t in &mut self.turns {
            let did = t.did.iter_mut().filter_map(|d| match d {
                Did::Read(name) | Did::Wrote(name) => Some(name),
                _ => None,
            });
            for name in did.chain(t.changed.iter_mut().map(|c| &mut c.name)).filter(|n| *n == from) {
                to.clone_into(name);
                any = true;
            }
        }
        any
    }

    fn turn(&mut self, n: u64) -> Option<&mut Said> {
        self.turns.iter_mut().find(|t| t.n == n)
    }
}

struct File {
    text: String,
    modified: SystemTime,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum State {
    Opening,
    Ready,
    Failed(String),
}

struct Inner {
    state: State,
    files: BTreeMap<String, File>,
    notebook: Option<Vec<u8>>,
    talk: Talk,
    earlier: BTreeMap<u64, Talk>,
    aside: Option<Vec<u8>>,
    /// Ends the answer under way
    stop: Stop,
    /// What the AI says it is doing for the answer under way; not kept
    saying: String,
    /// What it waits for the player to approve; not kept
    card: Option<Arc<Card>>,
    /// Files not on the disk as they are here
    dirty: BTreeSet<String>,
    wipe: bool,
    writing: bool,
    /// Why the last write did not work; the changes are still here
    error: Option<String>,
    changed: Instant,
    revision: u64,
}

pub(crate) struct Shelf {
    game: String,
    /// None only in tests: kept in memory
    disk: Option<Disk>,
    /// The game's folder of notes from before the disk; read once, never changed
    before: Option<PathBuf>,
    inner: Mutex<Inner>,
    turned: Condvar,
    /// Held over a change made of a read and a write
    pub(super) edit: Mutex<()>,
}

type Shelves = Mutex<HashMap<(Disk, String), Arc<Shelf>>>;

fn shelves() -> &'static Shelves {
    static ALL: OnceLock<Shelves> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

impl Shelf {
    /// The game's shelf, the same one for everyone who asks. The first to ask starts reading it.
    pub(crate) fn open(disk: Disk, game: &str, before: &Path) -> Arc<Self> {
        let mut all = shelves().lock().unwrap_or_else(|e| e.into_inner());
        let shelf = all.entry((disk.clone(), game.to_owned())).or_insert_with(|| {
            let shelf = Arc::new(Self::new(game, Some(disk), Some(before.to_owned()), State::Opening));
            shelf.clone().load();
            shelf
        });
        shelf.clone()
    }

    #[cfg(test)]
    pub(crate) fn in_memory(game: &str) -> Arc<Self> {
        Arc::new(Self::new(game, None, None, State::Ready))
    }

    fn new(game: &str, disk: Option<Disk>, before: Option<PathBuf>, state: State) -> Self {
        let inner = Inner {
            state,
            files: BTreeMap::new(),
            notebook: None,
            talk: Talk::default(),
            earlier: BTreeMap::new(),
            aside: None,
            stop: Stop::default(),
            saying: String::new(),
            card: None,
            dirty: BTreeSet::new(),
            wipe: false,
            writing: false,
            error: None,
            changed: Instant::now(),
            revision: 0,
        };
        Self { game: game.into(), disk, before, inner: Mutex::new(inner), turned: Condvar::new(), edit: Mutex::new(()) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn game(&self) -> &str {
        &self.game
    }

    pub(crate) fn state(&self) -> State {
        self.lock().state.clone()
    }

    /// Goes up with every change.
    pub(crate) fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// Why changes are not on the disk yet, when writing them did not work.
    pub(crate) fn unsaved(&self) -> Option<String> {
        self.lock().error.clone()
    }

    /// Reads the disk again after it did not open, or writes again what it did not take.
    pub(crate) fn retry(self: &Arc<Self>) {
        let mut i = self.lock();
        if matches!(i.state, State::Failed(_)) {
            i.state = State::Opening;
            drop(i);
            self.clone().load();
        } else {
            self.kick(&mut i);
        }
    }

    /// Blocks until the notes are read. Not for the window's thread.
    pub(crate) fn wait(&self) -> Result<(), String> {
        let i = self.lock();
        let opening = |i: &mut Inner| i.state == State::Opening;
        let (i, _) = self.turned.wait_timeout_while(i, Duration::from_secs(30), opening).unwrap();
        i.ready()
    }

    fn load(self: Arc<Self>) {
        std::thread::spawn(move || {
            let read = match &self.disk {
                Some(disk) => disk.load(&self.game),
                None => Ok(Vec::new()),
            };
            let before = self.before.as_deref().map(notes_before);
            let mut i = self.lock();
            match read {
                Ok(saved) => {
                    // a game forgotten while it was read has nothing
                    if !i.wipe {
                        i.fill(saved, before.unwrap_or_default());
                    }
                    i.state = State::Ready;
                    if !i.dirty.is_empty() || i.wipe {
                        self.kick(&mut i);
                    }
                }
                Err(e) => {
                    log::warn!("cannot read the notes of {}: {e:#}", self.game);
                    i.state = State::Failed("Close any other PsConnector window and try again.".into());
                }
            }
            i.revision += 1;
            self.turned.notify_all();
        });
    }

    /// Changes something and has `path` written; the change is refused while the notes are not read.
    fn change<T>(
        self: &Arc<Self>,
        paths: impl IntoIterator<Item = String>,
        change: impl FnOnce(&mut Inner) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut i = self.lock();
        i.ready()?;
        let done = change(&mut i)?;
        i.dirty.extend(paths);
        i.changed = Instant::now();
        i.revision += 1;
        self.kick(&mut i);
        Ok(done)
    }

    fn kick(self: &Arc<Self>, i: &mut Inner) {
        if self.disk.is_none() {
            i.dirty.clear();
            i.wipe = false;
        } else if !i.writing && (i.wipe || !i.dirty.is_empty()) {
            i.writing = true;
            let shelf = self.clone();
            std::thread::spawn(move || shelf.write_behind());
        }
    }

    fn write_behind(self: Arc<Self>) {
        let disk = self.disk.clone().expect("only a shelf with a disk is written");
        let mut i = self.lock();
        loop {
            let start = Instant::now();
            while !hurry() && start.elapsed() < AT_MOST {
                let quiet = i.changed.elapsed();
                if quiet >= QUIET {
                    break;
                }
                i = self.turned.wait_timeout(i, QUIET - quiet).unwrap().0;
            }
            let (dirty, wipe) = (std::mem::take(&mut i.dirty), std::mem::take(&mut i.wipe));
            let changes = i.changes(&dirty, wipe);
            drop(i);
            let result = disk.save(&self.game, &changes);
            i = self.lock();
            i.revision += 1;
            match result {
                Ok(()) => i.error = None,
                Err(e) => {
                    log::warn!("cannot save the notes of {}: {e:#}", self.game);
                    i.dirty.extend(dirty);
                    i.wipe |= wipe;
                    i.error = Some("The last changes are not saved yet: the notes disk did not take them.".into());
                }
            }
            if i.error.is_some() || (i.dirty.is_empty() && !i.wipe) {
                i.writing = false;
                self.turned.notify_all();
                return;
            }
        }
    }

    // ---- notes, for `Docs`

    pub(super) fn list(&self) -> Vec<String> {
        let mut names: Vec<String> = self.lock().files.keys().cloned().collect();
        names.sort_by_key(|n| n.to_lowercase());
        names
    }

    pub(super) fn read(&self, name: &str) -> Result<String, String> {
        let i = self.lock();
        i.ready()?;
        let key = i.key(name).ok_or_else(|| format!("there is no note called {name}"))?;
        Ok(i.files[&key].text.clone())
    }

    pub(super) fn modified(&self, name: &str) -> Option<SystemTime> {
        let i = self.lock();
        Some(i.files[&i.key(name)?].modified)
    }

    pub(super) fn write(self: &Arc<Self>, name: &str, text: &str) -> Result<(), String> {
        let name = self.lock().key(name).unwrap_or_else(|| name.to_owned());
        fits(&name)?;
        self.change([path_of(&name)], |i| {
            i.files.insert(name, File { text: text.into(), modified: SystemTime::now() });
            Ok(())
        })
    }

    pub(super) fn rename(self: &Arc<Self>, from: &str, to: &str) -> Result<(), String> {
        fits(to)?;
        let from = self.lock().key(from).ok_or_else(|| format!("there is no note called {from}"))?;
        self.change([path_of(&from), path_of(to), CHAT.into()], |i| {
            if i.key(to).is_some_and(|k| k != from) {
                return Err(format!("there is a document called {to} already"));
            }
            let file = i.files.remove(&from).expect("just found");
            i.files.insert(to.into(), file);
            i.talk.note_renamed(&from, to);
            for (id, talk) in &mut i.earlier {
                if talk.note_renamed(&from, to) {
                    i.dirty.insert(chat_path(*id));
                }
            }
            Ok(())
        })
    }

    pub(super) fn remove(self: &Arc<Self>, name: &str) -> Result<(), String> {
        let name = self.lock().key(name).ok_or_else(|| format!("there is no note called {name}"))?;
        self.change([path_of(&name)], |i| {
            i.files.remove(&name);
            Ok(())
        })
    }

    pub(super) fn notebook(&self) -> Result<Option<Vec<u8>>, String> {
        let i = self.lock();
        i.ready()?;
        Ok(i.notebook.clone())
    }

    pub(super) fn store_notebook(self: &Arc<Self>, state: Vec<u8>) -> Result<(), String> {
        self.change([NOTEBOOK.into()], |i| {
            i.notebook = Some(state);
            Ok(())
        })
    }

    /// Takes the game off the disk. Its notes go to the system's trash first, as a folder of files.
    pub(crate) fn forget(self: Arc<Self>) {
        std::thread::spawn(move || {
            if let Err(e) = self.wait().and_then(|()| self.trash()) {
                log::warn!("the notes of {} stay on the disk: {e}", self.game);
                return;
            }
            let mut i = self.lock();
            i.stop.now();
            i.empty();
            i.wipe = true;
            // so what a folder still there holds does not come back
            i.dirty = BTreeSet::from([IMPORTED.into()]);
            i.revision += 1;
            self.kick(&mut i);
        });
    }

    fn trash(&self) -> Result<(), String> {
        let folder = std::env::temp_dir().join(format!("psconnector-{}", std::process::id())).join(&self.game);
        let notes: Vec<(String, String)> =
            self.lock().files.iter().map(|(name, f)| (name.clone(), f.text.clone())).collect();
        if notes.is_empty() {
            return Ok(());
        }
        let write = || {
            std::fs::create_dir_all(&folder)?;
            for (name, text) in &notes {
                std::fs::write(folder.join(format!("{name}.md")), text)?;
            }
            crate::platform::files::delete(&folder)
        };
        write().map_err(|e| e.to_string())
    }

    // ---- the chat

    pub(crate) fn talk(&self) -> Talk {
        self.lock().talk.clone()
    }

    /// Adds a question for `ai`; its number, and what stops its answer.
    pub(crate) fn ask(self: &Arc<Self>, ai: &str, question: &str) -> Result<(u64, Stop), String> {
        self.change([CHAT.into()], |i| {
            let t = &mut i.talk;
            let n = t.next;
            t.next += 1;
            t.at = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
            t.turns.push(Said {
                n,
                question: question.into(),
                by: ai.into(),
                did: Vec::new(),
                changed: Vec::new(),
                settings: Vec::new(),
                macros: Vec::new(),
                reply: Reply::Working,
            });
            let over = t.turns.len().saturating_sub(TURNS_KEPT);
            t.turns.drain(..over);
            let old = t.turns.len().saturating_sub(TURNS_UNDONE);
            t.turns[..old].iter_mut().for_each(|t| {
                t.changed.clear();
                t.macros.clear();
            });
            i.stop = Stop::default();
            i.saying.clear();
            Ok((n, i.stop.clone()))
        })
    }

    /// Asks the last question again, of `ai`; its number and words, and what stops its answer.
    pub(crate) fn ask_again(self: &Arc<Self>, ai: &str) -> Result<(u64, String, Stop), String> {
        self.change([CHAT.into()], |i| {
            let t = i.talk.turns.last_mut().filter(|t| matches!(t.reply, Reply::Failed(_) | Reply::Stopped));
            let t = t.ok_or("nothing to ask again")?;
            t.by = ai.into();
            t.did.clear();
            t.reply = Reply::Working;
            let (n, question) = (t.n, t.question.clone());
            i.stop = Stop::default();
            i.saying.clear();
            Ok((n, question, i.stop.clone()))
        })
    }

    pub(crate) fn did(self: &Arc<Self>, n: u64, did: Did) {
        let _ = self.change([CHAT.into()], |i| {
            if let Some(t) = i.talk.turn(n)
                && !t.did.contains(&did)
            {
                t.did.push(did);
            }
            Ok(())
        });
    }

    /// An AI changed a note for question `n`.
    pub(crate) fn changed(self: &Arc<Self>, n: u64, name: &str, before: &str, after: &str) {
        let _ = self.change([CHAT.into()], |i| {
            let name = i.key(name).unwrap_or_else(|| name.into());
            let Some(t) = i.talk.turn(n) else { return Ok(()) };
            match t.changed.iter_mut().find(|c| c.name == name) {
                // the next step of the same change
                Some(c) if c.after == before => after.clone_into(&mut c.after),
                // the player wrote in between: only what came since can be undone without losing that
                Some(c) => *c = Changed { name, before: before.into(), after: after.into() },
                None => t.changed.push(Changed { name, before: before.into(), after: after.into() }),
            }
            Ok(())
        });
    }

    /// An AI changed settings for question `n`.
    pub(crate) fn settings_changed(self: &Arc<Self>, n: u64, changes: &[crate::options::Change]) {
        let _ = self.change([CHAT.into()], |i| {
            let Some(t) = i.talk.turn(n) else { return Ok(()) };
            for new in changes {
                match t.settings.iter_mut().find(|c| c.name == new.name) {
                    Some(c) => c.after = new.after.clone(),
                    None => t.settings.push(new.clone()),
                }
            }
            t.settings.retain(|c| c.before != c.after);
            Ok(())
        });
    }

    /// An AI saved a macro for question `n`.
    pub(crate) fn macro_saved(self: &Arc<Self>, n: u64, new: SavedMacro) {
        let _ = self.change([CHAT.into()], |i| {
            let Some(t) = i.talk.turn(n) else { return Ok(()) };
            match t.macros.iter_mut().find(|m| m.name == new.name) {
                // the next step of the same change
                Some(m) if new.before.as_ref() == Some(&m.after) => m.after = new.after,
                Some(m) => *m = new,
                None => t.macros.push(new),
            }
            Ok(())
        });
    }

    /// The macro `name` is what it was before question `n`.
    pub(crate) fn macro_undone(self: &Arc<Self>, n: u64, name: &str) {
        let _ = self.change([CHAT.into()], |i| {
            if let Some(t) = i.talk.turn(n) {
                t.macros.retain(|m| m.name != name);
            }
            Ok(())
        });
    }

    /// The settings of question `n` have what they had before it.
    pub(crate) fn settings_undone(self: &Arc<Self>, n: u64) {
        let _ = self.change([CHAT.into()], |i| {
            if let Some(t) = i.talk.turn(n) {
                t.settings.clear();
            }
            Ok(())
        });
    }

    /// The notes changed for question `n` that are still as the AI left them.
    pub(crate) fn undoable(&self, n: u64) -> Vec<String> {
        let i = self.lock();
        let turn = i.talk.turns.iter().find(|t| t.n == n);
        let as_left = |c: &&Changed| i.files.get(&c.name).is_some_and(|f| f.text == c.after);
        turn.into_iter().flat_map(|t| &t.changed).filter(as_left).map(|c| c.name.clone()).collect()
    }

    /// Gives a note the text it had before question `n`.
    pub(crate) fn undo(self: &Arc<Self>, n: u64, name: &str) -> Result<(), String> {
        let _edit = self.edit.lock().unwrap_or_else(|e| e.into_inner());
        self.change([CHAT.into(), path_of(name)], |i| {
            let gone = "The note changed since. It stays as it is.";
            let t = i.talk.turns.iter_mut().find(|t| t.n == n).ok_or(gone)?;
            let at = t.changed.iter().position(|c| c.name == name).ok_or(gone)?;
            let file = i.files.get_mut(name).filter(|f| f.text == t.changed[at].after).ok_or(gone)?;
            *file = File { text: t.changed.remove(at).before, modified: SystemTime::now() };
            Ok(())
        })
    }

    /// What the AI says it is doing for the answer that `stop` ends.
    pub(crate) fn says(self: &Arc<Self>, stop: &Stop, now: &str) {
        let _ = self.change([], |i| {
            // a late word of an answer that was stopped has no place in the next one
            if !stop.is_set() {
                now.clone_into(&mut i.saying);
            }
            Ok(())
        });
    }

    /// Puts a card before the player for question `n`. False when nobody waits for its answer any more.
    pub(crate) fn put_card(self: &Arc<Self>, n: u64, card: &Arc<Card>) -> bool {
        let put = self.change([], |i| {
            let waits = i.talk.turn(n).is_some_and(|t| t.reply == Reply::Working);
            if waits {
                i.card = Some(card.clone());
            }
            Ok(waits)
        });
        put.unwrap_or(false)
    }

    /// Takes this card away, and no other.
    pub(crate) fn take_card(self: &Arc<Self>, card: &Arc<Card>) {
        let _ = self.change([], |i| {
            i.card.take_if(|c| Arc::ptr_eq(c, card));
            Ok(())
        });
    }

    pub(crate) fn card(&self) -> Option<Arc<Card>> {
        self.lock().card.clone()
    }

    pub(crate) fn saying(&self) -> String {
        self.lock().saying.clone()
    }

    /// The answer of `ai` to question `n` with its session and account, or why there is none. An answer to a chat that was
    /// started anew since, or that was stopped, is dropped.
    pub(crate) fn answered(self: &Arc<Self>, n: u64, ai: &str, stop: &Stop, answer: Result<Answered, String>) {
        let _ = self.change([CHAT.into()], |i| {
            // the same question may be asked again already
            if stop.is_set() {
                return Ok(());
            }
            let Some(t) = i.talk.turn(n) else { return Ok(()) };
            match answer {
                Ok(Answered { session: id, account, text }) => {
                    t.reply = Reply::Done(text);
                    i.talk.threads.insert(ai.into(), Thread { id, seen: Some(n), account });
                }
                Err(e) => t.reply = Reply::Failed(e),
            }
            Ok(())
        });
    }

    /// Ends the answer under way. The question can be asked again at once.
    pub(crate) fn stop(self: &Arc<Self>) {
        let _ = self.change([CHAT.into()], |i| {
            i.stop.now();
            i.card = None;
            for t in i.talk.turns.iter_mut().filter(|t| t.reply == Reply::Working) {
                t.reply = Reply::Stopped;
            }
            Ok(())
        });
    }

    /// Starts over: no AI goes on with its session. The chat until now is kept with the others.
    pub(crate) fn new_chat(self: &Arc<Self>) {
        if !self.lock().talk.turns.is_empty() {
            self.stop();
            self.turn_to(|_| Some(Talk::default()));
        }
    }

    /// Goes on with an earlier chat; the one until now is kept with the others.
    pub(crate) fn open_chat(self: &Arc<Self>, id: u64) {
        if self.lock().earlier.contains_key(&id) {
            self.stop();
            self.turn_to(|i| {
                i.dirty.insert(chat_path(id));
                i.earlier.remove(&id)
            });
        }
    }

    /// Takes a chat away for good: an earlier one, or without `id` the one now.
    pub(crate) fn delete_chat(self: &Arc<Self>, id: Option<u64>) {
        let Some(id) = id else {
            self.stop();
            self.turn_to(|i| {
                i.talk.turns.clear();
                Some(Talk::default())
            });
            return;
        };
        let _ = self.change([chat_path(id)], |i| {
            i.earlier.remove(&id);
            Ok(())
        });
    }

    /// The game's chats: the one now if it has anything, then the earlier ones, the latest first.
    pub(crate) fn chats(&self) -> Vec<Listed> {
        let i = self.lock();
        let listed = |id, t: &Talk| {
            let title = t.turns.first().map(|s| s.question.split_whitespace().collect::<Vec<_>>().join(" "));
            Listed { id, title: title.unwrap_or_default(), questions: t.turns.len(), at: t.at }
        };
        let mut earlier: Vec<_> = i.earlier.iter().map(|(id, t)| listed(Some(*id), t)).collect();
        earlier.sort_by_key(|c| std::cmp::Reverse((c.at, c.id)));
        let now = (!i.talk.turns.is_empty()).then(|| listed(None, &i.talk));
        now.into_iter().chain(earlier).collect()
    }

    fn turn_to(self: &Arc<Self>, talk: impl FnOnce(&mut Inner) -> Option<Talk>) {
        let _ = self.change([CHAT.into()], |i| {
            let Some(mut new) = talk(i) else { return Ok(()) };
            // a number is one question's in all of them: a late answer finds no other
            new.next = new.next.max(i.talk.next);
            new.adopted.extend(i.talk.adopted.iter().cloned());
            let old = std::mem::replace(&mut i.talk, new);
            i.put_away(old);
            Ok(())
        });
    }

    /// Takes over the session and answers that `ai` kept by itself before chats belonged to the game.
    pub(crate) fn adopt(self: &Arc<Self>, ai: &str, id: String, turns: Vec<(String, String)>) {
        let _ = self.change([CHAT.into()], |i| {
            let t = &mut i.talk;
            if !t.adopted.insert(ai.into()) || t.threads.contains_key(ai) {
                return Ok(());
            }
            // beside what others answered already, its own turns would be out of order: it has only its session
            let turns = if t.turns.is_empty() { turns } else { Vec::new() };
            for (question, answer) in turns {
                let (n, reply) = (t.next, Reply::Done(answer));
                t.next += 1;
                t.turns.push(Said {
                    n,
                    question,
                    by: ai.into(),
                    did: Vec::new(),
                    changed: Vec::new(),
                    settings: Vec::new(),
                    macros: Vec::new(),
                    reply,
                });
            }
            let seen = if t.turns.iter().all(|t| t.by == ai) { t.turns.last().map(|t| t.n) } else { None };
            t.threads.insert(ai.into(), Thread { id, seen, account: String::new() });
            Ok(())
        });
    }
}

impl Inner {
    fn ready(&self) -> Result<(), String> {
        match &self.state {
            State::Ready => Ok(()),
            State::Opening => Err("the notes are still opening".into()),
            State::Failed(e) => Err(format!("cannot open the notes: {e}")),
        }
    }

    /// The note called `name`, in whatever case: as the files of a Mac or Windows folder are found.
    fn key(&self, name: &str) -> Option<String> {
        if self.files.contains_key(name) {
            return Some(name.into());
        }
        self.files.keys().find(|k| k.eq_ignore_ascii_case(name)).cloned()
    }

    fn free(&self, base: &str) -> String {
        let mut name = base.to_owned();
        let mut n = 2;
        while self.key(&name).is_some() {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }

    fn empty(&mut self) {
        self.files.clear();
        self.notebook = None;
        self.talk = Talk::default();
        self.earlier.clear();
    }

    /// Keeps a chat that is not gone on with, if there is anything in it.
    fn put_away(&mut self, talk: Talk) {
        if let Some(first) = talk.turns.first() {
            let id = first.n;
            self.dirty.insert(chat_path(id));
            self.earlier.insert(id, talk);
        }
    }

    /// Makes one of the chats read: the one now is not an earlier one too, and no question's number comes again.
    fn settle(&mut self) {
        if let Some(now) = self.talk.turns.first() {
            // opened again, and the program ended before its file was away
            let id = now.n;
            if self.earlier.remove(&id).is_some() {
                self.dirty.insert(chat_path(id));
            }
        }
        if let Some(before) = self.talk.before.take() {
            self.dirty.insert(CHAT.into());
            self.put_away(*before);
        }
        let last = self.earlier.values().chain([&self.talk]).filter_map(|t| t.turns.last()).map(|t| t.n + 1).max();
        self.talk.next = self.talk.next.max(last.unwrap_or_default());
        for t in self.earlier.values_mut().chain([&mut self.talk]).flat_map(|t| &mut t.turns) {
            if t.reply == Reply::Working {
                t.reply = Reply::Failed("PsConnector closed before the answer came.".into());
            }
        }
    }

    /// Takes what the disk had, and once the notes from before it.
    fn fill(&mut self, saved: Vec<Saved>, before: Before) {
        self.empty();
        let mut imported = false;
        for f in saved {
            match f.path.as_str() {
                IMPORTED => imported = true,
                NOTEBOOK => self.notebook = Some(f.data),
                CHAT => match serde_json::from_slice(&f.data) {
                    Ok(talk) => self.talk = talk,
                    Err(e) => {
                        log::warn!("cannot read a game's chat, starting a new one beside it: {e}");
                        self.aside = Some(f.data);
                        self.dirty.insert(CHAT_ASIDE.into());
                    }
                },
                path if path.starts_with(CHATS) => match (chat_id(path), serde_json::from_slice(&f.data)) {
                    (Some(id), Ok(talk)) => drop(self.earlier.insert(id, talk)),
                    // it stays on the disk as it is
                    _ => log::warn!("cannot read an earlier chat of a game"),
                },
                path => {
                    let name = path.strip_prefix("notes/").and_then(|p| p.strip_suffix(".md"));
                    if let (Some(name), Ok(text)) = (name, String::from_utf8(f.data)) {
                        self.files.insert(name.into(), File { text, modified: f.modified });
                    }
                }
            }
        }
        self.settle();
        if !imported {
            self.import(before);
        }
    }

    fn import(&mut self, before: Before) {
        // the first AI notes were named by the time they were made: they get their title
        let numbered = |n: &&String| n.len() >= 13 && n.bytes().all(|b| b.is_ascii_digit());
        for old in self.files.keys().filter(numbered).cloned().collect::<Vec<_>>() {
            let file = self.files.remove(&old).expect("just listed");
            let name = self.free(&plain_name(&file.text));
            self.dirty.extend([path_of(&old), path_of(&name)]);
            self.files.insert(name, file);
        }
        let mut renamed = Vec::new();
        for (name, file) in before.notes {
            // copied already by a run that did not end
            if self.files.get(&name).is_some_and(|f| f.text == file.text) {
                continue;
            }
            let short = if fits(&name).is_ok() { name.clone() } else { plain_name(&name) };
            let to = self.free(&short);
            if to != name {
                renamed.push((name, to.clone()));
            }
            self.dirty.insert(path_of(&to));
            self.files.insert(to, file);
        }
        if self.notebook.is_none()
            && let Some(mut state) = before.notebook
        {
            for (from, to) in renamed {
                if state.pins.remove(&from) {
                    state.pins.insert(to.clone());
                }
                if let Some((name, _)) = state.draft.as_mut().and_then(|d| d.original.as_mut())
                    && *name == from
                {
                    *name = to;
                }
            }
            self.notebook = serde_json::to_vec(&state).ok();
            self.dirty.insert(NOTEBOOK.into());
        }
        // an empty game needs no disk
        if !self.dirty.is_empty() || !self.files.is_empty() {
            self.dirty.insert(IMPORTED.into());
        }
    }

    /// What to do on the disk: writes before removals, so a note given another name is there at every moment,
    /// and the mark of a finished import after everything.
    fn changes(&self, dirty: &BTreeSet<String>, wipe: bool) -> Vec<Change> {
        let mut out: Vec<Change> = wipe.then_some(Change::Wipe).into_iter().collect();
        let mut removed = Vec::new();
        let now = SystemTime::now();
        // the chat now after the earlier ones: a chat put with them is there before it is replaced
        let last = dirty.get(CHAT);
        for path in dirty.iter().filter(|p| *p != IMPORTED && *p != CHAT).chain(last) {
            let (data, modified) = match path.as_str() {
                NOTEBOOK => (self.notebook.clone(), now),
                CHAT => (serde_json::to_vec(&self.talk).ok(), now),
                // never taken off the disk again
                CHAT_ASIDE if self.aside.is_none() => continue,
                CHAT_ASIDE => (self.aside.clone(), now),
                chat if chat.starts_with(CHATS) => {
                    let talk = chat_id(chat).and_then(|id| self.earlier.get(&id));
                    (talk.and_then(|t| serde_json::to_vec(t).ok()), now)
                }
                note => {
                    let name = note.strip_prefix("notes/").and_then(|p| p.strip_suffix(".md"));
                    match name.and_then(|n| self.files.get(n)) {
                        Some(f) => (Some(f.text.clone().into_bytes()), f.modified),
                        None => (None, now),
                    }
                }
            };
            match data {
                Some(data) => out.push(Change::Put(Saved { path: path.clone(), data, modified })),
                None => removed.push(Change::Remove(path.clone())),
            }
        }
        out.append(&mut removed);
        if dirty.contains(IMPORTED) {
            out.push(Change::Put(Saved { path: IMPORTED.into(), data: Vec::new(), modified: now }));
        }
        out
    }
}

fn chat_path(id: u64) -> String {
    format!("{CHATS}{id}.json")
}

fn chat_id(path: &str) -> Option<u64> {
    path.strip_prefix(CHATS)?.strip_suffix(".json")?.parse().ok()
}

fn path_of(name: &str) -> String {
    format!("notes/{name}.md")
}

fn fits(name: &str) -> Result<(), String> {
    if name.len() > NAME_BYTES { Err("The name is too long.".into()) } else { Ok(()) }
}

/// A game's folder of notes from before the disk.
#[derive(Default)]
struct Before {
    notes: Vec<(String, File)>,
    notebook: Option<super::docs::NotebookState>,
}

fn notes_before(folder: &Path) -> Before {
    let docs = super::docs::Docs::at(folder.to_owned());
    let notes = docs.list().into_iter().filter_map(|name| match docs.read(&name) {
        Ok(text) => {
            let modified = docs.modified(&name).unwrap_or_else(SystemTime::now);
            Some((doc_name(&name).ok()?, File { text, modified }))
        }
        Err(e) => {
            log::warn!("not copied to the notes disk: {e}");
            None
        }
    });
    let notes = notes.collect();
    let notebook = docs.notebook().ok().filter(|n| !n.pins.is_empty() || n.draft.is_some());
    Before { notes, notebook }
}

static HURRY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn hurry() -> bool {
    HURRY.load(std::sync::atomic::Ordering::Acquire)
}

/// Writes at once what is still to be written, and waits for it: the program ends.
pub(crate) fn flush(limit: Duration) {
    HURRY.store(true, std::sync::atomic::Ordering::Release);
    let end = Instant::now() + limit;
    let all: Vec<Arc<Shelf>> = shelves().lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
    for shelf in all {
        let mut i = shelf.lock();
        if i.state == State::Ready {
            shelf.kick(&mut i);
        }
        shelf.turned.notify_all();
        let left = end.saturating_duration_since(Instant::now());
        let (i, _) = shelf.turned.wait_timeout_while(i, left, |i| i.writing).unwrap();
        if !i.dirty.is_empty() {
            log::warn!("the last changes to the notes of {} are lost", shelf.game);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::docs::{Docs, Draft, NotebookState};
    use super::*;

    fn by(session: &str, text: &str) -> Result<Answered, String> {
        Ok(Answered { session: session.into(), account: String::new(), text: text.into() })
    }

    fn note(text: &str) -> File {
        File { text: text.into(), modified: SystemTime::now() }
    }

    fn inner() -> Arc<Shelf> {
        Shelf::in_memory("game")
    }

    #[test]
    fn a_chat_goes_on_with_another_ai() {
        let s = inner();
        let on = Stop::default();
        let first = s.ask("Codex", "Where?").unwrap().0;
        assert_eq!(s.talk().turns[0].reply, Reply::Working);
        s.did(first, Did::Screen);
        s.did(first, Did::Screen);
        s.answered(first, "Codex", &on, by("c1", "North"));
        assert_eq!(s.talk().turns[0].did, vec![Did::Screen]);
        // Claude has no session: it is told all of it; Codex is told nothing it knows
        let (id, missed) = s.talk().thread("Claude", "");
        assert_eq!((id, missed.len()), (None, 1));
        let second = s.ask("Claude", "And then?").unwrap().0;
        s.answered(second, "Claude", &on, by("k1", "East"));
        let failed = s.ask("Codex", "Boss?").unwrap().0;
        s.answered(failed, "Codex", &on, Err("limit".into()));
        let (id, missed) = s.talk().thread("Codex", "");
        assert_eq!(id.as_deref(), Some("c1"));
        assert_eq!(missed.iter().map(|t| t.question.as_str()).collect::<Vec<_>>(), ["And then?"]);
        // the failed question stays, and any AI can be asked it again
        let (n, question, _) = s.ask_again("Claude").unwrap();
        assert_eq!((n, question.as_str()), (failed, "Boss?"));
        assert_eq!(s.talk().turns[2].by, "Claude");
        s.new_chat();
        s.answered(n, "Claude", &on, by("k1", "late"));
        assert_eq!(s.talk().thread("Claude", ""), (None, vec![]));
        assert!(s.ask("Codex", "x").unwrap().0 > n);
    }

    /// The titles of the chats, the one now marked.
    fn listed(s: &Shelf) -> Vec<String> {
        s.chats().into_iter().map(|c| if c.id.is_none() { format!("*{}", c.title) } else { c.title }).collect()
    }

    #[test]
    fn all_chats_are_kept_until_deleted() {
        let s = inner();
        let mut last = 0;
        for q in ["Where?", "Boss?", "Trophy?"] {
            // an empty chat is not worth keeping
            s.new_chat();
            s.new_chat();
            let (n, stop) = s.ask("Codex", q).unwrap();
            s.answered(n, "Codex", &stop, by(q, "Answer"));
            last = n;
        }
        assert_eq!(listed(&s), ["*Trophy?", "Boss?", "Where?"]);
        // one is changed for another, each with the AI's own session
        let first = s.chats()[2].id.unwrap();
        s.open_chat(first);
        assert_eq!(listed(&s), ["*Where?", "Trophy?", "Boss?"]);
        assert_eq!(s.talk().thread("Codex", "").0.as_deref(), Some("Where?"));
        // a question under way ends, and its late answer finds no other
        let (later, stop) = s.ask("Codex", "Then?").unwrap();
        assert!(later > last);
        s.open_chat(s.chats()[1].id.unwrap());
        assert!(stop.is_set());
        s.answered(later, "Codex", &stop, by("c", "late"));
        assert_eq!(listed(&s)[0], "*Trophy?");
        assert!(s.lock().earlier[&first].turns.iter().any(|t| t.reply == Reply::Stopped));
        s.delete_chat(Some(first));
        assert_eq!(listed(&s), ["*Trophy?", "Boss?"]);
        s.delete_chat(None);
        assert_eq!(listed(&s), ["Boss?"]);
        assert!(s.ask("Codex", "x").unwrap().0 > later);
    }

    #[test]
    fn chats_come_back_from_their_files_and_one_from_earlier_versions_joins_them() {
        let s = inner();
        let file = |path: &str, talk: &Talk| Saved {
            path: path.into(),
            data: serde_json::to_vec(talk).unwrap(),
            modified: SystemTime::now(),
        };
        let talk = |n: u64, q: &str| {
            let one = inner();
            one.lock().talk.next = n;
            one.ask("Codex", q).unwrap();
            one.talk()
        };
        // as the version before kept it: one chat inside the other
        let mut now = talk(5, "Now?");
        now.before = Some(Box::new(talk(2, "Before?")));
        let mut i = s.lock();
        i.fill(vec![file(CHAT, &now), file("chats/0.json", &talk(0, "First?"))], Before::default());
        assert_eq!(i.earlier.keys().copied().collect::<Vec<_>>(), [0, 2]);
        assert!(i.talk.before.is_none() && i.earlier.values().all(|t| matches!(t.turns[0].reply, Reply::Failed(_))));
        // the one put away is written before the file it was in
        let dirty = std::mem::take(&mut i.dirty);
        let put = i.changes(&dirty, false).into_iter().filter_map(|c| match c {
            Change::Put(f) if f.path.contains("chat") => Some(f.path),
            _ => None,
        });
        let put: Vec<_> = put.collect();
        assert_eq!(put, ["chats/2.json", "chat.json"]);
        // ended between opening an earlier chat and taking its file away: it is there once
        i.fill(vec![file(CHAT, &talk(3, "Now?")), file("chats/3.json", &talk(3, "Now?"))], Before::default());
        assert!(i.earlier.is_empty() && i.dirty.contains("chats/3.json"));
        // without the chat now, a new question still gets a number of its own
        i.fill(vec![file("chats/7.json", &talk(7, "Old?"))], Before::default());
        drop(i);
        assert_eq!(s.ask("Codex", "x").unwrap().0, 8);
    }

    #[test]
    fn another_account_starts_its_own_session_and_is_told_the_chat() {
        let s = inner();
        let (n, stop) = s.ask("Codex", "Where?").unwrap();
        s.answered(n, "Codex", &stop, by("c1", "North"));
        assert_eq!(s.talk().thread("Codex", "").0.as_deref(), Some("c1"));
        let (id, missed) = s.talk().thread("Codex", "2");
        assert_eq!((id, missed.len()), (None, 1));
    }

    #[test]
    fn a_stopped_answer_does_not_come_late() {
        let s = inner();
        let (n, first) = s.ask("Codex", "Where?").unwrap();
        s.stop();
        assert!(first.is_set());
        assert_eq!(s.talk().turns[0].reply, Reply::Stopped);
        let (again, _, second) = s.ask_again("Codex").unwrap();
        assert_eq!(again, n);
        s.answered(n, "Codex", &first, by("c1", "late"));
        assert_eq!(s.talk().turns[0].reply, Reply::Working);
        s.answered(n, "Codex", &second, by("c2", "North"));
        s.stop();
        assert_eq!(s.talk().turns[0].reply, Reply::Done("North".into()));
    }

    #[test]
    fn a_session_from_before_is_taken_over_once() {
        let s = inner();
        s.adopt("Codex", "c1".into(), vec![("Q".into(), "A".into())]);
        s.adopt("Codex", "c2".into(), vec![("Q".into(), "A".into())]);
        assert_eq!(s.talk().turns.len(), 1);
        assert_eq!(s.talk().thread("Codex", ""), (Some("c1".into()), vec![]));
        assert_eq!(s.talk().thread("Claude", "").1.len(), 1);
        s.new_chat();
        s.adopt("Codex", "c1".into(), vec![("Q".into(), "A".into())]);
        assert!(s.talk().turns.is_empty());
    }

    #[test]
    fn notes_from_before_come_in_once_and_keep_their_pins() {
        let s = inner();
        let mut i = s.lock();
        let saved =
            |path: &str, text: &str| Saved { path: path.into(), data: text.into(), modified: SystemTime::now() };
        let mut pins = NotebookState::default();
        pins.pins.insert("Quests".into());
        pins.draft =
            Some(Draft { original: Some(("Quests".into(), "mine".into())), title: String::new(), body: "b".into() });
        let before =
            || Before { notes: vec![("Quests".into(), note("mine")), ("Boss".into(), note("same"))], notebook: None };
        let disk = vec![
            saved("notes/1767212345678901.md", "# Quests\n- [ ] a"),
            saved("notes/Boss.md", "same"),
            saved("chat.json", "not json"),
        ];
        i.fill(disk, Before { notebook: Some(pins), ..before() });
        assert_eq!(i.files.keys().collect::<Vec<_>>(), ["Boss", "Quests", "Quests 2"]);
        assert_eq!(i.files["Quests 2"].text, "mine");
        let state: NotebookState = serde_json::from_slice(i.notebook.as_ref().unwrap()).unwrap();
        assert!(state.pins.contains("Quests 2") && !state.pins.contains("Quests"));
        assert_eq!(state.draft.unwrap().original.unwrap().0, "Quests 2");
        let dirty = std::mem::take(&mut i.dirty);
        let changes = i.changes(&dirty, false);
        // a chat this version cannot read stays beside the new one
        let aside = |c: &Change| matches!(c, Change::Put(f) if f.path == CHAT_ASIDE && f.data == b"not json");
        assert!(changes.iter().any(aside));
        assert!(matches!(&changes[changes.len() - 2], Change::Remove(p) if p.ends_with("1767212345678901.md")));
        assert!(matches!(changes.last(), Some(Change::Put(f)) if f.path == IMPORTED));
        // a note deleted since does not come back
        i.fill(vec![saved("imported", ""), saved("notes/Boss.md", "same")], before());
        assert_eq!(i.files.len(), 1);
        assert!(i.dirty.is_empty());
    }

    #[test]
    fn an_answer_cut_off_by_quitting_can_be_asked_again() {
        let s = inner();
        s.ask("Codex", "Where?").unwrap();
        let data = serde_json::to_vec(&s.talk()).unwrap();
        s.lock().fill(vec![Saved { path: CHAT.into(), data, modified: SystemTime::now() }], Before::default());
        assert!(matches!(s.talk().turns[0].reply, Reply::Failed(_)));
        assert!(s.ask_again("Claude").is_ok());
    }

    #[test]
    #[ignore = "requires an embedded Pocketbox guest"]
    fn a_game_is_on_the_disk_after_a_restart_and_gone_when_forgotten() {
        let root = std::env::temp_dir().join(format!("ps-shelf-{}", std::process::id()));
        let folder = root.join("notes");
        let old = Docs::at(folder.clone());
        old.write("공략", "- [ ] 열쇠").unwrap();
        let disk = Disk::at(root.join("notes.qcow2"));
        let restart = || {
            let i = shelves().lock().unwrap().remove(&(disk.clone(), "테스트".into()));
            if let Some(s) = i {
                let i = s.lock();
                let (i, _) = s.turned.wait_timeout_while(i, Duration::from_secs(30), |i| i.writing).unwrap();
                assert!(i.dirty.is_empty() && i.error.is_none());
            }
            let s = Shelf::open(disk.clone(), "테스트", &folder);
            s.wait().unwrap();
            s
        };
        let docs = Docs::on(restart());
        assert!(docs.tick("공략", 0, None).unwrap());
        docs.rename("공략", "공략 1장").unwrap();
        docs.write("Boss", "weak to fire").unwrap();
        let s = restart();
        let (n, stop) = s.ask("Codex", "Where?").unwrap();
        s.answered(n, "Codex", &stop, by("c1", "North"));
        let s = restart();
        let docs = Docs::on(s.clone());
        assert_eq!(docs.list(), ["Boss", "공략 1장"]);
        assert_eq!(docs.read("공략 1장").unwrap(), "- [x] 열쇠");
        assert_eq!(s.talk().thread("Codex", "").0.as_deref(), Some("c1"));
        assert_eq!(old.read("공략").unwrap(), "- [ ] 열쇠", "the original is not touched");
        // quitting writes what was typed last
        docs.write("Last", "typed").unwrap();
        flush(Duration::from_secs(20));
        assert!(disk.load("테스트").unwrap().iter().any(|f| f.path == "notes/Last.md" && f.data == b"typed"));
        // nothing to put in the trash in a test
        for name in docs.list() {
            s.remove(&name).unwrap();
        }
        s.forget();
        std::thread::sleep(Duration::from_millis(300));
        let s = restart();
        assert!(s.list().is_empty() && s.talk().turns.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

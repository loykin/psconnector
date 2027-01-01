//! What an AI can do in the panel while it answers one question. An AI is told of them and calls them as MCP
//! requests, which its way to the panel carries ([`Tools::respond`]). They never reach the command port.
use super::Stop;
use crate::guide::docs::{Docs, appended, plain_name, tick};
use crate::guide::shelf::{Did, Shelf};
use crate::options::{self, Change, Item};
use crate::{macros::record, session::Shared};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Weak, atomic::Ordering};
use std::time::Duration;

/// All an AI in the panel can do. Nothing here presses a button, runs a macro or reaches another game.
pub(super) const TOOLS: [&str; 9] = [
    "screenshot",
    "settings",
    "settings_set",
    "guide_docs",
    "guide_doc_read",
    "guide_doc_create",
    "guide_doc_append",
    "guide_doc_check",
    "guide_doc_edit",
];
/// Characters a note may have to be written here, or read in one call
const LONGEST: usize = 16_000;

/// The app's settings the AI may change: none that interrupts the picture, or says where files and searches come
/// from
struct Settings {
    all: Box<dyn Fn() -> Vec<Item> + Send>,
    set: Box<Set>,
}

impl Settings {
    fn of(shared: Weak<Shared>) -> Self {
        let read = shared.clone();
        Self {
            all: Box::new(move || read.upgrade().map(|s| options::all(&s)).unwrap_or_default()),
            set: Box::new(move |c| options::set(&shared.upgrade().ok_or("The session ended.")?, c)),
        }
    }

    fn list(&self) -> Vec<Item> {
        (self.all)().into_iter().filter(|i| i.chat && !i.reconnects).collect()
    }
}

type Set = dyn Fn(&Map<String, Value>) -> std::result::Result<Vec<Change>, String> + Send;
type Capture = Box<dyn Fn() -> Option<Arc<psconnector::Frame>> + Send>;

pub(crate) struct Tools {
    active: Box<dyn Fn() -> bool + Send>,
    frame: Option<Capture>,
    settings: Settings,
    /// Tells the panel that a note was written
    written: Box<dyn Fn(&str) + Send>,
    shelf: Arc<Shelf>,
    /// The question answered, for the chat to show what was done for it
    turn: u64,
    /// The note made in this turn and its text: a repeated call makes no second one
    created: Option<(String, String)>,
}

impl Tools {
    pub fn new(shared: Weak<Shared>, shelf: Arc<Shelf>, turn: u64, stop: Stop, screen: bool) -> Self {
        let (source, panel, settings) = (shared.clone(), shared.clone(), shared.clone());
        let game = shelf.game().to_owned();
        Self {
            active: Box::new(move || {
                !stop.is_set()
                    && shared.upgrade().is_some_and(|s| {
                        !s.ended.load(Ordering::Acquire)
                            && !s.leave.load(Ordering::Acquire)
                            && s.guide.lock().unwrap().profile().is_some_and(|p| p.id == game)
                    })
            }),
            frame: if screen { Some(Box::new(move || source.upgrade()?.client().frame())) } else { None },
            settings: Settings::of(settings),
            written: Box::new(move |name| {
                if let Some(s) = panel.upgrade() {
                    s.guide.lock().unwrap().written_by_ai(name);
                }
            }),
            shelf,
            turn,
            created: None,
        }
    }

    /// What the AI is told of its tools with each question. Codex keeps the tools of an MCP server out of its models'
    /// sight until they look for them, and a light one answers that it cannot see the screen instead of looking.
    pub(crate) fn about(&self) -> String {
        let screen = if self.frame.is_some() {
            "You can see the player's PS5 screen: screenshot returns its current picture. Call it before you answer anything about what is on the screen, where the player is, or what to do next there. Never say that you cannot see the screen, and never ask the player for a picture, unless screenshot failed for this question; then say why. Each question has one call, so an earlier picture or answer does not stand for the screen now. Do not call it for questions that have nothing to do with the screen."
        } else {
            "You cannot see the PS5 screen for this question, because the player turned it off with the eye button below the chat's input. If the question needs it, say so."
        };
        format!(
            "You have tools from the connected MCP server ps5, for this question too, whatever was said earlier in the chat: {}. If they are not among the tools you see, they are still there: find them with the tool you have for finding or running others.\nBefore you call one of them, say in one short sentence, in the player's language, what you are about to do: the player reads it while waiting.\n{screen}\nThe game's notes are the player's: read them when they help, and change them only when the player asks. When the player asks for a checklist or a note, use guide_doc_create with Markdown tasks; to add to, check off or correct a note they have, use guide_doc_append, guide_doc_check or guide_doc_edit. To change the app's own settings, such as a picture that is too dark, use settings and settings_set, only when the player asks. Only report a save on success.",
            self.list().iter().filter_map(|t| t["name"].as_str()).collect::<Vec<_>>().join(", ")
        )
    }

    fn call(&mut self, p: &Value) -> Result<Value> {
        ensure!((self.active)(), "The player stopped this, chose another game or ended the session.");
        let text = |key: &str| p["arguments"][key].as_str().with_context(|| format!("Missing {key}."));
        let docs = Docs::on(self.shelf.clone());
        let ok = ok_of::<()>;
        let said = match p["name"].as_str() {
            Some("screenshot") => {
                let capture =
                    self.frame.take().context("The screen is off for you, or you saw it for this question.")?;
                let f = capture().context("There is no picture now.")?;
                ensure!(f.decoded_at.elapsed() < Duration::from_secs(3), "The picture stopped.");
                let (w, h) = (f.width.min(1280), f.height.min(720));
                let rgb = record::downscale(&f, record::FULL, (w, h));
                let png = psconnector_protocol::png(w, h, &rgb, false)?;
                ensure!((self.active)(), "The player chose another game.");
                self.shelf.did(self.turn, Did::Screen);
                return Ok(json!({"content":[{"type":"image","mimeType":"image/png","data":STANDARD.encode(png)}]}));
            }
            Some("settings") => {
                let all: Vec<_> = self.settings.list().iter().map(Item::to_json).collect();
                serde_json::to_string(&all)?
            }
            Some("settings_set") => {
                let changes = p["arguments"]["changes"].as_object().context("Missing changes.")?;
                let known = self.settings.list();
                let other = changes.keys().find(|name| !known.iter().any(|i| i.name == **name));
                if let Some(name) = other {
                    bail!("{name} is not a setting you can change. The player finds the others in Settings.");
                }
                let changed = ok_of((self.settings.set)(changes))?;
                self.shelf.settings_changed(self.turn, &changed);
                json!({"changed": changed}).to_string()
            }
            Some("guide_docs") => serde_json::to_string(&docs.list())?,
            Some("guide_doc_read") => {
                let name = text("name")?;
                let body = docs.read(name).map_err(anyhow::Error::msg)?;
                self.shelf.did(self.turn, Did::Read(name.trim().into()));
                let part: String = body.chars().take(LONGEST).collect();
                if part.len() < body.len() { format!("{part}\n[The note goes on.]") } else { part }
            }
            Some("guide_doc_create") => {
                let body = text("text")?;
                if let Some((name, before)) = &self.created {
                    ensure!(body == before, "You made a note for this question already. Change that one.");
                    return Ok(content(&format!("Saved in Notes as {name}.")));
                }
                ensure!(!body.trim().is_empty() && body.chars().count() <= LONGEST, "The note is empty or too long.");
                let title = p["arguments"]["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(body);
                let name = docs.free_name(&plain_name(title));
                ok(docs.create(&name, body))?;
                self.created = Some((name.clone(), body.to_owned()));
                self.wrote(&name);
                format!("Saved in Notes as {name}.")
            }
            Some("guide_doc_append") => {
                let (name, body) = (known(&docs, text("name")?)?, text("text")?);
                ensure!(body.chars().count() <= LONGEST, "The text is too long.");
                let before = docs.read(&name).map_err(anyhow::Error::msg)?;
                self.change(&docs, &name, &before, &appended(&before, body))?;
                format!("Added to {name}.")
            }
            Some("guide_doc_check") => {
                let name = known(&docs, text("name")?)?;
                let item = p["arguments"]["item"].as_u64().context("Missing item.")?;
                let on = p["arguments"]["checked"].as_bool().unwrap_or(true);
                let before = docs.read(&name).map_err(anyhow::Error::msg)?;
                let ticked = tick(&before, item as usize, Some(on));
                let (after, _) = ticked.with_context(|| format!("{name} has no checklist item {item}"))?;
                self.change(&docs, &name, &before, &after)?;
                format!("Item {item} of {name} is {}.", if on { "checked" } else { "not checked" })
            }
            Some("guide_doc_edit") => {
                let (name, old, new) = (known(&docs, text("name")?)?, text("old")?, text("new")?);
                let body = docs.read(&name).map_err(anyhow::Error::msg)?;
                ensure!(!old.is_empty() && body.matches(old).count() == 1, "old must be in the note exactly once.");
                let after = body.replacen(old, new, 1);
                ensure!(!after.trim().is_empty(), "That would empty the note.");
                self.change(&docs, &name, &body, &after)?;
                format!("Changed {name}.")
            }
            _ => bail!("There is no such tool."),
        };
        Ok(content(&said))
    }

    /// Changes a note the player has, who can undo it from the chat.
    fn change(&self, docs: &Docs, name: &str, before: &str, after: &str) -> Result<()> {
        docs.replace_unchanged(name, before, after).map_err(anyhow::Error::msg)?;
        if before != after {
            self.shelf.changed(self.turn, name, before, after);
        }
        self.wrote(name);
        Ok(())
    }

    fn wrote(&self, name: &str) {
        self.shelf.did(self.turn, Did::Wrote(name.into()));
        (self.written)(name);
    }

    /// The reply to one JSON-RPC request; None for what wants none.
    pub(crate) fn respond(&mut self, r: Value) -> Option<Value> {
        let id = r.get("id")?;
        let result = match r["method"].as_str()? {
            "initialize" => json!({
                "protocolVersion":"2025-06-18",
                "capabilities":{"tools":{}},
                "serverInfo":{"name":"psconnector","version":env!("CARGO_PKG_VERSION")}
            }),
            "ping" => json!({}),
            "tools/list" => json!({"tools": self.list()}),
            "tools/call" => self.call(&r["params"]).unwrap_or_else(|e| {
                json!({
                    "isError":true,
                    "content":[{"type":"text","text":format!("{e} Do not claim success.")}]
                })
            }),
            _ => return Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown method"}})),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }

    fn list(&self) -> Vec<Value> {
        let tool = |name: &str, about: &str, args: Value, required: &[&str]| {
            json!({"name": name, "description": about, "inputSchema": {
                "type": "object", "properties": args, "required": required, "additionalProperties": false}})
        };
        let string = |about: &str| json!({"type": "string", "description": about});
        let name = || string("The note's name, as guide_docs lists it");
        let mut tools = vec![
            tool("guide_docs", "List the names of the notes the player has for this game.", json!({}), &[]),
            tool("guide_doc_read", "Read one of the game's notes, as Markdown.", json!({"name": name()}), &["name"]),
            tool(
                "guide_doc_create",
                "Create one new Markdown note in the game's Notes. Use only when the player asks for a checklist or to save a note. Use - [ ] for tasks.",
                json!({"title": string("Its name: a few words, in the player's language"), "text": string("Markdown")}),
                &["title", "text"],
            ),
            tool(
                "guide_doc_append",
                "Add Markdown at the end of a note, when the player asks for it.",
                json!({"name": name(), "text": string("Markdown")}),
                &["name", "text"],
            ),
            tool(
                "guide_doc_check",
                "Check or clear a task of a note, when the player asks for it or says it is done.",
                json!({
                    "name": name(),
                    "item": {"type": "integer", "minimum": 0, "description": "The task's number in the note, from 0"},
                    "checked": {"type": "boolean"},
                }),
                &["name", "item", "checked"],
            ),
            tool(
                "guide_doc_edit",
                "Replace a passage of a note, when the player asks for it. Read the note first.",
                json!({
                    "name": name(),
                    "old": string("The passage as it is, found once in the note"),
                    "new": string("What takes its place"),
                }),
                &["name", "old", "new"],
            ),
        ];
        tools.push(tool(
            "settings",
            "List the app's settings you can change: picture adjustment and presets, scaling, controller, sound, guide and theme, with their values and what they can be.",
            json!({}),
            &[],
        ));
        tools.push(tool(
            "settings_set",
            "Change settings, only when the player asks for it. Read them first. The player can undo it in the chat.",
            json!({"changes": {"type": "object", "description": "Names as settings lists them, with their new values, e.g. {\"picture.shadows\": 0.4}"}}),
            &["changes"],
        ));
        if self.frame.is_some() {
            tools.push(tool(
                "screenshot",
                "Read one current PS5 frame if needed to answer the player. One call per question.",
                json!({}),
                &[],
            ));
        }
        tools
    }
}

fn ok_of<T>(r: std::result::Result<T, String>) -> Result<T> {
    r.map_err(anyhow::Error::msg)
}

fn content(text: &str) -> Value {
    json!({"content":[{"type":"text","text":text}]})
}

/// A note that is there: only guide_doc_create makes one.
fn known(docs: &Docs, name: &str) -> Result<String> {
    let name = name.trim();
    let found = docs.list().into_iter().find(|n| n.eq_ignore_ascii_case(name.trim_end_matches(".md")));
    found.with_context(|| format!("There is no note called {name}."))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn synthetic() -> Tools {
        let shelf = Shelf::in_memory("sample");
        let turn = shelf.ask("Codex", "?").unwrap().0;
        Tools {
            active: Box::new(|| true),
            frame: Some(Box::new(|| {
                Some(Arc::new(psconnector::Frame::new(
                    64,
                    36,
                    psconnector::PixelFormat::Rgb8,
                    vec![120; 64 * 36 * 3],
                    42,
                )))
            })),
            settings: Settings {
                all: Box::new(options::tests::items),
                set: Box::new(|c| {
                    let one = |(name, v): (&String, &Value)| Change {
                        name: name.clone(),
                        before: Value::Null,
                        after: v.clone(),
                    };
                    Ok(c.iter().map(one).collect())
                }),
            },
            written: Box::new(|_| {}),
            shelf,
            turn,
            created: None,
        }
    }

    #[test]
    fn screenshot_is_on_demand_and_once() {
        let mut t = synthetic();
        t.respond(json!({"id":1,"method":"tools/list"}));
        assert!(t.call(&json!({"name":"tap"})).is_err());
        assert!(t.shelf.talk().turns[0].did.is_empty());
        let frame = t.call(&json!({"name":"screenshot"})).unwrap();
        assert!(frame["content"][0]["data"].as_str().unwrap().starts_with("iVBOR"));
        assert_eq!(t.shelf.talk().turns[0].did, [Did::Screen]);
        assert!(t.call(&json!({"name":"screenshot"})).is_err());
        t.active = Box::new(|| false);
        assert!(t.call(&json!({"name":"guide_doc_create","arguments":{"title":"a","text":"no"}})).is_err());
        assert!(Docs::on(t.shelf.clone()).list().is_empty());
    }

    /// Light models do not look for a tool they are not told of.
    #[test]
    fn the_ai_is_told_of_every_tool_and_of_a_screen_turned_off() {
        let mut t = synthetic();
        let told = t.about();
        assert!(TOOLS.iter().all(|name| told.contains(name)) && told.contains("You can see"));
        t.frame = None;
        let told = t.about();
        assert!(!told.contains("screenshot") && told.contains("eye button"));
    }

    #[test]
    fn the_ai_works_on_the_players_own_notes() {
        let mut t = synthetic();
        let docs = Docs::on(t.shelf.clone());
        docs.write("Quests", "- [ ] key\n- [ ] map").unwrap();
        let mut call = |name: &str, args: Value| t.call(&json!({"name": name, "arguments": args}));
        assert!(call("guide_docs", json!({})).unwrap().to_string().contains("Quests"));
        assert!(call("guide_doc_read", json!({"name": "Quests"})).unwrap().to_string().contains("map"));
        call("guide_doc_check", json!({"name": "Quests", "item": 1, "checked": true})).unwrap();
        call("guide_doc_append", json!({"name": "Quests", "text": "- [ ] boss"})).unwrap();
        call("guide_doc_edit", json!({"name": "Quests", "old": "key", "new": "red key"})).unwrap();
        assert_eq!(docs.read("Quests").unwrap(), "- [ ] red key\n- [x] map\n\n- [ ] boss\n");
        assert!(call("guide_doc_edit", json!({"name": "Quests", "old": "- [ ]", "new": "x"})).is_err());
        assert!(call("guide_doc_append", json!({"name": "None", "text": "x"})).is_err());
        assert!(call("guide_doc_check", json!({"name": "Quests", "item": 9, "checked": true})).is_err());
        let new = json!({"title": "Quests", "text": "- [ ] go"});
        call("guide_doc_create", new.clone()).unwrap();
        call("guide_doc_create", new).unwrap();
        assert!(call("guide_doc_create", json!({"title": "b", "text": "b"})).is_err());
        assert_eq!(docs.list(), ["Quests", "Quests 2"]);
        let did = &t.shelf.talk().turns[0].did;
        assert_eq!(did, &[Did::Read("Quests".into()), Did::Wrote("Quests".into()), Did::Wrote("Quests 2".into())]);
    }

    #[test]
    fn every_tool_listed_may_be_called() {
        let t = synthetic();
        let mut names: Vec<String> = t.list().iter().map(|t| t["name"].as_str().unwrap().into()).collect();
        let mut allowed = TOOLS.map(String::from).to_vec();
        names.sort();
        allowed.sort();
        assert_eq!(names, allowed);
    }

    #[test]
    #[ignore = "signed-in agent disk required"]
    fn synthetic_mcp_turn() {
        let mut tools = synthetic();
        crate::agent::tests::answer(
            "Inspect the current screen. Create and save a Markdown checklist of two tasks for checking that screen. Mention its color.",
            None,
            Some(&mut tools),
        );
        let did = tools.shelf.talk().turns[0].did.clone();
        let [Did::Screen, Did::Wrote(name)] = did.as_slice() else { panic!("{did:?}") };
        let body = Docs::on(tools.shelf.clone()).read(name).unwrap();
        assert!(crate::guide::notes::tasks(&body).count() >= 2);
    }

    /// Asked as a player asks, without a word of a tool.
    #[test]
    #[ignore = "signed-in agent disk required"]
    fn a_question_about_the_screen_makes_it_look() {
        let mut tools = synthetic();
        crate::agent::tests::answer("지금 화면 뭔지 알어", None, Some(&mut tools));
        assert_eq!(tools.shelf.talk().turns[0].did, [Did::Screen]);
    }

    #[test]
    fn a_setting_is_changed_for_the_player_to_undo_and_only_one_meant_for_the_chat() {
        let mut tools = synthetic();
        let mut set = |changes: Value| {
            let r =
                json!({"id":1,"method":"tools/call","params":{"name":"settings_set","arguments":{"changes":changes}}});
            tools.respond(r).unwrap()["result"].to_string()
        };
        assert!(!set(json!({"picture.shadows": 0.5})).contains("isError"));
        assert!(set(json!({"folders.macros": "/"})).contains("not a setting you can change"));
        assert!(set(json!({"stream.quality": "720p"})).contains("not a setting you can change"));
        let changed = tools.shelf.talk().turns[0].settings.clone();
        assert_eq!(changed.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["picture.shadows"]);
        tools.shelf.settings_undone(tools.turn);
        assert!(tools.shelf.talk().turns[0].settings.is_empty());
    }
}

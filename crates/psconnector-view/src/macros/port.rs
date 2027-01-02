//! What a program on the command port can do with an AI's macros (ADR 0007): the same as AI Chat, without its cards.
//! The program asks its own player.
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use psconnector_protocol::Command;
use serde_json::{Value, json};

use super::keep::{self, Draft, Kept};
use super::options::Values;
use super::watch::Watches;
use super::{Runner, tryout};

/// What the commands work with.
pub(crate) struct Desk<'a> {
    pub(crate) kept: Kept,
    pub(crate) watches: Watches,
    pub(crate) runner: &'a Mutex<Runner>,
    /// Makes the bar read its list again
    pub(crate) changed: &'a dyn Fn(&mut Runner),
    /// Whose recordings a script may be tried against
    pub(crate) game: Option<String>,
    pub(crate) stop: &'a (dyn Fn() -> bool + Sync),
}

/// One trial at a time: each has a machine of its own.
static TRYING: Mutex<()> = Mutex::new(());

impl Desk<'_> {
    pub(crate) fn answer(&self, command: &Command) -> Result<Value> {
        match command {
            Command::MacroRead { name, .. } if name.is_empty() => Ok(json!({"guide": keep::guide()})),
            Command::MacroRead { name, file } => self.read(name, file.as_deref()),
            Command::MacroSave { name, script, about, needs, limit_min, options } => {
                let draft = Draft {
                    name,
                    about: about.as_deref(),
                    script,
                    needs: needs.clone(),
                    limit_min: *limit_min,
                    options: options.clone(),
                    files: Vec::new(),
                };
                let saved = self.kept.save(&draft).map_err(|e| anyhow!(e))?;
                (self.changed)(&mut self.runner.lock().unwrap());
                Ok(json!({"name": saved.name, "new": saved.before.is_none()}))
            }
            Command::MacroDelete(name) => {
                let shown = self.kept.to_delete(name).map_err(|e| anyhow!(e))?;
                // nothing starts it meanwhile
                let mut runner = self.runner.lock().unwrap();
                runner.is_free().map_err(|e| anyhow!(e))?;
                self.kept.delete(&shown).map_err(|e| anyhow!(e))?;
                (self.changed)(&mut runner);
                Ok(json!({"name": shown.def.name, "deleted": true}))
            }
            Command::MacroTest { name, recording, values } => self.test(name, *recording, values),
            _ => bail!("not a command for macros"),
        }
    }

    fn read(&self, name: &str, file: Option<&str>) -> Result<Value> {
        if let Some(file) = file.filter(|f| f.ends_with(".png")) {
            let png = self.kept.picture(name, file).map_err(|e| anyhow!(e))?;
            return Ok(json!({"file": file, "png": STANDARD.encode(png)}));
        }
        let text = self.kept.read(name, file).map_err(|e| anyhow!(e))?;
        match file {
            Some(file) => Ok(json!({"file": file, "text": text})),
            None => Ok(serde_json::from_str(&text)?),
        }
    }

    fn test(&self, name: &str, recording: Option<u64>, values: &Values) -> Result<Value> {
        let game =
            self.game.as_deref().context("Choose the game in the guide panel first: recordings are kept per game.")?;
        let folder = self.kept.folder(name).map_err(|e| anyhow!(e))?;
        let watched = match recording {
            Some(number) => self.watches.open(number, game)?,
            None => self.watches.newest(game)?,
        };
        let _one = match TRYING.try_lock() {
            Err(std::sync::TryLockError::WouldBlock) => bail!("Another trial is running. Try again when it ended."),
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Ok(one) => one,
        };
        let tried = tryout::run(&folder, &watched, values, self.stop)?;
        let mut result = json!({
            "passed": tried.passed, "result": tried.says, "printed": tried.log, "recording": watched.number,
        });
        if !tried.passed {
            let n = watched.at(tried.at);
            let png = psconnector_protocol::png(watched.width, watched.height, &watched.rgb(n)?, false)?;
            result["at"] = watched.pictures[n].into();
            result["png"] = STANDARD.encode(png).into();
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("psconnector-port-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("macros/farm")).unwrap();
        std::fs::write(root.join("macros/farm/macro.json"), r#"{"cmd":"true","env":{"KEY":"secret"}}"#).unwrap();
        root
    }

    fn with<T>(root: &Path, f: impl FnOnce(&dyn Fn(Value) -> Result<Value>, &Mutex<Runner>) -> T) -> T {
        let macros = root.join("macros");
        let runner = Mutex::new(Runner::new(Ok(Vec::new()), vec![macros.clone()], 1));
        let desk = Desk {
            kept: Kept::at(&macros),
            watches: Watches(root.join("watched")),
            runner: &runner,
            changed: &|r| r.macros = super::super::load_macros(&r.sources, &[]),
            game: Some("sample".into()),
            stop: &|| false,
        };
        f(&|line| desk.answer(&Command::parse(&line).unwrap()), &runner)
    }

    #[test]
    fn a_program_saves_reads_and_deletes_only_an_ais_macros() {
        let root = folder("saves");
        with(&root, |ask, runner| {
            let names = || runner.lock().unwrap().macros.iter().flatten().map(|m| m.name.clone()).collect::<Vec<_>>();
            assert!(ask(json!({"macro_read": ""})).unwrap()["guide"].as_str().unwrap().contains("def find("));
            let save = |script: &str| ask(json!({"macro_save": "Carve", "script": script, "limit_min": 5}));
            assert_eq!(save("print(1)").unwrap(), json!({"name": "Carve", "new": true}));
            assert!(names().contains(&"Carve".to_string()), "the bar has it");
            let list = runner.lock().unwrap().list_json();
            let by_ai =
                |name: &str| list.as_array().unwrap().iter().find(|m| m["name"] == name).unwrap()["by_ai"].clone();
            assert_eq!((by_ai("Carve"), by_ai("farm")), (json!(true), json!(false)));
            assert_eq!(save("print(2)").unwrap()["new"], false);
            let about = ask(json!({"macro_read": "carve"})).unwrap();
            assert_eq!((&about["macro.json"]["limit_min"], &about["macro.json"]["by"]), (&json!(5), &json!("ai")));
            let read = ask(json!({"macro_read": "Carve", "file": "main.py"})).unwrap();
            assert_eq!(read, json!({"file": "main.py", "text": "print(2)"}));
            let png = psconnector_protocol::png(1, 1, &[9; 3], false).unwrap();
            std::fs::write(root.join("macros/Carve/a.png"), &png).unwrap();
            let read = ask(json!({"macro_read": "Carve", "file": "a.png"})).unwrap();
            assert_eq!(read["png"], STANDARD.encode(png));

            // the player's own
            assert!(!ask(json!({"macro_read": "farm"})).unwrap().to_string().contains("secret"));
            for line in [
                json!({"macro_save": "farm", "script": "x"}),
                json!({"macro_delete": "farm"}),
                json!({"macro_test": "farm"}),
                json!({"macro_read": "Carve", "file": "../farm/macro.json"}),
                json!({"macro_delete": "gone"}),
            ] {
                assert!(ask(line.clone()).is_err(), "{line}");
            }
            assert!(root.join("macros/farm/macro.json").exists());

            let none = ask(json!({"macro_test": "Carve"})).unwrap_err().to_string();
            assert!(none.contains("no recording of this game"), "{none}");

            // not while one waits for its time
            let plan = runner.lock().unwrap().plan.clone();
            runner.lock().unwrap().schedule(0, plan, "+60").unwrap();
            assert!(ask(json!({"macro_delete": "Carve"})).unwrap_err().to_string().contains("scheduled"));
            runner.lock().unwrap().cancel_schedule();
            assert_eq!(ask(json!({"macro_delete": "Carve"})).unwrap()["deleted"], true);
            assert!(!root.join("macros/Carve").exists() && !names().contains(&"Carve".to_string()));
        });
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A folder with a recording of one press.
    fn watched(name: &str) -> PathBuf {
        let root = folder(name);
        let frames = [(0.0, vec![90; 1280 * 720 * 3]), (0.5, vec![200; 1280 * 720 * 3])];
        let events = vec![json!({"t": 0.5, "b": "cross", "a": "press"})];
        let w = super::super::watch::Watched::synthetic(root.join("watched/1"), (1280, 720), &frames, events);
        std::fs::write(root.join("watched/1/watch.json"), serde_json::to_vec(&w).unwrap()).unwrap();
        root
    }

    const ONE_PRESS: &str = "from psconnector import PS\nwith PS() as ps:\n    ps.frame()\n    ps.tap('BUTTON')\n    ps.frame()\n    while not ps.should_stop(): pass";

    /// Through a guest: what a script did wrong comes with the screen it was at.
    #[test]
    #[ignore = "boots a guest with the disk named in PSCONNECTOR_PYTHON_DISK"]
    fn a_program_tries_a_macro() {
        super::super::parts::tests::test_disk();
        let root = watched("tries");
        with(&root, |ask, _| {
            let go = |button: &str| {
                let script = ONE_PRESS.replace("BUTTON", button);
                ask(json!({"macro_save": "Carve", "script": script})).unwrap();
                ask(json!({"macro_test": "Carve"})).unwrap()
            };
            let wrong = go("circle");
            assert!(wrong["passed"] == false && wrong["png"].is_string(), "{}", wrong["result"]);
            assert!(wrong["result"].as_str().unwrap().contains("Press 1 differs"), "{}", wrong["result"]);
            let right = go("cross");
            println!("{}", right["result"]);
            assert!(right["recording"] == 1 && right["result"].as_str().unwrap().contains("presses were the same"));
        });
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The real `psconnector-mcp`, as a client runs it, on a port that answers as the window does.
    #[test]
    #[ignore = "boots a guest, and runs the program named in PSCONNECTOR_TEST_MCP"]
    fn an_mcp_client_writes_a_macro() {
        use std::io::{BufRead, BufReader, Write};
        use std::process::{Command as Program, Stdio};
        super::super::parts::tests::test_disk();
        let root = watched("mcp");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let served = root.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let (mut socket, root) = (socket.unwrap(), served.clone());
                std::thread::spawn(move || {
                    for line in BufReader::new(socket.try_clone().unwrap()).lines().map_while(Result::ok) {
                        let answer = with(&root, |ask, _| ask(serde_json::from_str(&line).unwrap()));
                        let reply = answer.map_or_else(|e| format!("err {e}\n"), |v| format!("ok {v}\n"));
                        socket.write_all(reply.as_bytes()).unwrap();
                    }
                });
            }
        });
        let program = std::env::var_os("PSCONNECTOR_TEST_MCP").unwrap();
        let mut child = Program::new(program)
            .args(["--port", &port, "--allow-input"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (mut to, mut from) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()).lines());
        let mut ask = |method: &str, params: Value| -> Value {
            writeln!(to, "{}", json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})).unwrap();
            let answer: Value = serde_json::from_str(&from.next().unwrap().unwrap()).unwrap();
            if method == "initialize" {
                writeln!(to, "{}", json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).unwrap();
            }
            answer["result"].clone()
        };
        let about = json!({"name": "test", "version": "1"});
        ask("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": about}));
        let tools = ask("tools/list", json!({})).to_string();
        let mut call = |name: &str, args: Value| {
            assert!(tools.contains(&format!("\"{name}\"")), "{name}");
            let r = ask("tools/call", json!({"name": name, "arguments": args}));
            let shown: String = r["content"][0]["text"].as_str().unwrap().chars().take(160).collect();
            println!("{name}: {shown}");
            r
        };
        let guide = call("macro_read", json!({}));
        assert!(guide["content"][0]["text"].as_str().unwrap().contains("def find("));
        let script = ONE_PRESS.replace("BUTTON", "circle");
        let saved = call("macro_save", json!({"name": "Carve", "script": script, "about": "Carves", "limit_min": 5}));
        assert_eq!(saved["isError"], false, "{saved}");
        let read = call("macro_read", json!({"name": "Carve", "file": "main.py"}));
        assert!(read["content"][0]["text"].as_str().unwrap().contains("circle"));
        let tried = call("macro_test", json!({"name": "Carve", "recording": 1}));
        assert!(tried["content"][0]["text"].as_str().unwrap().contains("Press 1 differs"));
        assert_eq!(tried["content"][1]["type"], "image");
        assert_eq!(call("macro_delete", json!({"name": "farm"}))["isError"], true);
        assert_eq!(call("macro_delete", json!({"name": "Carve"}))["isError"], false);
        assert!(!root.join("macros/Carve").exists() && root.join("macros/farm").exists());
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}

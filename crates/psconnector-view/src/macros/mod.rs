//! The macro runner: macro folders, run time limits, schedules and the after-action.
//! Recording the local pad as a macro is in [`record`], playing it back in [`replay`]. `script` runs a script in
//! Pocketbox (ADR 0007).

#[cfg(feature = "ai-chat")]
pub(crate) mod keep;
pub(crate) mod options;
#[cfg(feature = "ai-chat")]
mod parts;
#[cfg(feature = "ai-chat")]
pub(crate) mod port;
pub(crate) mod record;
pub(crate) mod replay;
#[cfg(feature = "ai-chat")]
pub(crate) mod script;
#[cfg(feature = "ai-chat")]
pub(crate) mod tryout;
#[cfg(feature = "ai-chat")]
pub(crate) mod watch;

use std::collections::VecDeque;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use psconnector_protocol::RunOptions;
use serde_json::{Map, Value};

use crate::cli::expand;
use crate::platform::files;

/// Lines of macro output kept for the bar and `macro_status`
const LOG_LINES: usize = 200;

/// After a time limit is reached, how long a macro that polls `should_stop` gets to finish on its own
/// before it is interrupted.
pub(crate) const GRACE: Duration = Duration::from_secs(120);

/// What to do when a macro ends by itself or by its time limit (not on a manual ■ Stop).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum After {
    #[default]
    Nothing,
    Standby,
}

impl After {
    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "none" | "nothing" | "stop" => Some(Self::Nothing),
            "standby" | "rest" => Some(Self::Standby),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Nothing => "none",
            Self::Standby => "standby",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Nothing => "then nothing",
            Self::Standby => "then rest mode",
        }
    }
}

/// What was chosen for a run: how long, what to do afterwards, and the macro's own options.
#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct Plan {
    /// 0 = no limit
    pub(crate) limit_min: u32,
    pub(crate) after: After,
    /// Recordings only: how many times one run plays it (0 = until stopped or the time limit)
    pub(crate) repeat: u32,
    /// For each of the macro's options
    pub(crate) values: options::Values,
}

impl Plan {
    /// Reads `limit_min`, `after` and `repeat` from a JSON object, keeping `self` for missing fields.
    fn merged(self, v: &Value) -> Result<Self, String> {
        self.with(&RunOptions::from_json(v).map_err(|e| e.0)?)
    }

    /// The fields that differ from `default`, as `merged` reads them.
    fn changes(&self, default: &Self) -> Map<String, Value> {
        let mut m = Map::new();
        if self.limit_min != default.limit_min {
            m.insert("limit_min".into(), self.limit_min.into());
        }
        if self.after != default.after {
            m.insert("after".into(), self.after.as_str().into());
        }
        if self.repeat != default.repeat {
            m.insert("repeat".into(), self.repeat.into());
        }
        let values = self.values.iter().filter(|(k, v)| default.values.get(*k) != Some(*v));
        let values: options::Values = values.map(|(k, v)| (k.clone(), v.clone())).collect();
        if !values.is_empty() {
            m.insert("values".into(), values.into());
        }
        m
    }

    /// `self` with the fields `o` gives replaced, but for the values: `MacroDef::plan_with` knows their options.
    fn with(self, o: &RunOptions) -> Result<Self, String> {
        let after = match o.after.as_deref() {
            None => self.after,
            Some(s) => After::parse(s).ok_or_else(|| format!("after must be none or standby, not '{s}'"))?,
        };
        Ok(Self {
            limit_min: o.limit_min.map_or(self.limit_min, |m| m.round() as u32),
            after,
            repeat: o.repeat.map_or(self.repeat, |r| r as u32),
            values: self.values,
        })
    }
}

/// What makes a folder a macro.
const MACRO_FILE: &str = "macro.json";

/// What `"by"` says in the `macro.json` of one an AI wrote.
const BY_AI: &str = "ai";

/// Why a macro with a `script` does not run here.
#[cfg_attr(feature = "ai-chat", allow(dead_code))]
pub(crate) const NO_SCRIPTS: &str = "this macro runs in Pocketbox, which this PsConnector was built without";

#[derive(Clone, PartialEq)]
pub(crate) struct MacroDef {
    pub(crate) name: String,
    /// The macro's folder (None for an entry of a list file)
    pub(crate) dir: Option<PathBuf>,
    pub(crate) cmd: String,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) env: Vec<(String, String)>,
    /// A recording made with Record (`"recording"` instead of `"cmd"`), replayed by this program
    pub(crate) recording: Option<PathBuf>,
    /// The folder of a macro with a `"script"` instead, which this program runs in Pocketbox
    pub(crate) script: Option<PathBuf>,
    /// Its `macro.json` says that an AI wrote it; [`made_by_ai`] tells whether one may change it
    pub(crate) by_ai: bool,
    /// What the player chooses before a run
    pub(crate) options: Vec<options::Opt>,
    /// Its own limit, after-action and values
    pub(crate) plan: Plan,
}

impl MacroDef {
    /// What tells it from the others in the list, whatever its place: its folder, or its name in a list file.
    fn key(&self) -> String {
        self.dir.as_ref().map_or_else(|| self.name.clone(), |d| d.to_string_lossy().into_owned())
    }

    /// Its own plan with what `o` gives in its place.
    pub(crate) fn plan_with(&self, o: &RunOptions) -> Result<Plan, String> {
        let plan = self.plan.clone().with(o)?;
        let values = options::with(&self.options, &plan.values, &o.values)?;
        Ok(Plan { values, ..plan })
    }
}

/// The macro picked in the bar (`MacroDef::key`), in the settings.
const SELECTED_KEY: &str = "macro";

/// The options changed in the bar per macro (by `MacroDef::key`), in the settings: only what differs from the
/// macro's own `macro.json`, so a change there still counts for the rest.
const OPTIONS_KEY: &str = "macro_options";

/// Reads macros from each source: a folder holds one macro per subfolder (each with a `macro.json`),
/// a file is the older list form (`[{"name", "cmd", "cwd", ...}]`). Broken entries are skipped with a warning.
///
/// `macro.json`: `{"name": "...", "cmd": "python3 -u main.py", "env": {"K": "V"}, "limit_min": 60, "after": "standby"}`.
/// Only `cmd` is required. The macro runs in its own folder (relative paths in `cmd` work), and the
/// name defaults to the folder name, so a macro folder can be copied or moved as it is.
///
/// `added` are single macro folders elsewhere, added from the bar.
pub(crate) fn load_macros(sources: &[PathBuf], added: &[PathBuf]) -> Result<Vec<MacroDef>, String> {
    let mut list = Vec::new();
    for src in sources {
        if src.is_dir() {
            for dir in macro_folders(src)? {
                match read_macro(&dir) {
                    Ok(m) => list.push(m),
                    Err(e) => log::warn!("skipping {}: {e}", dir.display()),
                }
            }
        } else if src.is_file() {
            let text = std::fs::read_to_string(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
            let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: JSON error: {e}", src.display()))?;
            let entries = v.as_array().ok_or_else(|| format!("{} must be a JSON array", src.display()))?;
            for m in entries {
                match macro_def(m, None, None) {
                    Ok(m) => list.push(m),
                    Err(e) => log::warn!("skipping an entry in {}: {e}", src.display()),
                }
            }
        }
    }
    for dir in added {
        match read_macro(dir) {
            Ok(m) => list.push(m),
            Err(e) => log::warn!("skipping the added macro {}: {e}", dir.display()),
        }
    }
    if list.is_empty() {
        let at = sources.first().map(|p| p.display().to_string()).unwrap_or_default();
        return Err(format!(
            "no macros in {at}: choose Add macro… in this list, or another folder in Settings → Folders"
        ));
    }
    Ok(list)
}

/// The macro folders directly in `src`, by name.
fn macro_folders(src: &Path) -> Result<Vec<PathBuf>, String> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(src)
        .map_err(|e| format!("cannot read {}: {e}", src.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join(MACRO_FILE).is_file()) // follows symlinks to repositories
        .collect();
    dirs.sort();
    Ok(dirs)
}

/// The macro in the folder `dir`.
fn read_macro(dir: &Path) -> Result<MacroDef, String> {
    let text = std::fs::read_to_string(dir.join(MACRO_FILE)).map_err(|e| format!("{MACRO_FILE}: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{MACRO_FILE}: {e}"))?;
    let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut m = macro_def(&v, Some(&folder), Some(&dir.to_path_buf()))?;
    m.dir = Some(dir.to_path_buf());
    Ok(m)
}

/// What a chosen folder gives: itself when it is a macro, else the macros directly in it (maybe none).
fn macros_at(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let found = if dir.join(MACRO_FILE).is_file() { vec![dir.to_path_buf()] } else { macro_folders(dir)? };
    for d in &found {
        read_macro(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    Ok(found)
}

/// Whether `dir` is a macro an AI wrote, and so may be changed or deleted for it: a real folder with a real
/// `macro.json` that says so, never a link to one. That it is in the macros folder is for the caller to see to.
fn made_by_ai(dir: &Path) -> Result<(), String> {
    let (folder, file) = (dir.symlink_metadata(), dir.join(MACRO_FILE).symlink_metadata());
    let real = folder.is_ok_and(|m| m.is_dir()) && file.is_ok_and(|m| m.is_file());
    let text = real.then(|| std::fs::read_to_string(dir.join(MACRO_FILE)).ok()).flatten();
    let v: Option<Value> = text.and_then(|t| serde_json::from_str(&t).ok());
    let by_ai = v.is_some_and(|v| v["by"] == BY_AI);
    by_ai.then_some(()).ok_or_else(|| format!("{} is not a macro written by an AI", dir.display()))
}

/// Makes `dir` a macro that runs `cmd`. Never replaces a `macro.json`.
fn write_macro(dir: &Path, cmd: &str) -> Result<(), String> {
    use std::io::Write as _;
    let text = format!("{:#}\n", serde_json::json!({ "cmd": cmd }));
    std::fs::File::create_new(dir.join(MACRO_FILE))
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| format!("cannot write {MACRO_FILE}: {e}"))
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
}

/// What plays recordings and runs scripts. A test is another program, so it names a built one.
fn this_program() -> PathBuf {
    let named = std::env::var_os("PSCONNECTOR_TEST_PROGRAM").filter(|_| cfg!(test));
    named.map(Into::into).or_else(|| std::env::current_exe().ok()).unwrap_or_else(|| "psconnector-view".into())
}

/// The name of a macro's script: a Python file of its folder, not one elsewhere.
fn script_name(name: &str) -> Result<&str, String> {
    let plain = name.ends_with(".py") && !name.starts_with('.') && !name.contains(['/', '\\', ':']);
    plain.then_some(name).ok_or_else(|| format!("\"script\" is a Python file in the macro's folder, not {name}"))
}

/// One macro from its JSON. `folder` gives the default name and working folder (folder macros).
pub(crate) fn macro_def(m: &Value, folder_name: Option<&str>, folder: Option<&PathBuf>) -> Result<MacroDef, String> {
    let recording = m["recording"].as_str().map(|r| {
        let p = expand(r);
        match folder {
            Some(f) if p.is_relative() => f.join(p),
            _ => p,
        }
    });
    let script = match (m["script"].as_str(), folder) {
        (Some(name), Some(f)) => Some((script_name(name)?, f.clone())),
        (Some(_), None) => return Err("\"script\" needs a macro folder".into()),
        (None, _) => None,
    };
    let cmd = match (m["cmd"].as_str(), &recording, &script) {
        // one that says both is not to run outside by mistake
        (Some(_), _, Some(_)) => return Err("\"cmd\" and \"script\" exclude each other".into()),
        (Some(c), _, _) => c.to_string(),
        (None, _, Some((name, _))) => format!("(script {name} in Pocketbox)"),
        (None, Some(r), _) => format!("(recording {})", r.display()),
        (None, None, None) => return Err("\"cmd\" is missing".into()),
    };
    let name = m["name"].as_str().or(folder_name).ok_or("\"name\" is missing")?.to_string();
    let cwd = match m["cwd"].as_str() {
        Some(c) => {
            let p = expand(c);
            Some(match folder {
                Some(f) if p.is_relative() => f.join(p),
                _ => p,
            })
        }
        None => folder.cloned(),
    };
    // a recording is only played
    let options = if recording.is_none() { options::read(&m["options"]) } else { Ok(Vec::new()) };
    let options = options.map_err(|e| format!("macro '{name}': {e}"))?;
    let plan = Plan { values: options::defaults(&options), ..Plan::default() };
    Ok(MacroDef {
        dir: None,
        cmd,
        recording,
        script: script.map(|(_, folder)| folder),
        by_ai: m["by"] == BY_AI,
        cwd,
        env: m["env"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
                    .collect()
            })
            .unwrap_or_default(),
        options,
        plan: plan.merged(m).map_err(|e| format!("macro '{name}': {e}"))?,
        name,
    })
}

/// Next local time matching `HH:MM` (today or tomorrow), or `+MIN` minutes from now.
pub(crate) fn parse_start_time(text: &str) -> Result<(SystemTime, String), String> {
    let text = text.trim();
    let wait = if let Some(min) = text.strip_prefix('+') {
        let min: u64 = min.trim().parse().map_err(|_| "use HH:MM or +MINUTES")?;
        Duration::from_secs(min * 60)
    } else {
        let t = chrono::NaiveTime::parse_from_str(text, "%H:%M").map_err(|_| "use HH:MM or +MINUTES")?;
        let now = chrono::Local::now().naive_local();
        let mut at = now.date().and_time(t);
        if at <= now {
            at += chrono::TimeDelta::days(1);
        }
        (at - now).to_std().unwrap_or_default()
    };
    let at = SystemTime::now() + wait;
    let label = chrono::DateTime::<chrono::Local>::from(at).format("%m-%d %H:%M").to_string();
    Ok((at, label))
}

pub(crate) fn hms(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

pub(crate) struct Scheduled {
    pub(crate) index: usize,
    pub(crate) plan: Plan,
    pub(crate) at: SystemTime,
    pub(crate) label: String,
}

pub(crate) struct Running {
    pub(crate) name: String,
    pub(crate) child: Child,
    pub(crate) started: Instant,
    pub(crate) plan: Plan,
    pub(crate) deadline: Option<Instant>,
    /// When the time limit was reached (`should_stop` answers yes from then on)
    pub(crate) wind_down: Option<Instant>,
    /// The macro has asked `should_stop` at least once, so it gets the grace period
    pub(crate) cooperative: bool,
    pub(crate) manual_stop: bool,
    pub(crate) stop_sent: Option<Instant>,
}

/// How a macro run ended, for the caller to act on.
pub(crate) struct Ended {
    pub(crate) standby: bool,
}

/// A folder chosen to add that needs the player: a command to run, or an error to read.
pub(crate) struct Adding {
    pub(crate) dir: PathBuf,
    /// The command being typed; None when the folder cannot be added
    pub(crate) cmd: Option<String>,
    pub(crate) error: Option<String>,
}

pub(crate) struct Runner {
    pub(crate) macros: Result<Vec<MacroDef>, String>,
    /// Macro folders and list files, re-read by Reload list
    pub(crate) sources: Vec<PathBuf>,
    /// Macro folders added from the bar, wherever they are
    pub(crate) added: Vec<PathBuf>,
    /// The folder just chosen to add, set by the folder dialog
    pub(crate) chosen: Arc<Mutex<Option<PathBuf>>>,
    /// A chosen folder that is not a macro yet, or could not be added
    pub(crate) adding: Option<Adding>,
    pub(crate) port: u16,
    pub(crate) selected: usize,
    /// Limit and after-action set in the bar for the next run
    pub(crate) plan: Plan,
    /// `plan` was changed in the bar and is not kept yet (`keep_plan`)
    pub(crate) plan_edited: bool,
    /// What is under `OPTIONS_KEY`
    options: Map<String, Value>,
    /// Start-time text field in the bar
    pub(crate) at_text: String,
    pub(crate) scheduled: Option<Scheduled>,
    pub(crate) running: Option<Running>,
    pub(crate) log: Arc<Mutex<VecDeque<String>>>,
    pub(crate) last_exit: Option<String>,
    /// The list is to be read again once no macro runs or waits for its time
    stale: bool,
}

impl Runner {
    pub(crate) fn new(macros: Result<Vec<MacroDef>, String>, sources: Vec<PathBuf>, port: u16) -> Self {
        let mut r = Self {
            macros,
            sources,
            added: Vec::new(),
            chosen: Arc::default(),
            adding: None,
            port,
            selected: 0,
            plan: Plan::default(),
            plan_edited: false,
            options: Map::new(),
            at_text: String::new(),
            scheduled: None,
            running: None,
            log: Arc::new(Mutex::new(VecDeque::new())),
            last_exit: None,
            stale: false,
        };
        r.select(0);
        r
    }

    /// Selects a macro and loads its options into the bar: its own, with what was changed there before.
    pub(crate) fn select(&mut self, i: usize) {
        self.selected = i;
        if let Ok(list) = &self.macros
            && let Some(m) = list.get(i)
        {
            let changed = self.options.get(&m.key()).and_then(|c| RunOptions::from_json(c).ok());
            let plan = changed.and_then(|mut c| {
                c.values = options::fitting(&m.options, &c.values);
                m.plan_with(&c).ok()
            });
            self.plan = plan.unwrap_or_else(|| m.plan.clone());
        }
    }

    /// Selects the macro picked in the bar, also for the next start of the app.
    pub(crate) fn choose(&mut self, i: usize) {
        self.select(i);
        if let Some(key) = self.selected_key() {
            psconnector_protocol::settings::set(SELECTED_KEY, key.into());
        }
    }

    /// Takes up what was chosen in the bar last time: the options per macro, and the macro if it is still in
    /// the list.
    pub(crate) fn restore(&mut self) {
        if let Some(Value::Object(options)) = psconnector_protocol::settings::get(OPTIONS_KEY) {
            self.options = options;
        }
        let saved = psconnector_protocol::settings::get(SELECTED_KEY);
        self.select_key(saved.as_ref().and_then(Value::as_str));
    }

    /// Keeps the options set in the bar for the selected macro, also for the next start of the app.
    pub(crate) fn keep_plan(&mut self) {
        self.plan_edited = false;
        if self.note_plan() {
            psconnector_protocol::settings::set(OPTIONS_KEY, Value::Object(self.options.clone()));
        }
    }

    /// Puts the selected macro's changed options in `options`; false when they are there already.
    fn note_plan(&mut self) -> bool {
        let Some(m) = self.macros.as_ref().ok().and_then(|l| l.get(self.selected)) else { return false };
        let changes = self.plan.changes(&m.plan);
        if changes.is_empty() {
            return self.options.remove(&m.key()).is_some();
        }
        let changes = Value::Object(changes);
        self.options.insert(m.key(), changes.clone()) != Some(changes)
    }

    fn selected_key(&self) -> Option<String> {
        self.macros.as_ref().ok()?.get(self.selected).map(MacroDef::key)
    }

    /// Selects the macro with this key; the first one without it.
    fn select_key(&mut self, key: Option<&str>) {
        let at = |l: &Vec<MacroDef>| l.iter().position(|m| Some(m.key().as_str()) == key);
        self.select(self.macros.as_ref().ok().and_then(at).unwrap_or(0));
    }

    /// Reads the list again; the selected macro stays selected.
    pub(crate) fn reload(&mut self) {
        if self.running.is_none() && self.scheduled.is_none() {
            let key = self.selected_key();
            self.sources = crate::folders::macro_sources();
            self.added = crate::folders::added_macros();
            self.macros = load_macros(&self.sources, &self.added);
            self.select_key(key.as_deref());
            self.stale = false;
        } else {
            self.stale = true;
        }
    }

    /// Adds the macro in `dir`, or each one directly in it, to the list. They stay where they are. A folder
    /// without any asks for the command to run (`adding`).
    pub(crate) fn add(&mut self, dir: PathBuf) {
        self.adding = None;
        match macros_at(&dir) {
            Err(e) => self.adding = Some(Adding { dir, cmd: None, error: Some(e) }),
            Ok(found) if found.is_empty() => {
                self.adding = Some(Adding { dir, cmd: Some(String::new()), error: None });
            }
            Ok(found) => {
                let listed: Vec<PathBuf> = self.macros.iter().flatten().filter_map(|m| m.dir.clone()).collect();
                let new: Vec<_> = found.iter().filter(|d| !listed.iter().any(|l| same_folder(l, d))).cloned().collect();
                if !new.is_empty() {
                    let mut added = crate::folders::added_macros();
                    added.extend(new);
                    crate::folders::set_added_macros(&added);
                    self.reload();
                }
                let at = |m: &MacroDef| m.dir.as_deref().is_some_and(|d| same_folder(d, &found[0]));
                if let Some(i) = self.macros.as_ref().ok().and_then(|l| l.iter().position(at)) {
                    self.choose(i);
                }
            }
        }
    }

    /// Makes the folder in `adding` a macro with the command typed, and adds it.
    pub(crate) fn finish_adding(&mut self) {
        let Some(a) = &mut self.adding else { return };
        let Some(cmd) = a.cmd.as_deref().map(str::trim).filter(|c| !c.is_empty()) else { return };
        match write_macro(&a.dir, cmd) {
            Ok(()) => {
                let dir = a.dir.clone();
                self.add(dir);
            }
            Err(e) => a.error = Some(e),
        }
    }

    /// Whether the selected macro was added from the bar.
    pub(crate) fn selected_added(&self) -> Option<&PathBuf> {
        let dir = self.macros.as_ref().ok()?.get(self.selected)?.dir.as_ref()?;
        self.added.iter().find(|a| *a == dir)
    }

    /// Takes the selected macro off the list; its files stay.
    pub(crate) fn remove_selected(&mut self) {
        let Some(dir) = self.selected_added().cloned() else { return };
        let mut added = crate::folders::added_macros();
        added.retain(|a| *a != dir);
        crate::folders::set_added_macros(&added);
        self.reload();
    }

    /// Deletes the selected macro if it is a recording made with Record or was written by an AI (other macros may be
    /// whole repositories linked in, so they are left to the person). Returns what happened, for the bar.
    pub(crate) fn delete_selected(&mut self) -> Result<String, String> {
        if self.running.is_some() || self.scheduled.is_some() {
            return Err("stop or cancel the macro first".into());
        }
        let m = self.macros.as_ref().ok().and_then(|l| l.get(self.selected)).cloned().ok_or("no macro selected")?;
        let dir = match (&m.recording, &m.dir) {
            (_, Some(dir)) if m.by_ai => made_by_ai(dir).map(|()| dir.as_path())?,
            (Some(rec), _) => rec.parent().ok_or("recording has no folder")?,
            _ => return Err("only recordings and macros written by an AI can be deleted here".into()),
        };
        remove_folder(dir, &self.sources, files::delete)?;
        let msg = files::TRASH.map_or_else(|| "deleted".to_string(), |trash| format!("moved to the {trash}"));
        let index = self.selected;
        self.reload();
        let count = self.macros.as_ref().map(Vec::len).unwrap_or(0);
        self.select(index.min(count.saturating_sub(1)));
        log::info!("{}: {msg}", m.name);
        Ok(format!("{}: {msg}", m.name))
    }

    pub(crate) fn push_log(log: &Arc<Mutex<VecDeque<String>>>, line: String) {
        let mut l = log.lock().unwrap();
        l.push_back(line);
        while l.len() > LOG_LINES {
            l.pop_front();
        }
    }

    pub(crate) fn start(&mut self) {
        let (i, plan) = (self.selected, self.plan.clone());
        self.start_with(i, plan);
    }

    pub(crate) fn start_with(&mut self, index: usize, plan: Plan) {
        if let Some(m) = self.macros.as_ref().ok().and_then(|l| l.get(index)).cloned() {
            self.launch(m, plan, None);
        }
    }

    /// Runs `m` once as the player approved it for an AI. A script runs only while its files have this `digest`.
    #[cfg(feature = "ai-chat")]
    pub(crate) fn start_approved(&mut self, m: &MacroDef, plan: Plan, digest: Option<&str>) -> Result<(), String> {
        self.is_free()?;
        // the bar shows what runs
        if let Some(i) = self.macros.iter().flatten().position(|l| l.key() == m.key()) {
            self.select(i);
        }
        self.launch(m.clone(), plan, digest);
        let why = || self.log.lock().unwrap().back().cloned().unwrap_or_else(|| "failed to start".into());
        if self.running.is_some() { Ok(()) } else { Err(why()) }
    }

    /// Whether no macro runs or waits for its time, which an AI leaves alone.
    #[cfg(feature = "ai-chat")]
    pub(crate) fn is_free(&self) -> Result<(), String> {
        match (&self.running, &self.scheduled) {
            (Some(r), _) => Err(format!("The macro {} is running.", r.name)),
            (_, Some(s)) => Err(format!("The player scheduled a macro for {}.", s.label)),
            _ => Ok(()),
        }
    }

    fn launch(&mut self, m: MacroDef, plan: Plan, digest: Option<&str>) {
        if m.script.is_some() && cfg!(not(feature = "ai-chat")) {
            return Self::push_log(&self.log, NO_SCRIPTS.into());
        }
        // a recording is replayed by this same program, as its own process like any macro; so is a script run
        let this = || Command::new(this_program());
        let mut cmd = match (&m.script, &m.recording) {
            (Some(folder), _) => {
                let mut c = this();
                c.arg("--script").arg(folder);
                if let Some(digest) = digest {
                    c.arg("--approved").arg(digest);
                }
                c
            }
            (None, Some(rec)) => {
                let mut c = this();
                c.arg("--replay").arg(rec).arg("--repeat").arg(plan.repeat.to_string());
                c
            }
            (None, None) => shell_command(&m.cmd),
        };
        cmd.env(psconnector_protocol::PORT_ENV, self.port.to_string())
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // what a script's macro.json says is for the script in Pocketbox, never for the program that starts it
        if m.script.is_none() {
            if let Some(cwd) = &m.cwd {
                cmd.current_dir(cwd);
            }
            cmd.envs(m.env.iter().cloned());
        }
        cmd.env(options::ENV, Value::Object(plan.values.clone()).to_string());
        self.log.lock().unwrap().clear();
        match cmd.spawn() {
            Ok(mut child) => {
                for out in [
                    child.stdout.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                    child.stderr.take().map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                ]
                .into_iter()
                .flatten()
                {
                    let log = self.log.clone();
                    std::thread::spawn(move || {
                        for line in std::io::BufReader::new(out).lines().map_while(|l| l.ok()) {
                            Self::push_log(&log, line);
                        }
                    });
                }
                let limit = (plan.limit_min > 0).then(|| Duration::from_secs(u64::from(plan.limit_min) * 60));
                let laps = match (&m.recording, plan.repeat) {
                    (None, _) => String::new(),
                    (Some(_), 0) => ", until stopped".into(),
                    (Some(_), n) => format!(", {n}×"),
                };
                let note = match limit {
                    Some(_) => format!(" for {} min, {}", plan.limit_min, plan.after.label()),
                    None if plan.after == After::Standby => format!(", {}", plan.after.label()),
                    None => String::new(),
                };
                let chosen = options::line(&m.options, &plan.values, false);
                let chosen = if chosen.is_empty() { chosen } else { format!(" with {chosen}") };
                Self::push_log(&self.log, format!("▶ {} started{chosen}{laps}{note}", m.name));
                self.last_exit = None;
                let started = Instant::now();
                self.running = Some(Running {
                    name: m.name,
                    child,
                    started,
                    plan,
                    deadline: limit.map(|d| started + d),
                    wind_down: None,
                    cooperative: false,
                    manual_stop: false,
                    stop_sent: None,
                });
            }
            Err(e) => Self::push_log(&self.log, format!("failed to start: {e}")),
        }
    }

    /// Index of the first macro whose name equals or contains `name`
    pub(crate) fn find(&self, name: &str) -> Result<usize, String> {
        let list = self.macros.as_ref().map_err(|e| e.clone())?;
        list.iter()
            .position(|m| m.name == name)
            .or_else(|| list.iter().position(|m| m.name.contains(name)))
            .ok_or_else(|| format!("no macro named '{name}'"))
    }

    /// Runs a macro by name now, or schedules it when `at` is given. `opts` may override
    /// `limit_min`, `after` and the values of its options; what was changed in the bar does not count here.
    pub(crate) fn run_named(&mut self, name: &str, opts: &RunOptions, at: Option<&str>) -> Result<String, String> {
        if self.running.is_some() {
            return Err("another macro is already running".into());
        }
        let i = self.find(name)?;
        self.select(i);
        let chosen = self.macros.as_ref().ok().and_then(|l| l.get(i)).ok_or("no macro selected")?;
        let plan = chosen.plan_with(opts)?;
        if let Some(at) = at {
            return self.schedule(i, plan, at);
        }
        self.scheduled = None;
        self.start_with(i, plan);
        if self.running.is_none() {
            return Err(self.log.lock().unwrap().back().cloned().unwrap_or_else(|| "failed to start".into()));
        }
        Ok("started".into())
    }

    pub(crate) fn schedule(&mut self, index: usize, plan: Plan, at: &str) -> Result<String, String> {
        let (when, label) = parse_start_time(at)?;
        let name = self.macros.as_ref().ok().and_then(|l| l.get(index)).map(|m| m.name.clone()).unwrap_or_default();
        Self::push_log(&self.log, format!("⏰ {name} scheduled for {label}"));
        self.scheduled = Some(Scheduled { index, plan, at: when, label: label.clone() });
        Ok(format!("scheduled for {label}"))
    }

    /// Schedules the macro selected in the bar at the time typed in the bar.
    pub(crate) fn schedule_selected(&mut self) {
        let (i, plan, at) = (self.selected, self.plan.clone(), self.at_text.clone());
        if let Err(e) = self.schedule(i, plan, &at) {
            Self::push_log(&self.log, format!("schedule: {e}"));
        }
    }

    pub(crate) fn cancel_schedule(&mut self) {
        if self.scheduled.take().is_some() {
            Self::push_log(&self.log, "⏰ schedule cancelled".into());
        }
    }

    /// Asked by the macro through the command port: true once its time limit is up.
    pub(crate) fn should_stop(&mut self) -> bool {
        match self.running.as_mut() {
            Some(r) => {
                r.cooperative = true;
                r.wind_down.is_some() || r.stop_sent.is_some()
            }
            None => false,
        }
    }

    /// Status as JSON (for the command port and MCP)
    pub(crate) fn status_json(&self, lines: usize) -> Value {
        let log: Vec<String> = {
            let l = self.log.lock().unwrap();
            l.iter().skip(l.len().saturating_sub(lines)).cloned().collect()
        };
        let r = self.running.as_ref();
        serde_json::json!({
            "running": r.map(|r| r.name.clone()),
            "elapsed_sec": r.map(|r| r.started.elapsed().as_secs()),
            "limit_min": r.map(|r| r.plan.limit_min).filter(|m| *m > 0),
            "left_sec": r.and_then(|r| r.deadline).map(|d| d.saturating_duration_since(Instant::now()).as_secs()),
            "after": r.map(|r| r.plan.after.as_str()),
            "values": r.map(|r| &r.plan.values).filter(|v| !v.is_empty()),
            "winding_down": r.is_some_and(|r| r.wind_down.is_some()),
            "stopping": r.is_some_and(|r| r.stop_sent.is_some()),
            "scheduled": self.scheduled.as_ref().map(|s| serde_json::json!({
                "name": self.macros.as_ref().ok().and_then(|l| l.get(s.index)).map(|m| m.name.clone()),
                "at": s.label,
                "in_sec": s.at.duration_since(SystemTime::now()).unwrap_or_default().as_secs(),
                "limit_min": s.plan.limit_min,
                "after": s.plan.after.as_str(),
                "values": s.plan.values,
            })),
            "last_exit": self.last_exit,
            "log": log,
        })
    }

    pub(crate) fn list_json(&self) -> Value {
        match &self.macros {
            Ok(list) => serde_json::json!(
                list.iter()
                    .map(|m| serde_json::json!({
                        "name": m.name, "cmd": m.cmd, "limit_min": m.plan.limit_min, "after": m.plan.after.as_str(),
                        "by_ai": m.by_ai, "options": m.options.iter().map(options::Opt::to_json).collect::<Vec<_>>()
                    }))
                    .collect::<Vec<_>>()
            ),
            Err(e) => serde_json::json!({"error": e}),
        }
    }

    /// Manual stop (■ Stop, macro_stop): also cancels a pending schedule. The after-action is skipped.
    pub(crate) fn stop(&mut self) {
        self.cancel_schedule();
        if let Some(r) = self.running.as_mut() {
            r.manual_stop = true;
        }
        self.interrupt_running();
    }

    pub(crate) fn interrupt_running(&mut self) {
        if let Some(r) = self.running.as_mut().filter(|r| r.stop_sent.is_none()) {
            interrupt(&mut r.child);
            r.stop_sent = Some(Instant::now());
            Self::push_log(&self.log, "■ stop signal sent".into());
        }
    }

    /// Called every frame: starts a scheduled macro when its time comes, enforces the time limit,
    /// kills the process 3 s after a stop signal and reports when it ended.
    pub(crate) fn poll(&mut self) -> Option<Ended> {
        if self.running.is_none() {
            if self.scheduled.as_ref().is_some_and(|s| SystemTime::now() >= s.at) {
                let s = self.scheduled.take()?;
                self.start_with(s.index, s.plan);
            } else if self.stale {
                self.reload();
            }
            return None;
        }
        let r = self.running.as_mut()?;
        if r.wind_down.is_none() && r.deadline.is_some_and(|d| Instant::now() >= d) {
            r.wind_down = Some(Instant::now());
            let how = if r.cooperative { "asking the macro to finish" } else { "stopping" };
            Self::push_log(&self.log, format!("⏱ time limit reached, {how}"));
        }
        // a macro that polls should_stop gets GRACE to wrap up; others are interrupted right away
        if r.stop_sent.is_none() && r.wind_down.is_some_and(|w| !r.cooperative || w.elapsed() > GRACE) {
            self.interrupt_running();
        }
        let r = self.running.as_mut()?;
        if let Some(t) = r.stop_sent
            && t.elapsed() > Duration::from_secs(3)
        {
            let _ = r.child.kill();
        }
        match r.child.try_wait() {
            Ok(Some(status)) => {
                let how = match status.code() {
                    Some(0) => "exited normally".to_string(),
                    Some(c) => format!("exit code {c}"),
                    None => "killed by signal".to_string(),
                };
                let how = if r.wind_down.is_some() { format!("{how} (time limit)") } else { how };
                let standby = r.plan.after == After::Standby && !r.manual_stop;
                Self::push_log(&self.log, format!("{} {how}{}", r.name, if standby { ", → rest mode" } else { "" }));
                self.last_exit = Some(how);
                self.running = None;
                Some(Ended { standby })
            }
            _ => None,
        }
    }

    pub(crate) fn shutdown(&mut self) {
        self.stop();
        let t0 = Instant::now();
        while self.running.is_some() && t0.elapsed() < Duration::from_secs(4) {
            self.poll();
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Deletes a macro's folder with `delete`. Refuses anything that is not a real folder directly inside one of
/// the macro folders, so a linked repository is never touched.
fn remove_folder(
    dir: &std::path::Path,
    sources: &[PathBuf],
    delete: impl FnOnce(&std::path::Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} is a link, not a macro's own folder; remove it yourself", dir.display()));
    }
    let parent = dir.parent().and_then(|p| p.canonicalize().ok());
    let inside = sources.iter().filter_map(|s| s.canonicalize().ok()).any(|s| Some(&s) == parent.as_ref());
    if !inside {
        return Err(format!("{} is not in a macro folder; remove it yourself", dir.display()));
    }
    delete(dir).map_err(|e| format!("cannot delete: {e}"))
}

/// Installs parts by their names for macros that run in Pocketbox.
#[cfg(feature = "ai-chat")]
pub(crate) fn install(names: &[String], active: &(dyn Fn() -> bool + Sync)) -> anyhow::Result<()> {
    let host = parts::Host { stop: &|| !active(), say: &|line| log::info!("{line}") };
    Ok(parts::machine(&parts::named(names)?, script::PORT, host)?.stop()?)
}

/// Runs the macro command line through the system shell.
pub(crate) fn shell_command(line: &str) -> Command {
    crate::platform::process::shell_command(line)
}

/// Asks the macro to clean up and exit (SIGINT, KeyboardInterrupt in Python), or ends it where that
/// cannot be asked.
pub(crate) fn interrupt(child: &mut Child) {
    crate::platform::process::interrupt(child)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A folder chosen in the bar can be a macro, hold several, or become one with a command.
    #[test]
    fn a_chosen_folder_gives_its_macros() {
        let root = std::env::temp_dir().join(format!("psconnector-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (one, two, plain) = (root.join("set/one"), root.join("set/two"), root.join("plain"));
        for d in [&one, &two, &plain] {
            std::fs::create_dir_all(d).unwrap();
        }
        write_macro(&one, "python3 one.py").unwrap();
        write_macro(&two, "python3 two.py").unwrap();
        assert_eq!(macros_at(&one).unwrap(), std::slice::from_ref(&one));
        assert_eq!(macros_at(&root.join("set")).unwrap(), [one.clone(), two.clone()]);
        assert!(macros_at(&plain).unwrap().is_empty());
        assert!(write_macro(&one, "other").is_err(), "a macro.json is never replaced");

        // an added macro shows after the folder's own, runs in its own folder, and a missing one is skipped
        let list = load_macros(&[root.join("empty")], &[two.clone(), root.join("gone")]).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].name.as_str(), list[0].cwd.as_ref()), ("two", Some(&two)));

        // a folder without a macro asks for its command and changes nothing by itself
        let mut r = Runner::new(Ok(Vec::new()), Vec::new(), 0);
        r.add(plain.clone());
        assert!(r.adding.as_ref().is_some_and(|a| a.cmd.is_some() && a.error.is_none()));
        assert!(!plain.join(MACRO_FILE).exists());
        std::fs::write(two.join(MACRO_FILE), "not json").unwrap();
        r.add(two.clone());
        assert!(r.adding.as_ref().is_some_and(|a| a.cmd.is_none() && a.error.is_some()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn runner_with(cmd: &str, after: &str) -> Runner {
        let list = vec![MacroDef {
            dir: None,
            name: "test macro".into(),
            cmd: cmd.into(),
            recording: None,
            script: None,
            by_ai: false,
            cwd: None,
            env: Vec::new(),
            options: Vec::new(),
            plan: Plan::default().merged(&serde_json::json!({"limit_min": 5, "after": after})).unwrap(),
        }];
        Runner::new(Ok(list), Vec::new(), 0)
    }

    /// The list is sorted by folder, so the choice must not depend on a macro's place in it.
    #[test]
    fn the_chosen_macro_stays_chosen_when_the_list_changes() {
        let root = std::env::temp_dir().join(format!("psconnector-choice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let make = |name: &str| {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join(MACRO_FILE), r#"{"cmd": "true"}"#).unwrap();
        };
        make("b");
        make("c");
        let sources = vec![root.clone()];
        let mut r = Runner::new(load_macros(&sources, &[]), sources.clone(), 0);
        r.select(1);
        let key = r.selected_key();
        make("a");
        r.macros = load_macros(&sources, &[]);
        r.select_key(key.as_deref());
        assert_eq!((r.selected, r.selected_key()), (2, key.clone()));
        std::fs::remove_dir_all(root.join("c")).unwrap();
        r.macros = load_macros(&sources, &[]);
        r.select_key(key.as_deref());
        assert_eq!(r.selected, 0, "the first one when it is gone");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn options_changed_in_the_bar_stay_with_their_macro() {
        let mut r = runner_with("true", "standby");
        let Ok(list) = &mut r.macros else { unreachable!() };
        list.push(MacroDef { name: "other".into(), ..list[0].clone() });
        r.plan.limit_min = 90;
        assert!(r.note_plan());
        assert!(!r.note_plan(), "nothing new to write");
        r.select(1);
        assert_eq!(r.plan.limit_min, 5, "the other macro keeps its own");
        r.select(0);
        assert_eq!((r.plan.limit_min, r.plan.after), (90, After::Standby));
        // a new default in macro.json counts for what was not changed in the bar
        if let Ok(list) = &mut r.macros {
            list[0].plan.after = After::Nothing;
        }
        r.select(0);
        assert_eq!((r.plan.limit_min, r.plan.after), (90, After::Nothing));
        r.plan.limit_min = 5;
        assert!(r.note_plan());
        assert!(r.options.is_empty(), "back to its own: nothing kept");
    }

    /// What is chosen for a macro's own options is kept as long as it fits, and reaches the macro.
    #[test]
    fn a_macro_gets_what_was_chosen_for_it() {
        let def = |max: u32| {
            let options = serde_json::json!([{"key": "king", "max": max}, {"key": "stop", "default": true}]);
            let cmd = "echo got $PSCONNECTOR_OPTIONS";
            macro_def(&serde_json::json!({"name": "carve", "cmd": cmd, "options": options}), None, None).unwrap()
        };
        let mut r = Runner::new(Ok(vec![def(9)]), Vec::new(), 0);
        r.plan.values.insert("king".into(), 7.into());
        assert!(r.note_plan());
        r.select(0);
        assert_eq!(r.plan.values["king"], 7);
        let given = RunOptions { values: r.plan.values.clone(), ..RunOptions::default() };
        r.start();
        let said = |r: &mut Runner| {
            let end = Instant::now() + Duration::from_secs(10);
            while !r.log.lock().unwrap().iter().any(|l| l.starts_with("got ")) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            while r.running.is_some() && Instant::now() < end {
                r.poll();
                std::thread::sleep(Duration::from_millis(10));
            }
            r.log.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n")
        };
        let log = said(&mut r);
        assert!(log.contains("started with king 7 · stop") && log.contains(r#"got {"king":7,"stop":true}"#), "{log}");
        // one started by name has its own values but for those given
        assert!(r.run_named("carve", &RunOptions::default(), None).is_ok());
        assert!(said(&mut r).contains(r#""king":0"#));
        assert!(
            r.run_named("carve", &RunOptions { values: options::defaults(&def(9).options), ..given.clone() }, None)
                .is_ok()
        );
        said(&mut r);
        // the macro was changed: 7 is too many now
        r.macros = Ok(vec![def(5)]);
        r.select(0);
        assert_eq!(r.plan.values["king"], 0);
        assert!(r.run_named("carve", &given, None).unwrap_err().contains("0 to 5"));
    }

    /// The bar deletes what an AI wrote, and nothing that only says so.
    #[test]
    fn a_macro_by_an_ai_is_told_from_a_link_and_the_players_own() {
        let root = std::env::temp_dir().join(format!("psconnector-by-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let make = |name: &str, json: &str| {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join(MACRO_FILE), json).unwrap();
        };
        make("macros/ai", r#"{"script": "main.py", "by": "ai"}"#);
        make("macros/own", r#"{"cmd": "true"}"#);
        make("repo", r#"{"cmd": "true", "by": "ai"}"#);
        std::os::unix::fs::symlink(root.join("repo"), root.join("macros/linked")).unwrap();
        let sources = vec![root.join("macros")];
        let mut r = Runner::new(load_macros(&sources, &[]), sources, 0);
        for (i, name) in ["ai", "linked", "own"].into_iter().enumerate() {
            assert_eq!(r.macros.as_ref().unwrap()[i].name, name);
            assert_eq!(made_by_ai(&root.join("macros").join(name)).is_ok(), name == "ai");
        }
        for i in [1, 2] {
            r.selected = i;
            assert!(r.delete_selected().is_err());
        }
        // since the list was read, the folder became the player's
        make("macros/ai", r#"{"cmd": "true"}"#);
        r.selected = 0;
        assert!(r.delete_selected().unwrap_err().contains("not a macro written by an AI"));
        assert!(root.join("repo").join(MACRO_FILE).is_file() && root.join("macros/own").is_dir());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_recording_folders_inside_the_macro_folder_are_removed() {
        let base = std::env::temp_dir().join(format!("psconnector-del-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (macros, repo) = (base.join("macros"), base.join("repo"));
        for d in [macros.join("Run"), repo.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&repo, macros.join("linked")).unwrap();
        let sources = vec![macros.clone()];
        let never = |dir: &std::path::Path| -> std::io::Result<()> { panic!("deletes {}", dir.display()) };
        let err = remove_folder(&macros.join("linked"), &sources, never).unwrap_err();
        assert!(err.contains("link"), "{err}");
        assert!(repo.is_dir(), "a linked repository is never touched");
        assert!(remove_folder(&repo, &sources, never).unwrap_err().contains("not in a macro folder"));
        remove_folder(&macros.join("Run"), &sources, |dir| std::fs::remove_dir_all(dir)).unwrap();
        assert!(!macros.join("Run").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    fn wait_end(r: &mut Runner) -> Ended {
        let t0 = Instant::now();
        loop {
            if let Some(e) = r.poll() {
                return e;
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "macro did not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn macros_from_folders() {
        let root = std::env::temp_dir().join(format!("psconnector-macros-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dir, json) in [
            ("b-farm", r#"{"cmd": ".venv/bin/python -u farm.py", "limit_min": 30, "after": "standby"}"#),
            ("a-walk", r#"{"name": "Menu walk", "cmd": "python3 walk.py", "cwd": "sub"}"#),
            ("broken", r#"{"name": "no cmd"}"#),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("macro.json"), json).unwrap();
        }
        std::fs::create_dir_all(root.join("not-a-macro")).unwrap();
        let list = load_macros(std::slice::from_ref(&root), &[]).unwrap();
        let names: Vec<_> = list.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Menu walk", "b-farm"], "sorted by folder, name defaults to the folder");
        assert_eq!(list[0].cwd.as_deref(), Some(root.join("a-walk").join("sub").as_path()));
        assert_eq!(list[1].cwd.as_deref(), Some(root.join("b-farm").as_path()));
        assert_eq!((list[1].plan.limit_min, list[1].plan.after), (30, After::Standby));
        assert!(load_macros(&[root.join("missing")], &[]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_script_is_a_file_of_its_folder() {
        let folder = PathBuf::from("/macros/lap");
        let def = |v: Value, folder: Option<&PathBuf>| macro_def(&v, Some("lap"), folder);
        let m = def(serde_json::json!({"script": "main.py"}), Some(&folder)).unwrap();
        assert_eq!(m.script.as_ref(), Some(&folder));
        for bad in ["../main.py", "/bin/main.py", "a\\main.py", "C:main.py", ".main.py", "main.sh"] {
            assert!(def(serde_json::json!({"script": bad}), Some(&folder)).is_err(), "{bad}");
        }
        assert!(def(serde_json::json!({"script": "main.py"}), None).is_err());
        assert!(def(serde_json::json!({"script": "main.py", "cmd": "rm"}), Some(&folder)).is_err());
    }

    #[test]
    fn plan_from_json() {
        let p = Plan::default().merged(&serde_json::json!({"limit_min": 90, "after": "standby"})).unwrap();
        assert_eq!((p.limit_min, p.after), (90, After::Standby));
        let kept = p.clone().merged(&serde_json::json!({})).unwrap();
        assert_eq!((kept.limit_min, kept.after), (90, After::Standby));
        assert!(p.clone().merged(&serde_json::json!({"after": "later"})).is_err());
        assert!(p.merged(&serde_json::json!({"limit_min": -1})).is_err());
    }

    #[test]
    fn start_time_parsing() {
        let (at, _) = parse_start_time("+30").unwrap();
        let wait = at.duration_since(SystemTime::now()).unwrap().as_secs();
        assert!((1795..=1800).contains(&wait));
        let (at, _) = parse_start_time("03:15").unwrap();
        assert!(at.duration_since(SystemTime::now()).unwrap() <= Duration::from_secs(24 * 3600));
        assert!(parse_start_time("3pm").is_err());
    }

    #[test]
    fn limit_stops_a_macro_that_never_asks_and_then_rests() {
        let mut r = runner_with("sleep 30", "standby");
        r.start();
        assert_eq!(r.plan.limit_min, 5);
        r.running.as_mut().unwrap().deadline = Some(Instant::now());
        let end = wait_end(&mut r);
        assert!(end.standby);
        assert!(r.last_exit.as_deref().unwrap().contains("time limit"));
    }

    #[test]
    fn cooperative_macro_gets_grace_and_is_told_to_stop() {
        let mut r = runner_with("sleep 30", "none");
        r.start();
        assert!(!r.should_stop());
        r.running.as_mut().unwrap().deadline = Some(Instant::now());
        assert!(r.poll().is_none());
        let run = r.running.as_ref().unwrap();
        assert!(run.wind_down.is_some() && run.stop_sent.is_none(), "should wait for the macro, not interrupt");
        assert!(r.should_stop());
        // grace over → interrupted
        r.running.as_mut().unwrap().wind_down = Some(Instant::now() - GRACE - Duration::from_secs(1));
        assert!(!wait_end(&mut r).standby);
    }

    #[test]
    fn manual_stop_skips_rest_mode_and_cancels_schedule() {
        let mut r = runner_with("sleep 30", "standby");
        r.start();
        r.stop();
        assert!(!wait_end(&mut r).standby);
        r.at_text = "+10".into();
        r.schedule_selected();
        assert!(r.scheduled.is_some());
        r.stop();
        assert!(r.scheduled.is_none());
    }

    #[test]
    fn scheduled_macro_starts_when_due() {
        let mut r = runner_with("true", "none");
        r.at_text = "+10".into();
        r.schedule_selected();
        assert!(r.poll().is_none() && r.running.is_none());
        r.scheduled.as_mut().unwrap().at = SystemTime::now();
        assert!(r.poll().is_none());
        assert!(r.running.is_some(), "should have started");
        assert!(!wait_end(&mut r).standby);
    }
}

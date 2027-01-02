//! Commands: one JSON object per line. The key that names a command is looked for in a fixed order, so an
//! object with several command keys means the first one in [`Command::parse`].

use psconnector::{Button, TOUCHPAD_SIZE, VideoCodec, VideoRange};
use serde_json::{Map, Value, json};

/// A command line that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadCommand(pub String);

impl std::fmt::Display for BadCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BadCommand {}

fn bad<T>(msg: impl Into<String>) -> Result<T, BadCommand> {
    Err(BadCommand(msg.into()))
}

/// Default hold for `tap`, in seconds.
pub const TAP_HOLD: f64 = 0.08;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ButtonAction {
    /// Press, wait `hold` seconds, release; the reply comes after the release.
    Tap {
        hold: f64,
    },
    Press,
    Release,
}

/// `ocr` region.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OcrRegion {
    /// `[x, y, w, h]` in frame pixels
    Pixels([u32; 4]),
    /// `[x0, y0, x1, y1]` as fractions of the frame (`"rel": true`), so it does not depend on the quality
    Fractions([f64; 4]),
    /// `[]`: the whole frame
    Whole,
}

/// `input_bench`: repeatable, normally invisible input load for measuring the input queue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputBench {
    pub seconds: f64,
    pub interval_ms: u64,
    pub burst: usize,
    /// Stick deflection; the default stays below the console's dead zone
    pub amplitude: f32,
}

/// Overrides for a macro run's time limit, after-action and repeat count. Also read from `macro.json`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunOptions {
    /// Minutes, 0 = no limit
    pub limit_min: Option<f64>,
    /// `none` or `standby` (checked by the macro runner)
    pub after: Option<String>,
    /// Recordings: plays per run, 0 = until stopped
    pub repeat: Option<u64>,
    /// For the macro's own options, by key (checked by the macro runner)
    pub values: Map<String, Value>,
}

impl RunOptions {
    /// Reads `limit_min`, `after`, `repeat` and `values` from an object; missing (or null) fields stay `None`.
    pub fn from_json(v: &Value) -> Result<Self, BadCommand> {
        let limit_min = match &v["limit_min"] {
            Value::Null => None,
            n => match n.as_f64().filter(|n| *n >= 0.0) {
                Some(n) => Some(n),
                None => return bad("limit_min must be a number of minutes"),
            },
        };
        let repeat = match &v["repeat"] {
            Value::Null => None,
            n => match n.as_u64() {
                Some(n) => Some(n),
                None => return bad("repeat must be a whole number (0 = until stopped)"),
            },
        };
        Ok(Self { limit_min, after: v["after"].as_str().map(str::to_string), repeat, values: values(v.get("values"))? })
    }

    fn write(&self, m: &mut Map<String, Value>) {
        if let Some(v) = self.limit_min {
            m.insert("limit_min".into(), v.into());
        }
        if let Some(v) = &self.after {
            m.insert("after".into(), v.clone().into());
        }
        if let Some(v) = self.repeat {
            m.insert("repeat".into(), v.into());
        }
        if !self.values.is_empty() {
            m.insert("values".into(), self.values.clone().into());
        }
    }
}

fn values(v: Option<&Value>) -> Result<Map<String, Value>, BadCommand> {
    match v {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(values)) => Ok(values.clone()),
        _ => bad("values must be an object of an option's key and its value"),
    }
}

/// `picture`: change the display adjustment.
#[derive(Clone, Debug, PartialEq)]
pub enum PictureChange {
    /// Only these values (`{"shadows": 0.5, ...}`)
    Values(Map<String, Value>),
    /// A named preset (built-in or saved)
    Preset(String),
    /// Change nothing, only report
    Report,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// `{"button":"cross","action":"tap|press|release","hold":0.08}`
    Button { button: Button, action: ButtonAction },
    /// `{"stick":"left|right","x":0,"y":-1}` (up is negative)
    Stick { right: bool, x: f32, y: f32 },
    /// `{"touch":0,"down":true,"x":960,"y":540}`: a finger on the touchpad ([`TOUCHPAD_SIZE`])
    Touch { id: u8, down: bool, x: u16, y: u16 },
    /// `{"swipe":[x0,y0,x1,y1],"ms":300}`: one finger moved across the touchpad; the reply comes when done
    Swipe { from: (f64, f64), to: (f64, f64), ms: f64 },
    /// `{"release_all":true}`
    ReleaseAll,
    /// `{"frame":true}`: reply `ok W H BYTES` and then the RGB bytes. `{"frame":[x,y,w,h]}`: only that part, in
    /// 1280 × 720 coordinates whatever the stream's size, in the stream's own pixels
    Frame { region: Option<[u32; 4]> },
    /// `{"thumb":[x0,y0,x1,y1]}` (fractions; `true` = whole frame): the screen at checkpoint size, like `frame`
    Thumb { region: Option<[f64; 4]> },
    /// `{"ocr":[x,y,w,h],"scale":2}`: reply `ok ["line", ...]`
    Ocr { region: OcrRegion, scale: f32 },
    /// `{"snap":"path.png"}`: the decoded frame
    Snap(String),
    /// `{"screen_snap":"path.png"}`: the window as drawn, picture adjustment included
    ScreenSnap(String),
    /// `{"picture_snap":"path.png"}`: the decoded frame with the picture adjustment applied
    PictureSnap(String),
    /// `{"play":"recording.json"}`: plays an old-style recording (a list of timed events)
    Play(String),
    /// `{"stop":true}`: stops `play` and `input_bench`
    Stop,
    /// `{"input_bench":{"seconds":12,"interval_ms":10,"burst":4,"amplitude":0.01}}`
    InputBench(InputBench),
    /// `{"latency_probe":"right","back":"left","count":10}`: taps the button, times how long until a decoded
    /// frame shows the change, taps `back` to undo it; reply `ok {JSON}` with the times. For a screen where the
    /// button moves something visible and harmless (the home screen's row of games).
    LatencyProbe { button: Button, back: Button, count: usize },
    /// `{"status":true}`: reply `ok playing` or `ok idle`
    Status,
    /// `{"osd":"text"}`: text in the top-left of the window
    Osd(String),
    /// `{"standby":true}`: rest mode
    Standby,
    /// `{"macros":true,"reload":true}`: reply `ok [JSON]`
    Macros { reload: bool },
    /// `{"macro_run":"name","limit_min":60,"after":"standby","at":"23:00"}` (all but the name optional)
    MacroRun { name: String, options: RunOptions, at: Option<String> },
    /// `{"quality":"low|720p|1080p"}` reconnects at that quality; `""` (`None`) only reports. Reply `ok {JSON}`
    Quality(Option<String>),
    /// `{"video_codec":"h264|h265|h265-hdr"}`; `""` (`None`) only reports
    VideoCodec(Option<VideoCodec>),
    /// `{"video_range":"auto|limited|full"}`; `""` (`None`) only reports
    VideoRange(Option<VideoRange>),
    /// `{"picture_save":"name"}`: saves the current picture adjustment and range as a preset
    PictureSave(String),
    /// `{"picture_delete":"name"}`
    PictureDelete(String),
    /// `{"picture":{...}}` / `{"picture":"preset"}` / `{"picture":""}`: reply `ok {current values}`
    Picture(PictureChange),
    /// `{"settings":true}`: reply `ok [{"name","about","value",...}]`, every setting and what it can be.
    /// `{"settings":{"picture.shadows":0.5}}` changes some and keeps them; reply `ok {"changed","reconnecting"}`
    Settings(Map<String, Value>),
    /// `{"should_stop":true}`: reply `ok yes` once the macro's time limit is up, else `ok no`
    ShouldStop,
    /// `{"macro_stop":true}`: also cancels a schedule
    MacroStop,
    /// `{"macro_status":true,"lines":10}`: reply `ok {JSON}`
    MacroStatus { lines: usize },
    /// `{"macro_read":"name","file":"main.py"}`: reply `ok {"file","text"}`, or `{"file","png"}` in Base64 for a
    /// picture; without `file` `ok {"macro.json","files","other_files"}`. `{"macro_read":""}`: reply `ok {"guide"}`,
    /// how a macro is written
    MacroRead { name: String, file: Option<String> },
    /// `{"macro_save":"name","script":"Python","about":"...","needs":["text"],"limit_min":30,"options":[...]}`: makes a
    /// macro, or changes one an AI made; what is left out stays. Reply `ok {"name","new"}`
    MacroSave {
        name: String,
        script: String,
        about: Option<String>,
        needs: Option<Vec<String>>,
        limit_min: Option<u32>,
        options: Option<Value>,
    },
    /// `{"macro_delete":"name"}`: one an AI made, to the trash. Reply `ok {"name","deleted"}`
    MacroDelete(String),
    /// `{"macro_test":"name","recording":3,"values":{"count":2}}`: tries an AI's macro against a recording of the current game (the newest
    /// if not given); nothing reaches the PS5, and the reply comes when it ended:
    /// `ok {"passed","result","printed","recording"}`, with `at` and `png` (the screen there) if it did not pass
    MacroTest { name: String, recording: Option<u64>, values: Map<String, Value> },
    /// `{"guide_context":true}`: reply `ok {JSON}`, what the guide panel knows (game, place, page, notes)
    GuideContext,
    /// `{"guide_open":"https://..."}`: opens a web address in the guide panel
    GuideOpen(String),
    /// `{"guide_search":"words"}`: searches the guide's search site (the game's name is added)
    GuideSearch(String),
    /// `{"guide_docs":true}`: reply `ok ["name", ...]`, the current game's Markdown documents
    GuideDocs,
    /// `{"guide_doc_read":"name"}`: reply `ok {"name","text"}`
    GuideDocRead(String),
    /// `{"guide_doc_write":"name","text":"Markdown"}`: creates or replaces a document
    GuideDocWrite { name: String, text: String },
    /// `{"guide_doc_append":"name","text":"Markdown"}`: adds text at a document's end (made if there is none)
    GuideDocAppend { name: String, text: String },
    /// `{"guide_doc_check":"name","item":0,"checked":true}`: ticks or clears checklist item `item` (0 is the
    /// first); without `checked` it turns it. Reply `ok checked` / `ok unchecked`
    GuideDocCheck { name: String, item: usize, checked: Option<bool> },
    /// `{"guide_bookmarks":true}`: reply `ok [{"title","url"}]`, the current game's bookmarks
    GuideBookmarks,
    /// `{"guide_bookmark_add":"https://...","title":"Map"}`: keeps a page for the current game (`""`: the page
    /// shown)
    GuideBookmarkAdd { url: String, title: String },
    /// `{"guide_bookmark_remove":"address or title"}`
    GuideBookmarkRemove(String),
    /// `{"guide_suggest_game":"name","confidence":0.8}`: an AI's suggestion of the game, which the player
    /// confirms in the panel; it never sets the game
    GuideSuggestGame { name: String, confidence: f32 },
    /// `{"guide_set_place":"text","confidence":0.8}`: where the player is, as recognised by an AI
    GuideSetPlace { place: String, confidence: f32 },
}

/// A touchpad point from coordinates that may be off the pad or fractional.
pub fn touch_point(x: f64, y: f64) -> (u16, u16) {
    let (w, h) = TOUCHPAD_SIZE;
    let c = |v: f64, max: u16| v.round().clamp(0.0, f64::from(max - 1)) as u16;
    (c(x, w), c(y, h))
}

fn numbers(v: &Value) -> Vec<f64> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default()
}

impl Command {
    /// Reads one command line.
    pub fn parse_line(line: &str) -> Result<Self, BadCommand> {
        let m: Value = serde_json::from_str(line).map_err(|_| BadCommand("not JSON".into()))?;
        Self::parse(&m)
    }

    pub fn parse(m: &Value) -> Result<Self, BadCommand> {
        let string = |key: &str| m[key].as_str().map(str::to_string);
        let has = |key: &str| m.get(key).is_some();
        if let Some(name) = m["button"].as_str() {
            let Some(button) = Button::parse(name) else { return bad(format!("unknown button: {name}")) };
            let action = match m["action"].as_str().unwrap_or("tap") {
                "press" => ButtonAction::Press,
                "release" => ButtonAction::Release,
                "tap" => ButtonAction::Tap { hold: m["hold"].as_f64().unwrap_or(TAP_HOLD).max(0.0) },
                other => return bad(format!("unknown action: {other}")),
            };
            return Ok(Self::Button { button, action });
        }
        if let Some(which) = m["stick"].as_str() {
            let (x, y) = (m["x"].as_f64().unwrap_or(0.0) as f32, m["y"].as_f64().unwrap_or(0.0) as f32);
            return Ok(Self::Stick { right: which == "right", x, y });
        }
        if let Some(id) = m["touch"].as_u64() {
            let (x, y) = touch_point(m["x"].as_f64().unwrap_or(0.0), m["y"].as_f64().unwrap_or(0.0));
            return Ok(Self::Touch { id: id as u8, down: m["down"].as_bool().unwrap_or(true), x, y });
        }
        if m["swipe"].is_array() {
            let [x0, y0, x1, y1] = numbers(&m["swipe"])[..] else { return bad("swipe needs [x0, y0, x1, y1]") };
            let ms = m["ms"].as_f64().unwrap_or(300.0).clamp(16.0, 10_000.0);
            return Ok(Self::Swipe { from: (x0, y0), to: (x1, y1), ms });
        }
        if has("release_all") {
            return Ok(Self::ReleaseAll);
        }
        if has("frame") {
            let region = match numbers(&m["frame"]).iter().map(|v| v.max(0.0) as u32).collect::<Vec<_>>()[..] {
                [x, y, w, h] => Some([x, y, w, h]),
                [] => None,
                _ => return bad("frame region must be [x, y, w, h]"),
            };
            return Ok(Self::Frame { region });
        }
        if has("thumb") {
            let region = match numbers(&m["thumb"])[..] {
                [x0, y0, x1, y1] => Some([x0, y0, x1, y1]),
                [] => None,
                _ => return bad("thumb region must be [x0, y0, x1, y1] fractions"),
            };
            return Ok(Self::Thumb { region });
        }
        if has("ocr") {
            let v = numbers(&m["ocr"]);
            let region = if m["rel"].as_bool() == Some(true) {
                let [x0, y0, x1, y1] = v[..] else { return bad("ocr with rel needs [x0, y0, x1, y1] fractions") };
                OcrRegion::Fractions([x0, y0, x1, y1])
            } else {
                match v.iter().map(|v| v.max(0.0) as u32).collect::<Vec<_>>()[..] {
                    [x, y, w, h] => OcrRegion::Pixels([x, y, w, h]),
                    [] => OcrRegion::Whole,
                    _ => return bad("ocr region must be [x, y, w, h]"),
                }
            };
            return Ok(Self::Ocr { region, scale: m["scale"].as_f64().unwrap_or(1.0) as f32 });
        }
        if let Some(path) = string("snap") {
            return Ok(Self::Snap(path));
        }
        if let Some(path) = string("screen_snap") {
            return Ok(Self::ScreenSnap(path));
        }
        if let Some(path) = string("picture_snap") {
            return Ok(Self::PictureSnap(path));
        }
        if let Some(path) = string("play") {
            return Ok(Self::Play(path));
        }
        if has("stop") {
            return Ok(Self::Stop);
        }
        if let Some(name) = m["latency_probe"].as_str() {
            let button = |name: &str| Button::parse(name).ok_or_else(|| BadCommand(format!("unknown button: {name}")));
            return Ok(Self::LatencyProbe {
                button: button(name)?,
                back: button(m["back"].as_str().unwrap_or("left"))?,
                count: m["count"].as_u64().unwrap_or(10).clamp(1, 100) as usize,
            });
        }
        if let Some(o) = m.get("input_bench") {
            return Ok(Self::InputBench(InputBench {
                seconds: o["seconds"].as_f64().unwrap_or(12.0).clamp(2.0, 30.0),
                interval_ms: o["interval_ms"].as_u64().unwrap_or(10).clamp(1, 100),
                burst: o["burst"].as_u64().unwrap_or(4).clamp(1, 20) as usize,
                amplitude: o["amplitude"].as_f64().unwrap_or(0.01).clamp(0.0, 1.0) as f32,
            }));
        }
        if has("status") {
            return Ok(Self::Status);
        }
        if let Some(text) = m.get("osd") {
            return Ok(Self::Osd(text.as_str().map(str::to_string).unwrap_or_else(|| text.to_string())));
        }
        if has("standby") {
            return Ok(Self::Standby);
        }
        if has("macros") {
            return Ok(Self::Macros { reload: m["reload"].as_bool() == Some(true) });
        }
        if let Some(name) = string("macro_run") {
            return Ok(Self::MacroRun { name, options: RunOptions::from_json(m)?, at: string("at") });
        }
        if let Some(q) = m["quality"].as_str() {
            return Ok(Self::Quality((!q.is_empty()).then(|| q.to_string())));
        }
        if let Some(name) = m["video_codec"].as_str() {
            if name.is_empty() {
                return Ok(Self::VideoCodec(None));
            }
            let Some(codec) = VideoCodec::parse(name) else { return bad("video_codec must be h264, h265 or h265-hdr") };
            return Ok(Self::VideoCodec(Some(codec)));
        }
        if let Some(name) = m["video_range"].as_str() {
            if name.is_empty() {
                return Ok(Self::VideoRange(None));
            }
            let Some(range) = VideoRange::parse(name) else { return bad("video_range must be auto, limited or full") };
            return Ok(Self::VideoRange(Some(range)));
        }
        if let Some(name) = string("picture_save") {
            return Ok(Self::PictureSave(name));
        }
        if let Some(name) = string("picture_delete") {
            return Ok(Self::PictureDelete(name));
        }
        if let Some(v) = m.get("picture") {
            return Ok(Self::Picture(match v {
                Value::Object(values) => PictureChange::Values(values.clone()),
                Value::String(name) if !name.is_empty() => PictureChange::Preset(name.clone()),
                _ => PictureChange::Report,
            }));
        }
        match m.get("settings") {
            Some(Value::Object(changes)) => return Ok(Self::Settings(changes.clone())),
            Some(Value::Bool(true)) => return Ok(Self::Settings(Map::new())),
            Some(_) => return bad("settings must be true or an object of names and values"),
            None => {}
        }
        if has("should_stop") {
            return Ok(Self::ShouldStop);
        }
        if has("macro_stop") {
            return Ok(Self::MacroStop);
        }
        if has("macro_status") {
            return Ok(Self::MacroStatus { lines: m["lines"].as_u64().unwrap_or(10) as usize });
        }
        if let Some(name) = string("macro_read") {
            return Ok(Self::MacroRead { name, file: string("file") });
        }
        if let Some(name) = string("macro_save") {
            let Some(script) = string("script") else { return bad("macro_save needs script, the whole of it") };
            let given = |key: &str| m.get(key).filter(|v| !v.is_null()).cloned();
            let needs = given("needs").map(serde_json::from_value).transpose();
            let limit_min = given("limit_min").map(serde_json::from_value).transpose();
            return Ok(Self::MacroSave {
                name,
                script,
                about: string("about"),
                needs: needs.map_err(|_| BadCommand("needs must be a list of names".into()))?,
                limit_min: limit_min.map_err(|_| BadCommand("limit_min must be a whole number of minutes".into()))?,
                options: given("options"),
            });
        }
        if let Some(name) = string("macro_delete") {
            return Ok(Self::MacroDelete(name));
        }
        if let Some(name) = string("macro_test") {
            let recording = match m.get("recording").filter(|v| !v.is_null()) {
                Some(v) => Some(v.as_u64().ok_or_else(|| BadCommand("recording must be a number".into()))?),
                None => None,
            };
            return Ok(Self::MacroTest { name, recording, values: values(m.get("values"))? });
        }
        let confidence = || m["confidence"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        if has("guide_context") {
            return Ok(Self::GuideContext);
        }
        if let Some(url) = string("guide_open") {
            return Ok(Self::GuideOpen(url));
        }
        if let Some(words) = string("guide_search") {
            return Ok(Self::GuideSearch(words));
        }
        if has("guide_docs") {
            return Ok(Self::GuideDocs);
        }
        if let Some(name) = string("guide_doc_read") {
            return Ok(Self::GuideDocRead(name));
        }
        if let Some(name) = string("guide_doc_write") {
            return Ok(Self::GuideDocWrite { name, text: string("text").unwrap_or_default() });
        }
        if let Some(name) = string("guide_doc_append") {
            return Ok(Self::GuideDocAppend { name, text: string("text").unwrap_or_default() });
        }
        if let Some(name) = string("guide_doc_check") {
            let Some(item) = m["item"].as_u64() else { return bad("guide_doc_check needs item (0 is the first)") };
            return Ok(Self::GuideDocCheck { name, item: item as usize, checked: m["checked"].as_bool() });
        }
        if has("guide_bookmarks") {
            return Ok(Self::GuideBookmarks);
        }
        if let Some(url) = string("guide_bookmark_add") {
            return Ok(Self::GuideBookmarkAdd { url, title: string("title").unwrap_or_default() });
        }
        if let Some(key) = string("guide_bookmark_remove") {
            return Ok(Self::GuideBookmarkRemove(key));
        }
        if let Some(name) = string("guide_suggest_game") {
            return Ok(Self::GuideSuggestGame { name, confidence: confidence() });
        }
        if let Some(place) = string("guide_set_place") {
            return Ok(Self::GuideSetPlace { place, confidence: confidence() });
        }
        bad("unknown command")
    }

    /// The JSON object [`parse`](Self::parse) reads back as this command.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Button { button, action } => match action {
                ButtonAction::Tap { hold } => json!({"button": button.name(), "action": "tap", "hold": hold}),
                ButtonAction::Press => json!({"button": button.name(), "action": "press"}),
                ButtonAction::Release => json!({"button": button.name(), "action": "release"}),
            },
            Self::Stick { right, x, y } => {
                json!({"stick": if *right { "right" } else { "left" }, "x": x, "y": y})
            }
            Self::Touch { id, down, x, y } => json!({"touch": id, "down": down, "x": x, "y": y}),
            Self::Swipe { from, to, ms } => json!({"swipe": [from.0, from.1, to.0, to.1], "ms": ms}),
            Self::ReleaseAll => json!({"release_all": true}),
            Self::Frame { region: None } => json!({"frame": true}),
            Self::Frame { region: Some(r) } => json!({"frame": r}),
            Self::Thumb { region: Some(r) } => json!({"thumb": r}),
            Self::Thumb { region: None } => json!({"thumb": true}),
            Self::Ocr { region, scale } => match region {
                OcrRegion::Pixels(r) => json!({"ocr": r, "scale": scale}),
                OcrRegion::Fractions(r) => json!({"ocr": r, "rel": true, "scale": scale}),
                OcrRegion::Whole => json!({"ocr": [], "scale": scale}),
            },
            Self::Snap(p) => json!({"snap": p}),
            Self::ScreenSnap(p) => json!({"screen_snap": p}),
            Self::PictureSnap(p) => json!({"picture_snap": p}),
            Self::Play(p) => json!({"play": p}),
            Self::Stop => json!({"stop": true}),
            Self::InputBench(b) => json!({"input_bench": {
                "seconds": b.seconds, "interval_ms": b.interval_ms, "burst": b.burst, "amplitude": b.amplitude,
            }}),
            Self::LatencyProbe { button, back, count } => {
                json!({"latency_probe": button.name(), "back": back.name(), "count": count})
            }
            Self::Status => json!({"status": true}),
            Self::Osd(text) => json!({"osd": text}),
            Self::Standby => json!({"standby": true}),
            Self::Macros { reload } => json!({"macros": true, "reload": reload}),
            Self::MacroRun { name, options, at } => {
                let mut m = Map::new();
                m.insert("macro_run".into(), name.clone().into());
                options.write(&mut m);
                if let Some(at) = at {
                    m.insert("at".into(), at.clone().into());
                }
                Value::Object(m)
            }
            Self::Quality(q) => json!({"quality": q.as_deref().unwrap_or("")}),
            Self::VideoCodec(c) => json!({"video_codec": c.map(VideoCodec::name).unwrap_or("")}),
            Self::VideoRange(r) => json!({"video_range": r.map(VideoRange::name).unwrap_or("")}),
            Self::PictureSave(name) => json!({"picture_save": name}),
            Self::PictureDelete(name) => json!({"picture_delete": name}),
            Self::Picture(change) => match change {
                PictureChange::Values(v) => json!({"picture": v}),
                PictureChange::Preset(name) => json!({"picture": name}),
                PictureChange::Report => json!({"picture": ""}),
            },
            Self::Settings(changes) if changes.is_empty() => json!({"settings": true}),
            Self::Settings(changes) => json!({"settings": changes}),
            Self::ShouldStop => json!({"should_stop": true}),
            Self::MacroStop => json!({"macro_stop": true}),
            Self::MacroStatus { lines } => json!({"macro_status": true, "lines": lines}),
            Self::MacroRead { name, file } => match file {
                Some(file) => json!({"macro_read": name, "file": file}),
                None => json!({"macro_read": name}),
            },
            Self::MacroSave { name, script, about, needs, limit_min, options } => {
                let mut v = json!({"macro_save": name, "script": script});
                let given = [
                    ("about", about.as_ref().map(|a| json!(a))),
                    ("needs", needs.as_ref().map(|n| json!(n))),
                    ("limit_min", limit_min.map(|l| json!(l))),
                    ("options", options.clone()),
                ];
                given.into_iter().filter_map(|(k, x)| Some((k, x?))).for_each(|(k, x)| v[k] = x);
                v
            }
            Self::MacroDelete(name) => json!({"macro_delete": name}),
            Self::MacroTest { name, recording, values } => {
                let mut v = json!({"macro_test": name});
                if let Some(n) = recording {
                    v["recording"] = json!(n);
                }
                if !values.is_empty() {
                    v["values"] = json!(values);
                }
                v
            }
            Self::GuideContext => json!({"guide_context": true}),
            Self::GuideOpen(url) => json!({"guide_open": url}),
            Self::GuideSearch(words) => json!({"guide_search": words}),
            Self::GuideDocs => json!({"guide_docs": true}),
            Self::GuideDocRead(name) => json!({"guide_doc_read": name}),
            Self::GuideDocWrite { name, text } => json!({"guide_doc_write": name, "text": text}),
            Self::GuideDocAppend { name, text } => json!({"guide_doc_append": name, "text": text}),
            Self::GuideDocCheck { name, item, checked } => match checked {
                Some(c) => json!({"guide_doc_check": name, "item": item, "checked": c}),
                None => json!({"guide_doc_check": name, "item": item}),
            },
            Self::GuideBookmarks => json!({"guide_bookmarks": true}),
            Self::GuideBookmarkAdd { url, title } => json!({"guide_bookmark_add": url, "title": title}),
            Self::GuideBookmarkRemove(key) => json!({"guide_bookmark_remove": key}),
            Self::GuideSuggestGame { name, confidence } => {
                json!({"guide_suggest_game": name, "confidence": confidence})
            }
            Self::GuideSetPlace { place, confidence } => json!({"guide_set_place": place, "confidence": confidence}),
        }
    }

    /// The command as one line, newline included.
    pub fn to_line(&self) -> String {
        format!("{}\n", self.to_json())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(v: Value) -> Result<Command, BadCommand> {
        Command::parse(&v)
    }

    fn count() -> Map<String, Value> {
        json!({"count": 2, "kind": "a"}).as_object().unwrap().clone()
    }

    #[test]
    fn every_command_reads_back_as_itself() {
        let all = [
            Command::Button { button: Button::Cross, action: ButtonAction::Tap { hold: 0.08 } },
            Command::Button { button: Button::R2, action: ButtonAction::Press },
            Command::Button { button: Button::Ps, action: ButtonAction::Release },
            Command::Stick { right: true, x: 0.5, y: -1.0 },
            Command::Stick { right: false, x: 0.0, y: 0.25 },
            Command::Touch { id: 3, down: false, x: 960, y: 540 },
            Command::Swipe { from: (100.0, 200.0), to: (1800.0, 200.0), ms: 300.0 },
            Command::ReleaseAll,
            Command::LatencyProbe { button: Button::Right, back: Button::Left, count: 12 },
            Command::Frame { region: None },
            Command::Frame { region: Some([10, 20, 300, 40]) },
            Command::Thumb { region: Some([0.0, 0.5, 1.0, 1.0]) },
            Command::Thumb { region: None },
            Command::Ocr { region: OcrRegion::Pixels([10, 20, 300, 40]), scale: 2.0 },
            Command::Ocr { region: OcrRegion::Fractions([0.1, 0.2, 0.3, 0.4]), scale: 1.0 },
            Command::Ocr { region: OcrRegion::Whole, scale: 1.0 },
            Command::Snap("a.png".into()),
            Command::ScreenSnap("b.png".into()),
            Command::PictureSnap("c.png".into()),
            Command::Play("rec.json".into()),
            Command::Stop,
            Command::InputBench(InputBench { seconds: 5.0, interval_ms: 20, burst: 2, amplitude: 0.5 }),
            Command::Status,
            Command::Osd("hello".into()),
            Command::Standby,
            Command::Macros { reload: true },
            Command::Macros { reload: false },
            Command::MacroRun {
                name: "lap".into(),
                options: RunOptions {
                    limit_min: Some(60.0),
                    after: Some("standby".into()),
                    repeat: Some(3),
                    values: count(),
                },
                at: Some("23:00".into()),
            },
            Command::MacroRun { name: "lap".into(), options: RunOptions::default(), at: None },
            Command::Quality(Some("1080p".into())),
            Command::Quality(None),
            Command::VideoCodec(Some(VideoCodec::H265Hdr)),
            Command::VideoCodec(None),
            Command::VideoRange(Some(VideoRange::Full)),
            Command::VideoRange(None),
            Command::PictureSave("Dark game".into()),
            Command::PictureDelete("Dark game".into()),
            Command::Picture(PictureChange::Values(json!({"shadows": 0.5}).as_object().unwrap().clone())),
            Command::Picture(PictureChange::Preset("Dark game".into())),
            Command::Picture(PictureChange::Report),
            Command::Settings(Map::new()),
            Command::Settings(json!({"picture.shadows": 0.5, "sound.muted": true}).as_object().unwrap().clone()),
            Command::ShouldStop,
            Command::MacroStop,
            Command::MacroStatus { lines: 25 },
            Command::MacroRead { name: "".into(), file: None },
            Command::MacroRead { name: "Carve".into(), file: Some("main.py".into()) },
            Command::MacroSave {
                name: "Carve".into(),
                script: "a = 1\nprint(a)\n".into(),
                about: Some("Carves".into()),
                needs: Some(vec!["text".into()]),
                limit_min: Some(0),
                options: Some(json!([{"key": "count", "max": 9}])),
            },
            Command::MacroSave {
                name: "a".into(),
                script: "b".into(),
                about: None,
                needs: None,
                limit_min: None,
                options: None,
            },
            Command::MacroDelete("Carve".into()),
            Command::MacroTest { name: "Carve".into(), recording: Some(3), values: count() },
            Command::MacroTest { name: "Carve".into(), recording: None, values: Map::new() },
            Command::GuideContext,
            Command::GuideOpen("https://guide.test/a".into()),
            Command::GuideSearch("boss".into()),
            Command::GuideDocs,
            Command::GuideDocRead("Route".into()),
            Command::GuideDocWrite { name: "Route".into(), text: "- [ ] key".into() },
            Command::GuideDocAppend { name: "Route".into(), text: "more".into() },
            Command::GuideDocCheck { name: "Route".into(), item: 2, checked: Some(false) },
            Command::GuideDocCheck { name: "Route".into(), item: 0, checked: None },
            Command::GuideSuggestGame { name: "Astro Bot".into(), confidence: 0.5 },
            Command::GuideBookmarks,
            Command::GuideBookmarkAdd { url: "".into(), title: "Map".into() },
            Command::GuideBookmarkRemove("Map".into()),
            Command::GuideSetPlace { place: "Crash Site".into(), confidence: 1.0 },
        ];
        for c in all {
            assert_eq!(Command::parse_line(&c.to_line()).as_ref(), Ok(&c), "{}", c.to_json());
        }
    }

    #[test]
    fn defaults_and_limits_match_the_documented_ones() {
        assert_eq!(
            parse(json!({"button": "CROSS"})),
            Ok(Command::Button { button: Button::Cross, action: ButtonAction::Tap { hold: TAP_HOLD } })
        );
        assert_eq!(parse(json!({"stick": "up"})), Ok(Command::Stick { right: false, x: 0.0, y: 0.0 }));
        assert_eq!(
            parse(json!({"touch": 1, "x": -5, "y": 5000})),
            Ok(Command::Touch { id: 1, down: true, x: 0, y: 1079 })
        );
        assert_eq!(
            parse(json!({"swipe": [0, 0, 1, 1], "ms": 1})),
            Ok(Command::Swipe { from: (0.0, 0.0), to: (1.0, 1.0), ms: 16.0 })
        );
        assert_eq!(parse(json!({"thumb": []})), Ok(Command::Thumb { region: None }));
        assert_eq!(parse(json!({"osd": 5})), Ok(Command::Osd("5".into())));
        assert_eq!(parse(json!({"macro_status": true})), Ok(Command::MacroStatus { lines: 10 }));
        assert_eq!(
            parse(json!({"guide_set_place": "Harbour", "confidence": 3})),
            Ok(Command::GuideSetPlace { place: "Harbour".into(), confidence: 1.0 })
        );
        assert_eq!(
            parse(json!({"guide_doc_append": "Route"})),
            Ok(Command::GuideDocAppend { name: "Route".into(), text: "".into() })
        );
        assert_eq!(
            parse(json!({"guide_doc_check": "Route"})).unwrap_err().0,
            "guide_doc_check needs item (0 is the first)"
        );
        assert_eq!(
            parse(json!({"input_bench": {}})),
            Ok(Command::InputBench(InputBench { seconds: 12.0, interval_ms: 10, burst: 4, amplitude: 0.01 }))
        );
        // any value names the flag commands, as before
        assert_eq!(parse(json!({"release_all": false})), Ok(Command::ReleaseAll));
    }

    #[test]
    fn the_first_command_key_wins() {
        assert!(matches!(parse(json!({"stick": "left", "button": "cross"})), Ok(Command::Button { .. })));
        assert!(matches!(parse(json!({"macro_stop": true, "status": true})), Ok(Command::Status)));
    }

    #[test]
    fn bad_commands_say_why() {
        let err = |v: Value| parse(v).unwrap_err().0;
        assert_eq!(err(json!({"button": "jump"})), "unknown button: jump");
        assert_eq!(err(json!({"button": "cross", "action": "hold"})), "unknown action: hold");
        assert_eq!(err(json!({"swipe": [1, 2]})), "swipe needs [x0, y0, x1, y1]");
        assert_eq!(err(json!({"ocr": [1, 2], "rel": true})), "ocr with rel needs [x0, y0, x1, y1] fractions");
        assert_eq!(err(json!({"video_codec": "vp9"})), "video_codec must be h264, h265 or h265-hdr");
        assert_eq!(err(json!({"macro_run": "x", "limit_min": "soon"})), "limit_min must be a number of minutes");
        assert_eq!(err(json!({"macro_save": "x"})), "macro_save needs script, the whole of it");
        assert_eq!(err(json!({"macro_save": "x", "script": "a", "needs": "text"})), "needs must be a list of names");
        assert_eq!(
            err(json!({"macro_save": "x", "script": "a", "limit_min": -1})),
            "limit_min must be a whole number of minutes"
        );
        assert_eq!(err(json!({"macro_test": "x", "recording": "last"})), "recording must be a number");
        assert!(err(json!({"settings": "all"})).starts_with("settings must be"));
        assert_eq!(err(json!({"jump": true})), "unknown command");
        assert_eq!(Command::parse_line("{").unwrap_err().0, "not JSON");
    }
}

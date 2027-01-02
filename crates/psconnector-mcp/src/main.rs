//! psconnector-mcp: an MCP server that lets AI assistants (Claude Code, Claude Desktop, Codex, ...) see and
//! control a PS5.
//!
//! It runs as a stdio MCP server and forwards commands to the command port of a running psconnector-view
//! (127.0.0.1:8650).
//!
//! ```text
//! claude mcp add psconnector -- /path/to/psconnector-mcp                # screen, OSD, macro status only
//! claude mcp add psconnector -- /path/to/psconnector-mcp --allow-input  # plus buttons, sticks, running and writing macros, rest mode
//! ```
//! Options: `--port 8650` (psconnector-view command port), `--host 192.168.x.x` (for wake-up; defaults to the
//! console psconnector-view connected to last)

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use psconnector::Button;
use psconnector_protocol::{ButtonAction, Command, RunOptions, TAP_HOLD, settings};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData as McpError, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::Mutex;

const INSTRUCTIONS: &str = "Tools to see a PS5 Remote Play screen and control it with a virtual controller.
- Screen coordinates are always in 1280x720 space (screenshot's region uses them), whatever the picture quality.
- Button names: up down left right l1 r1 l2 r2 cross circle square triangle options share ps l3 r3 touchpad.
- Sticks: which=left|right, x and y in -1.0..1.0 (up is negative). With duration, the stick is held that long and then centered.
- Input is sent in order; psconnector-view encrypts and sends everything from one place. release_all releases everything at once.
- Macros (the list in the psconnector-view bar) can be handled with macro_list / macro_run (with optional time limit, rest mode afterwards, start time) / macro_stop / macro_status.
- Writing a macro, a Python script that reads the screen and presses buttons, when the user asks for one: macro_read without a name says how one is written; macro_save keeps it, macro_test tries it against a recording of the game without touching the PS5, macro_delete deletes it. You change and delete only macros an AI made; the user's own you can read.
- Settings: settings lists every setting of psconnector-view with its value and what it can be; settings_set changes them and keeps them. Change only what the user asked for, and say what it was before.
- Guide panel (beside the stream): guide_context says the game and the place as the panel knows them; guide_suggest_game suggests which game is played (the player confirms it; only the player chooses the game); guide_set_place records where the player is; guide_open / guide_search show a page there; the current game's bookmarks (guide_bookmarks, guide_bookmark_add, guide_bookmark_remove) and Markdown documents in its Notes tab (guide_docs, guide_doc_read, guide_doc_write, guide_doc_append, guide_doc_check; headings, lists, - [ ] checklists, links) are yours to read and add to.
- psconnector-view must be running (it owns the PS5 connection).";

/// How long a macro's trial may take, with what is installed for it
const TRIAL: Duration = Duration::from_secs(900);

/// Connection to the psconnector-view command port (connects on first use, reconnects after errors)
struct Port {
    port: u16,
    conn: Mutex<Option<(BufReader<OwnedReadHalf>, OwnedWriteHalf)>>,
}

impl Port {
    async fn with<T>(
        &self,
        f: impl AsyncFnOnce(&mut BufReader<OwnedReadHalf>, &mut OwnedWriteHalf) -> Result<T>,
    ) -> Result<T> {
        let mut guard = self.conn.lock().await;
        if guard.is_none() {
            let sock = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(("127.0.0.1", self.port)))
                .await
                .map_err(|_| anyhow!("timed out connecting to psconnector-view"))?
                .map_err(|_| anyhow!("psconnector-view is not running (127.0.0.1:{})", self.port))?;
            let (r, w) = sock.into_split();
            *guard = Some((BufReader::new(r), w));
        }
        let (r, w) = guard.as_mut().unwrap();
        let out = f(r, w).await;
        if out.is_err() {
            *guard = None; // reconnect on the next call
        }
        out
    }

    /// Sends one command and returns what follows 'ok'
    async fn call(&self, command: &Command) -> Result<String> {
        self.call_within(command, Duration::from_secs(10)).await
    }

    async fn call_within(&self, command: &Command, wait: Duration) -> Result<String> {
        self.with(async |r, w| {
            w.write_all(command.to_line().as_bytes()).await?;
            let mut line = String::new();
            tokio::time::timeout(wait, r.read_line(&mut line))
                .await
                .map_err(|_| anyhow!("timed out waiting for psconnector-view"))??;
            Ok(psconnector_protocol::parse_reply(&line).map_err(|e| anyhow!(e))?.to_string())
        })
        .await
    }

    async fn frame(&self) -> Result<(usize, usize, Vec<u8>)> {
        self.with(async |r, w| {
            w.write_all(Command::Frame { region: None }.to_line().as_bytes()).await?;
            let mut line = String::new();
            r.read_line(&mut line).await?;
            let (w_, h_, n) = psconnector_protocol::parse_image_header(&line).map_err(|e| anyhow!(e))?;
            let mut buf = vec![0u8; n];
            r.read_exact(&mut buf).await?;
            Ok((w_, h_, buf))
        })
        .await
    }
}

#[derive(Clone)]
struct Psconnector {
    port: Arc<Port>,
    allow_input: bool,
    host: Option<String>,
    tool_router: ToolRouter<Self>,
}

fn ok_text(s: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::success(vec![ContentBlock::text(s.into())]))
}

fn fail(e: anyhow::Error) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![ContentBlock::text(e.to_string())]))
}

macro_rules! tri {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail(e.into()),
        }
    };
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ScreenshotArgs {
    /// Region to crop [x, y, width, height] in 1280x720 coordinates. Whole screen if omitted.
    region: Option<[u32; 4]>,
    /// Width of the returned image in pixels. Default 960. Smaller is faster and lighter.
    width: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TapArgs {
    /// Button name (cross, circle, up, r2, ...)
    button: String,
    /// How long to hold, in seconds. Default 0.08
    hold: Option<f64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TapsArgs {
    /// Button names to tap in order
    buttons: Vec<String>,
    /// Gap between buttons, in seconds. Default 0.25
    gap: Option<f64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ButtonArgs {
    /// Button name
    button: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct StickArgs {
    /// left or right
    which: String,
    /// -1.0 (left) to 1.0 (right)
    x: f64,
    /// -1.0 (up) to 1.0 (down)
    y: f64,
    /// Hold for this many seconds, then center. If omitted the stick stays tilted.
    duration: Option<f64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TextArgs {
    /// Text to show (an empty string clears it)
    text: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct QualityArgs {
    /// "low" (360p, for macros), "720p" or "1080p" (for playing). Omit to only report the current one.
    quality: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct RunArgs {
    /// Macro name (equal to, or part of, a name in the list)
    name: String,
    /// Run time limit in minutes (0 = no limit). Defaults to the macro list setting.
    limit_min: Option<u32>,
    /// What to do when it ends by itself or at the limit: "none" or "standby" (PS5 rest mode).
    after: Option<String>,
    /// Start later instead of now: local "HH:MM" (today, or tomorrow if past) or "+MINUTES".
    at: Option<String>,
    /// For the options macro_list gives for it: each key with its value, e.g. {"count": 10}. Defaults where omitted.
    values: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct StatusArgs {
    /// Number of macro output lines to include. Default 10
    lines: Option<u32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct MacroReadArgs {
    /// Macro name as macro_list gives it. Omit for how a macro is written and what a script can call.
    name: Option<String>,
    /// One of its files, such as main.py or data/screens/01 start.png. Omit for its macro.json and the files' names.
    file: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct MacroSaveArgs {
    /// A few words, in the user's language
    name: String,
    /// The whole main.py, 64 KB at most
    script: String,
    /// One sentence on what it does. Omit to leave it as it is.
    about: Option<String>,
    /// What is installed for it, such as ["text", "text-kor"]. Omit to leave it as it is.
    needs: Option<Vec<String>>,
    /// Minutes it may run unless the user sets another limit; 0 for none. Omit to leave it as it is.
    limit_min: Option<u32>,
    /// What the user chooses before a run, read with ps.option(key): numbers {"key", "label", "min", "max", "default"},
    /// lists {"key", "label", "choices": ["a", "b"]} or switches {"key", "label", "default": false}. An empty list takes
    /// them away; omit to leave them.
    options: Option<Vec<serde_json::Map<String, serde_json::Value>>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct MacroNameArgs {
    /// Macro name as macro_list gives it
    name: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct MacroTestArgs {
    /// Macro name as macro_list gives it
    name: String,
    /// The recording's number. Omit for the newest of the current game.
    recording: Option<u64>,
    /// For the options macro_list gives for it: each key with its value, e.g. {"count": 10}. Defaults where omitted.
    values: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SettingsArgs {
    /// Only this group: picture, stream, display, controller, sound, guide, appearance or folders. Omit for all
    group: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SettingsSetArgs {
    /// Names as settings lists them, with their new values, e.g. {"picture.shadows": 0.4, "appearance.theme": "dark"}
    changes: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PresetArgs {
    /// The preset's name; one with a game's name comes with that game
    name: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct GuideOpenArgs {
    /// A web address (http or https)
    url: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct GuideSearchArgs {
    /// Search words; the game's name is added when they do not have it
    words: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct DocArgs {
    /// The document's name (a plain file name; ".md" is optional)
    name: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct DocWriteArgs {
    /// The document's name (a plain file name; ".md" is optional)
    name: String,
    /// Markdown: headings (#), list items (-), checklists (- [ ] / - [x]), links ([text](https://...))
    text: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct DocCheckArgs {
    /// The document's name
    name: String,
    /// Which checklist item: 0 is the document's first "- [ ]" / "- [x]" line
    item: u32,
    /// true ticks it, false clears it; omit to turn it
    checked: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BookmarkAddArgs {
    /// The address to keep (http or https). Omit to keep the page the guide panel shows.
    url: Option<String>,
    /// A short name for it. Default: the page's title
    title: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BookmarkRemoveArgs {
    /// The bookmark's address or name
    bookmark: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct GuideGameArgs {
    /// The game's name
    name: String,
    /// How sure, 0.0 to 1.0. Default 1.0
    confidence: Option<f32>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct GuidePlaceArgs {
    /// Where the player is: an area, a level, a boss, a quest
    place: String,
    /// How sure, 0.0 to 1.0. Default 1.0
    confidence: Option<f32>,
}

/// Crops and downscales an RGB image (box average)
fn crop_scale(w: usize, h: usize, rgb: &[u8], region: Option<[u32; 4]>, out_w: usize) -> (usize, usize, Vec<u8>) {
    let [x0, y0, rw, rh] = region.map(|r| r.map(|v| v as usize)).unwrap_or([0, 0, w, h]);
    let (x0, y0) = (x0.min(w - 1), y0.min(h - 1));
    let (rw, rh) = (rw.clamp(1, w - x0), rh.clamp(1, h - y0));
    let out_w = out_w.clamp(1, rw);
    let out_h = (rh * out_w / rw).max(1);
    let mut out = vec![0u8; out_w * out_h * 3];
    for oy in 0..out_h {
        let (sy0, sy1) = (y0 + oy * rh / out_h, (y0 + (oy + 1) * rh / out_h).max(y0 + oy * rh / out_h + 1));
        for ox in 0..out_w {
            let (sx0, sx1) = (x0 + ox * rw / out_w, (x0 + (ox + 1) * rw / out_w).max(x0 + ox * rw / out_w + 1));
            let mut acc = [0u32; 3];
            let mut n = 0u32;
            for sy in sy0..sy1.min(h) {
                for sx in sx0..sx1.min(w) {
                    let i = (sy * w + sx) * 3;
                    for c in 0..3 {
                        acc[c] += rgb[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let o = (oy * out_w + ox) * 3;
            for c in 0..3 {
                out[o + c] = (acc[c] / n.max(1)) as u8;
            }
        }
    }
    (out_w, out_h, out)
}

impl Psconnector {
    fn need_input(&self) -> Result<()> {
        if !self.allow_input {
            bail!(
                "input tools are disabled; register psconnector-mcp with --allow-input to use buttons and sticks, and to run, save or delete macros"
            );
        }
        Ok(())
    }

    async fn call(&self, command: Command) -> Result<String> {
        self.port.call(&command).await
    }
}

#[tool_router]
impl Psconnector {
    #[tool(description = "Gets the current PS5 screen as a PNG image. Use region to zoom into part of it.")]
    async fn screenshot(&self, Parameters(a): Parameters<ScreenshotArgs>) -> Result<CallToolResult, McpError> {
        let (w, h, rgb) = tri!(self.port.frame().await);
        // regions are given in 1280x720 space; the stream may be 360p or 1080p
        let region = a.region.map(|[x, y, rw, rh]| {
            let sx = |v: u32| (u64::from(v) * w as u64 / 1280) as u32;
            let sy = |v: u32| (u64::from(v) * h as u64 / 720) as u32;
            [sx(x), sy(y), sx(rw), sy(rh)]
        });
        let (ow, oh, out) = crop_scale(w, h, &rgb, region, a.width.unwrap_or(960) as usize);
        let png = tri!(psconnector_protocol::png(ow, oh, &out, false));
        Ok(CallToolResult::success(vec![
            ContentBlock::image(B64.encode(png), "image/png"),
            ContentBlock::text(format!("source {w}x{h}, sent {ow}x{oh}")),
        ]))
    }

    #[tool(description = "Presses and releases a button once.")]
    async fn tap(&self, Parameters(a): Parameters<TapArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        let hold = a.hold.unwrap_or(TAP_HOLD);
        tri!(self.call(Command::Button { button: tri!(button(&a.button)), action: ButtonAction::Tap { hold } }).await);
        ok_text(format!("tapped {}", a.button))
    }

    #[tool(description = "Taps several buttons in order (e.g. down down cross in a menu).")]
    async fn taps(&self, Parameters(a): Parameters<TapsArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        let gap = Duration::from_secs_f64(a.gap.unwrap_or(0.25));
        for b in &a.buttons {
            let action = ButtonAction::Tap { hold: TAP_HOLD };
            tri!(self.call(Command::Button { button: tri!(button(b)), action }).await);
            tokio::time::sleep(gap).await;
        }
        ok_text(format!("tapped {}", a.buttons.join(" ")))
    }

    #[tool(description = "Holds a button down (use release to let go).")]
    async fn press(&self, Parameters(a): Parameters<ButtonArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        tri!(self.call(Command::Button { button: tri!(button(&a.button)), action: ButtonAction::Press }).await);
        ok_text(format!("pressed {}", a.button))
    }

    #[tool(description = "Releases a held button.")]
    async fn release(&self, Parameters(a): Parameters<ButtonArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        tri!(self.call(Command::Button { button: tri!(button(&a.button)), action: ButtonAction::Release }).await);
        ok_text(format!("released {}", a.button))
    }

    #[tool(description = "Tilts a stick. With duration, centers it again after that many seconds.")]
    async fn stick(&self, Parameters(a): Parameters<StickArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        let right = a.which == "right";
        tri!(self.call(Command::Stick { right, x: a.x as f32, y: a.y as f32 }).await);
        if let Some(d) = a.duration {
            tokio::time::sleep(Duration::from_secs_f64(d.clamp(0.0, 30.0))).await;
            tri!(self.call(Command::Stick { right, x: 0.0, y: 0.0 }).await);
        }
        ok_text(format!("{} stick ({}, {})", a.which, a.x, a.y))
    }

    #[tool(description = "Releases all buttons and centers both sticks.")]
    async fn release_all(&self) -> Result<CallToolResult, McpError> {
        tri!(self.call(Command::ReleaseAll).await);
        ok_text("released everything")
    }

    #[tool(
        description = "Shows text in the top-left of the psconnector-view window (to tell the user what is happening)."
    )]
    async fn osd(&self, Parameters(a): Parameters<TextArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.call(Command::Osd(a.text)).await);
        ok_text("shown")
    }

    #[tool(
        description = "Lists the macros registered in psconnector-view. by_ai says which ones an AI made, which are those you may change."
    )]
    async fn macro_list(&self) -> Result<CallToolResult, McpError> {
        let s = tri!(self.call(Command::Macros { reload: true }).await);
        ok_text(s)
    }

    #[tool(
        description = "Runs a macro now, or schedules it with `at` (fails if one is already running). Optional run time limit, after-action (rest mode) and values for the macro's own options; what is set in the bar does not count."
    )]
    async fn macro_run(&self, Parameters(a): Parameters<RunArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        let options = RunOptions {
            limit_min: a.limit_min.map(f64::from),
            after: a.after,
            repeat: None,
            values: a.values.unwrap_or_default(),
        };
        let reply = tri!(self.call(Command::MacroRun { name: a.name.clone(), options, at: a.at }).await);
        ok_text(format!("{}: {reply}", a.name))
    }

    #[tool(
        description = "Stops the running macro (SIGINT, killed after 3 s) and cancels a scheduled one. psconnector-view then releases all buttons. The after-action is skipped."
    )]
    async fn macro_stop(&self) -> Result<CallToolResult, McpError> {
        tri!(self.call(Command::MacroStop).await);
        ok_text("stop signal sent")
    }

    #[tool(description = "Macro run status and the last few lines of its output.")]
    async fn macro_status(&self, Parameters(a): Parameters<StatusArgs>) -> Result<CallToolResult, McpError> {
        let s = tri!(self.call(Command::MacroStatus { lines: a.lines.unwrap_or(10) as usize }).await);
        ok_text(s)
    }

    #[tool(
        description = "Reports or changes the picture quality of psconnector-view. Changing it reconnects (no picture for a few seconds)."
    )]
    async fn quality(&self, Parameters(a): Parameters<QualityArgs>) -> Result<CallToolResult, McpError> {
        let s = tri!(self.call(Command::Quality(a.quality.filter(|q| !q.is_empty()))).await);
        ok_text(s)
    }

    #[tool(
        description = "Lists the settings of psconnector-view: picture adjustment and presets, stream quality and codec (HDR), scaling, controller, sound, guide, theme and folders, each with its value, what it can be and why it cannot be changed now, if so."
    )]
    async fn settings(&self, Parameters(a): Parameters<SettingsArgs>) -> Result<CallToolResult, McpError> {
        let all = tri!(self.call(Command::Settings(Default::default())).await);
        ok_text(tri!(only_group(&all, a.group.as_deref().unwrap_or_default())))
    }

    #[tool(
        description = "Changes settings and keeps them for the next start; none is changed when one of them cannot be. Returns what was different before. Those marked reconnects interrupt the picture for a few seconds; folders need --allow-input."
    )]
    async fn settings_set(&self, Parameters(a): Parameters<SettingsSetArgs>) -> Result<CallToolResult, McpError> {
        if a.changes.is_empty() {
            return fail(anyhow!("no changes given"));
        }
        // a macros folder decides which programs macro_run starts
        if a.changes.keys().any(|name| name.starts_with("folders.")) {
            tri!(self.need_input());
        }
        ok_text(tri!(self.call(Command::Settings(a.changes)).await))
    }

    #[tool(
        description = "Saves the picture in use as a preset, replacing the one with that name: only when the user asks."
    )]
    async fn picture_preset_save(&self, Parameters(a): Parameters<PresetArgs>) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::PictureSave(a.name)).await))
    }

    #[tool(description = "Deletes a saved picture preset for good: only when the user asks for that one.")]
    async fn picture_preset_delete(&self, Parameters(a): Parameters<PresetArgs>) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::PictureDelete(a.name)).await))
    }

    #[tool(
        description = "Reads a macro: its macro.json and the names of its files, or one of them, pictures too. Without a name: how a macro is written. Read that before writing one, and a macro's main.py before changing it."
    )]
    async fn macro_read(&self, Parameters(a): Parameters<MacroReadArgs>) -> Result<CallToolResult, McpError> {
        let command = Command::MacroRead { name: a.name.unwrap_or_default(), file: a.file };
        Ok(tri!(with_picture(&tri!(self.call(command).await))))
    }

    #[tool(
        description = "Saves a new macro, or changes one an AI made, only when the user asks for it. Give the whole script each time: it takes the place of the one before, which is not kept. It is not run."
    )]
    async fn macro_save(&self, Parameters(a): Parameters<MacroSaveArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        let MacroSaveArgs { name, script, about, needs, limit_min, options } = a;
        let options = options.map(|o| o.into_iter().map(serde_json::Value::Object).collect());
        ok_text(tri!(self.call(Command::MacroSave { name, script, about, needs, limit_min, options }).await))
    }

    #[tool(
        description = "Deletes a macro an AI made, with all its files (to the trash where there is one), only when the user asks for it. Not while a macro runs or is scheduled."
    )]
    async fn macro_delete(&self, Parameters(a): Parameters<MacroNameArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        ok_text(tri!(self.call(Command::MacroDelete(a.name)).await))
    }

    #[tool(
        description = "Runs the script of a macro an AI made with a recording as its screen. Nothing reaches the PS5. At each press of the recording the screen waits for the script to press the same. Tells the first press that differs, with the screen there, and what the script printed. Recordings are made by AI Chat in psconnector-view. Takes up to some minutes, longer when something is installed first."
    )]
    async fn macro_test(&self, Parameters(a): Parameters<MacroTestArgs>) -> Result<CallToolResult, McpError> {
        // on a connection of its own: macro_stop and the others do not wait for it
        let port = Port { port: self.port.port, conn: Mutex::new(None) };
        let command = Command::MacroTest { name: a.name, recording: a.recording, values: a.values.unwrap_or_default() };
        Ok(tri!(with_picture(&tri!(port.call_within(&command, TRIAL).await))))
    }

    #[tool(
        description = "What the guide panel knows: the game the player chose and the place (value, source, confidence, age in seconds), a pending game suggestion, the page shown, the game's recent pages, the number of notes and the games known."
    )]
    async fn guide_context(&self) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::GuideContext).await))
    }

    #[tool(description = "Opens a web page (http or https) in the guide panel beside the stream.")]
    async fn guide_open(&self, Parameters(a): Parameters<GuideOpenArgs>) -> Result<CallToolResult, McpError> {
        tri!(self.call(Command::GuideOpen(a.url.clone())).await);
        ok_text(format!("opened {}", a.url))
    }

    #[tool(
        description = "Searches the guide panel's search site (Google unless the player changed it); the game's name is added to the words."
    )]
    async fn guide_search(&self, Parameters(a): Parameters<GuideSearchArgs>) -> Result<CallToolResult, McpError> {
        ok_text(format!("opened {}", tri!(self.call(Command::GuideSearch(a.words)).await)))
    }

    #[tool(description = "The names of the current game's Markdown documents (the guide panel's Notes tab).")]
    async fn guide_docs(&self) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::GuideDocs).await))
    }

    #[tool(description = "Reads one of the current game's Markdown documents.")]
    async fn guide_doc_read(&self, Parameters(a): Parameters<DocArgs>) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::GuideDocRead(a.name)).await))
    }

    #[tool(
        description = "Creates or replaces a Markdown document of the current game (the player's file: replace only what they asked for). Shown in the Notes tab as text, never as a page."
    )]
    async fn guide_doc_write(&self, Parameters(a): Parameters<DocWriteArgs>) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::GuideDocWrite { name: a.name, text: a.text }).await))
    }

    #[tool(
        description = "Adds text at the end of a Markdown document of the current game (made if there is none): an answer, a summary, steps."
    )]
    async fn guide_doc_append(&self, Parameters(a): Parameters<DocWriteArgs>) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::GuideDocAppend { name: a.name, text: a.text }).await))
    }

    #[tool(description = "Ticks, clears or turns a checklist item (- [ ] / - [x]) of a document of the current game.")]
    async fn guide_doc_check(&self, Parameters(a): Parameters<DocCheckArgs>) -> Result<CallToolResult, McpError> {
        let command = Command::GuideDocCheck { name: a.name, item: a.item as usize, checked: a.checked };
        ok_text(tri!(self.call(command).await))
    }

    #[tool(description = "The current game's bookmarks in the guide panel (name and address), in the player's order.")]
    async fn guide_bookmarks(&self) -> Result<CallToolResult, McpError> {
        ok_text(tri!(self.call(Command::GuideBookmarks).await))
    }

    #[tool(
        description = "Keeps a page as a bookmark of the current game (an address, or the page the guide panel shows)."
    )]
    async fn guide_bookmark_add(&self, Parameters(a): Parameters<BookmarkAddArgs>) -> Result<CallToolResult, McpError> {
        let command = Command::GuideBookmarkAdd { url: a.url.unwrap_or_default(), title: a.title.unwrap_or_default() };
        ok_text(tri!(self.call(command).await))
    }

    #[tool(description = "Removes a bookmark of the current game, by its address or name.")]
    async fn guide_bookmark_remove(
        &self,
        Parameters(a): Parameters<BookmarkRemoveArgs>,
    ) -> Result<CallToolResult, McpError> {
        tri!(self.call(Command::GuideBookmarkRemove(a.bookmark.clone())).await);
        ok_text(format!("removed {}", a.bookmark))
    }

    #[tool(
        description = "Suggests which game is being played, e.g. from a screenshot; the player confirms it in the guide panel. Shown only while the player has not chosen a game, and not again once dismissed."
    )]
    async fn guide_suggest_game(&self, Parameters(a): Parameters<GuideGameArgs>) -> Result<CallToolResult, McpError> {
        let confidence = a.confidence.unwrap_or(1.0);
        ok_text(tri!(self.call(Command::GuideSuggestGame { name: a.name, confidence }).await))
    }

    #[tool(
        description = "Records where the player is in the game, as you recognised it. A place the player set recently is kept over yours."
    )]
    async fn guide_set_place(&self, Parameters(a): Parameters<GuidePlaceArgs>) -> Result<CallToolResult, McpError> {
        let confidence = a.confidence.unwrap_or(1.0);
        ok_text(tri!(self.call(Command::GuideSetPlace { place: a.place, confidence }).await))
    }

    #[tool(description = "Puts the PS5 into rest mode (this also ends the Remote Play connection).")]
    async fn standby(&self) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        tri!(self.call(Command::Standby).await);
        ok_text("rest mode requested")
    }

    #[tool(description = "Checks the PS5 power state (on / rest mode). Works without psconnector-view.")]
    async fn console_status(&self) -> Result<CallToolResult, McpError> {
        let host = tri!(self.host.clone().ok_or_else(|| anyhow!("PS5 address unknown (pass --host)")));
        let st = tri!(psconnector::ddp::status(&host).await);
        let viewer_on = self.call(Command::Status).await.is_ok();
        ok_text(format!(
            "PS5 {} (code {}), running app: {}, psconnector-view {}",
            if st.is_on() { "on" } else { "in rest mode" },
            st.code,
            st.fields.get("running-app-name").map(String::as_str).unwrap_or("-"),
            if viewer_on { "connected" } else { "not running" }
        ))
    }

    #[tool(
        description = "Wakes a PS5 from rest mode. It takes 20-30 s to start; start psconnector-view afterwards to see the screen."
    )]
    async fn wake(&self) -> Result<CallToolResult, McpError> {
        tri!(self.need_input());
        let host = tri!(self.host.clone().ok_or_else(|| anyhow!("PS5 address unknown (pass --host)")));
        let st = tri!(psconnector::ddp::status(&host).await);
        if st.is_on() {
            return ok_text("already on");
        }
        let host_id = tri!(st.host_id().map(str::to_string).ok_or_else(|| anyhow!("no host-id")));
        let reg = tri!(psconnector::profile::load_any(None, &host_id));
        tri!(psconnector::ddp::wakeup(&host, &reg.regist_key).await);
        ok_text("wake-up sent")
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Psconnector {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(INSTRUCTIONS)
    }
}

/// A reply whose `png` is shown as a picture.
fn with_picture(reply: &str) -> Result<CallToolResult> {
    let mut v: serde_json::Value = serde_json::from_str(reply)?;
    let png = v.as_object_mut().and_then(|o| o.remove("png"));
    // the guide is a text to read
    let text = v["guide"].as_str().map_or_else(|| v.to_string(), str::to_owned);
    let mut shown = vec![ContentBlock::text(text)];
    if let Some(png) = png.as_ref().and_then(|p| p.as_str()) {
        shown.push(ContentBlock::image(png, "image/png"));
    }
    Ok(CallToolResult::success(shown))
}

/// The settings of one group in what psconnector-view listed; all of them without one.
fn only_group(all: &str, group: &str) -> Result<String> {
    let all: Vec<serde_json::Value> = serde_json::from_str(all)?;
    let group = group.trim().trim_end_matches('.').to_lowercase();
    let of = |v: &serde_json::Value| v["name"].as_str().and_then(|n| n.split('.').next()).map(str::to_owned);
    let found: Vec<_> = all.iter().filter(|v| group.is_empty() || of(v).as_deref() == Some(&group)).collect();
    if found.is_empty() {
        bail!("no settings called {group}");
    }
    Ok(serde_json::to_string(&found)?)
}

/// The console psconnector-view connected to last.
fn default_host() -> Option<String> {
    settings::last_host()
}

fn button(name: &str) -> Result<Button> {
    Button::parse(name).ok_or_else(|| anyhow!("unknown button: {name}"))
}

#[tokio::main]
async fn main() -> Result<()> {
    psconnector::profile::set_read_pyremoteplay(
        settings::get("read_pyremoteplay").and_then(|v| v.as_bool()) != Some(false),
    );
    let mut args = std::env::args().skip(1);
    let (mut port, mut host, mut allow_input) = (psconnector_protocol::DEFAULT_PORT, None, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => {
                port = args.next().and_then(|p| p.parse().ok()).ok_or_else(|| anyhow!("missing value for --port"))?
            }
            "--host" => host = args.next(),
            "--allow-input" => allow_input = true,
            other => bail!("unknown option: {other}"),
        }
    }
    let server = Psconnector {
        port: Arc::new(Port { port, conn: Mutex::new(None) }),
        allow_input,
        host: host.or_else(default_host),
        tool_router: Psconnector::tool_router(),
    };
    let service = server.serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_can_be_read_by_group() {
        let all = r#"[{"name":"picture.shadows"},{"name":"sound.muted"}]"#;
        assert_eq!(only_group(all, "Sound").unwrap(), r#"[{"name":"sound.muted"}]"#);
        assert!(only_group(all, "").unwrap().contains("shadows"));
        assert!(only_group(all, "video").is_err());
    }

    fn server(port: u16, allow_input: bool) -> Psconnector {
        let port = Arc::new(Port { port, conn: Mutex::new(None) });
        Psconnector { port, allow_input, host: None, tool_router: Psconnector::tool_router() }
    }

    /// A window that gives `reply` to each line, and the lines it got.
    async fn window(reply: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let (port, got) = (listener.local_addr().unwrap().port(), Arc::new(Mutex::new(Vec::new())));
        let lines = got.clone();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let lines = lines.clone();
                tokio::spawn(async move {
                    let (r, mut w) = sock.into_split();
                    let mut r = BufReader::new(r).lines();
                    while let Ok(Some(line)) = r.next_line().await {
                        lines.lock().await.push(line);
                        w.write_all(reply.as_bytes()).await.unwrap();
                    }
                });
            }
        });
        (port, got)
    }

    #[tokio::test]
    async fn macros_are_written_only_with_the_input_permission() {
        let (port, got) = window("ok {\"name\":\"Carve\"}\n").await;
        let save = || {
            let (name, script) = ("Carve".into(), "print(1)\n".into());
            Parameters(MacroSaveArgs { name, script, about: None, needs: None, limit_min: Some(5), options: None })
        };
        let delete = || Parameters(MacroNameArgs { name: "Carve".into() });
        let locked = server(port, false);
        for r in [locked.macro_save(save()).await, locked.macro_delete(delete()).await] {
            assert!(format!("{r:?}").contains("--allow-input"));
        }
        assert!(got.lock().await.is_empty(), "nothing was sent");
        let open = server(port, true);
        for r in [open.macro_save(save()).await, open.macro_delete(delete()).await] {
            assert_ne!(r.unwrap().is_error, Some(true));
        }
        let got: Vec<_> = got.lock().await.iter().map(|l| Command::parse_line(l).unwrap()).collect();
        let Command::MacroSave { script, limit_min: Some(5), needs: None, .. } = &got[0] else { panic!("{got:?}") };
        assert_eq!((script.as_str(), &got[1]), ("print(1)\n", &Command::MacroDelete("Carve".into())));
    }

    #[tokio::test]
    async fn a_trial_shows_where_it_ended() {
        let (port, got) = window("ok {\"passed\":false,\"at\":1.5,\"png\":\"QUJD\"}\n").await;
        let args = MacroTestArgs { name: "Carve".into(), recording: None, values: None };
        let shown = server(port, false).macro_test(Parameters(args)).await.unwrap();
        let shown = serde_json::to_value(shown).unwrap();
        assert_eq!(shown["content"][0]["text"], r#"{"at":1.5,"passed":false}"#);
        assert_eq!((&shown["content"][1]["type"], &shown["content"][1]["data"]), (&"image".into(), &"QUJD".into()));
        assert_eq!(*got.lock().await, [r#"{"macro_test":"Carve"}"#]);
    }

    /// Input stays locked however a folder is asked for.
    #[tokio::test]
    async fn a_folder_needs_the_input_permission() {
        let server = server(1, false);
        let changes = serde_json::json!({"folders.macros": "/tmp"}).as_object().unwrap().clone();
        let r = server.settings_set(Parameters(SettingsSetArgs { changes })).await.unwrap();
        assert!(format!("{r:?}").contains("--allow-input"));
    }
}

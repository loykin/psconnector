//! What an AI in the panel can do to write a macro for the player (ADR 0007): keep and change its own, look closely,
//! record, cut pictures, install what scripts need, and try a script against a recording. Running one on the PS5 and
//! deleting one wait for the player's yes on a card.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use psconnector::Frame;
use serde_json::{Value, json};

use super::card::{Card, Wants};
use super::controller::Controller;
use super::tools::{Time, WRITING, content, ok_of};
use crate::guide::shelf::{Did, Shelf};
use crate::macros::keep::{self, Draft, Kept, Shown};
use crate::macros::record::{self, Recorder};
use crate::macros::watch::{Camera, Watched, Watches};
use crate::macros::{Runner, install, tryout};
use crate::platform::files;
use psconnector_protocol::RunOptions;

pub(super) const ABOUT: &str = "A macro plays the game without you: a Python script that reads the screen and presses buttons. When the player asks for one, or for a change to one that macro_list calls yours, call macro_draft first: it says how a macro is written, and gives you more time and pictures. The player's own macros you can read to learn from, and not change. Do not guess what a screen looks like: see it with macro_look, and where the order or the time of things matters, record it with macro_watch. A script compares with pictures cut by macro_picture, not with what you think you saw. A recording is one time the game was played. Where the game shows something else each time, such as buttons to press, the script has to read it from the screen; playing the recorded presses again fits only a way that is always the same, with a check of the screen before and after. What the player may want to choose each time, such as how many or which kind, becomes one of the macro's options, which they set in the bar, and not a number in the script. Save with macro_save, and try it with macro_test against a recording until it passes. macro_run starts a macro on the PS5 and macro_delete deletes one of yours: call them only when the player asks for it, and the player then sees a card in the chat and decides. Do not ask for a yes in words before that, and never claim that a macro ran or was deleted without the tool's success. After a no, leave it and say how far you are. Before a run, check that the game is where the macro starts. A macro that was started goes on after your answer until it ends, its time is up, or someone stops it: see what it does with macro_status and macro_look, press nothing meanwhile, and stop it with macro_stop if it does what it should not. The player can also start it from the macro list in the bar at the bottom of the window. Say what you tried, and that a passed test does not show that the game does the same next time.";

/// Pictures for a question that writes a macro
const LOOKS: usize = 200;
/// Pictures one call brings at most
const AT_ONCE: usize = 12;
/// Bytes of pictures seen that are kept to cut from
const SEEN: usize = 150 << 20;
/// Longest recording, in seconds
const LONGEST: f64 = 60.0;
/// How long a card waits for the player
const WAITS: Duration = Duration::from_secs(120);
/// Longest macro_status waits for the end of a macro, in seconds
const FOLLOWS: f64 = 60.0;
const FULL: [u32; 4] = [0, 0, 1280, 720];

/// A picture the AI was shown, as the decoder gave it.
struct Seen {
    number: u64,
    /// The part of the screen, in 1280 × 720 coordinates
    region: [u32; 4],
    width: usize,
    height: usize,
    rgb: Vec<u8>,
    /// The height of the whole picture it is from
    stream: usize,
}

pub(super) struct Writer {
    pub(super) kept: Kept,
    pub(super) watches: Watches,
    /// Where the player's presses and the AI's are written down
    pub(super) recorder: Arc<Recorder>,
    /// Whether the player's pad is connected to this computer
    pub(super) pad: Box<dyn Fn() -> bool + Send>,
    /// Shows a line over the game
    pub(super) notice: Box<dyn Fn(&str) + Send>,
    /// Tells the bar that a macro was saved or deleted
    pub(super) changed: Box<dyn Fn() + Send>,
    /// What starts and stops macros, while there is a session
    pub(super) runner: Box<dyn Fn() -> Option<Arc<Mutex<Runner>>> + Send>,
    pub(super) waits: Duration,
    /// The player said no for this question: they are not asked again
    refused: bool,
    seen: VecDeque<Seen>,
    number: u64,
    /// Pictures cut for a macro that is not saved yet: its name, the file and what is in it
    cut: Vec<(String, String, Vec<u8>)>,
}

/// What the tools of one call work with.
pub(super) struct Call<'a> {
    pub(super) shelf: &'a Arc<Shelf>,
    pub(super) turn: u64,
    pub(super) active: &'a (dyn Fn() -> bool + Sync),
    pub(super) camera: Option<&'a Camera>,
    pub(super) looks: &'a std::cell::Cell<usize>,
    pub(super) controller: &'a mut Option<Controller>,
    pub(super) time: &'a Time,
}

impl Call<'_> {
    fn did(&self, did: Did) {
        self.shelf.did(self.turn, did);
    }

    fn check(&self) -> Result<()> {
        ensure!((self.active)(), "The player stopped this, chose another game or ended the session.");
        Ok(())
    }

    /// Whether the player lets the AI play.
    fn plays(&self) -> bool {
        self.controller.as_ref().is_some_and(Controller::is_allowed)
    }

    fn sleep(&self, until: Instant) -> Result<()> {
        loop {
            self.check()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
    }

    fn camera(&self) -> Result<&Camera> {
        self.camera.context("The screen is off for you.")
    }

    fn frame(&self) -> Result<Arc<Frame>> {
        let f = self.camera()?().context("There is no picture now.")?;
        ensure!(f.decoded_at.elapsed() < Duration::from_secs(3), "The picture stopped.");
        Ok(f)
    }

    fn take_look(&self) -> Result<()> {
        let left = self.looks.get().checked_sub(1);
        self.looks.set(left.context("You had all your pictures for this question.")?);
        Ok(())
    }
}

impl Writer {
    pub(super) fn new(kept: Kept, watches: Watches, recorder: Arc<Recorder>) -> Self {
        Self {
            kept,
            watches,
            recorder,
            pad: Box::new(|| false),
            notice: Box::new(|_| {}),
            changed: Box::new(|| {}),
            runner: Box::new(|| None),
            waits: WAITS,
            refused: false,
            seen: VecDeque::new(),
            number: 0,
            cut: Vec::new(),
        }
    }

    pub(super) fn call(&mut self, name: &str, a: &Value, c: &mut Call) -> Result<Value> {
        let result = self.answer(name, a, c);
        // for the live tests, where a real AI calls
        #[cfg(test)]
        println!(
            "{name} {a} -> {}",
            match &result {
                Ok(v) => v["content"][0]["text"].as_str().unwrap_or("a picture").chars().take(300).collect(),
                Err(e) => format!("error: {e:#}"),
            }
        );
        result
    }

    fn answer(&mut self, name: &str, a: &Value, c: &mut Call) -> Result<Value> {
        let text = |key: &str| a[key].as_str().with_context(|| format!("Missing {key}."));
        Ok(match name {
            "macro_list" => content(&self.kept.list().to_string()),
            "macro_read" => {
                let (name, file) = (text("name")?, a["file"].as_str());
                let read = match file.filter(|f| f.ends_with(".png")) {
                    Some(file) => {
                        // what a script kept is the screen too
                        ensure!(c.camera.is_some() || !file.starts_with("data/"), "The screen is off for you.");
                        let png = ok_of(self.kept.picture(name, file))?;
                        c.take_look()?;
                        json!({"content": [image(&png)]})
                    }
                    None => content(&ok_of(self.kept.read(name, file))?),
                };
                c.did(Did::ReadMacro(name.trim().into()));
                read
            }
            "macro_draft" => {
                let name = text("name")?;
                let about = ok_of(self.kept.draft(name))?;
                c.time.at_least(WRITING);
                if c.camera.is_some() {
                    c.looks.set(c.looks.get().max(LOOKS));
                }
                content(&format!("{about}\n\n{}", keep::guide()))
            }
            "macro_look" => self.look(a, c)?,
            "macro_watch" => content(&self.watch(a, c)?),
            "macro_picture" => content(&self.picture(a, text("name")?, text("file")?)?),
            "macro_install" => {
                let names: Vec<String> = serde_json::from_value(a["names"].clone()).context("names is a list.")?;
                install(&names, c.active)?;
                c.did(Did::Installed(names.join(", ")));
                content(&format!("{} can be used. Name it in needs too.", names.join(", ")))
            }
            "macro_save" => content(&self.save(a, c, text("name")?, text("script")?)?),
            "macro_test" => self.test(a, c, text("name")?)?,
            "macro_run" => content(&self.run(a, c, text("name")?)?),
            "macro_status" => {
                let lines = a["lines"].as_u64().unwrap_or(10).min(200) as usize;
                let end = Instant::now() + Duration::from_secs_f64(seconds(&a["wait"], FOLLOWS)?.unwrap_or(0.0));
                let runner = self.runner()?;
                while Instant::now() < end && runner.lock().unwrap().running.is_some() {
                    c.sleep(end.min(Instant::now() + Duration::from_millis(200)))?;
                }
                let status = runner.lock().unwrap().status_json(lines);
                content(&status.to_string())
            }
            "macro_stop" => {
                let runner = self.runner()?;
                let mut runner = runner.lock().unwrap();
                let name = runner.running.as_ref().map(|r| r.name.clone());
                ensure!(name.is_some() || runner.scheduled.is_some(), "No macro is running or scheduled.");
                runner.stop();
                name.into_iter().for_each(|n| c.did(Did::StoppedMacro(n)));
                content("Stop signal sent. All buttons are let go when it ended.")
            }
            "macro_delete" => content(&self.delete(c, text("name")?)?),
            _ => bail!("There is no such tool."),
        })
    }

    fn runner(&self) -> Result<Arc<Mutex<Runner>>> {
        (self.runner)().context("The session ended.")
    }

    /// Puts a card before the player and waits for a yes. Everything else is a no: Cancel, no answer, Stop, another
    /// game, or for a run the controller turned off.
    fn approved(&mut self, c: &Call, wants: Wants, shown: &Shown) -> Result<()> {
        ensure!(!self.refused, "The player said no for this question. Do not ask again: say how far you are.");
        let runs = matches!(wants, Wants::Run(_));
        let card = Arc::new(Card::new(wants, shown.def.clone(), shown.runs.clone()));
        ensure!(c.shelf.put_card(c.turn, &card), "The player stopped this.");
        // the panel may be closed, or show something else
        (self.notice)(&format!("AI Chat asks: {}", card.title()));
        let answer = c.time.without(|| {
            let end = Instant::now() + self.waits;
            loop {
                c.check()?;
                ensure!(!runs || c.plays(), "The player turned the controller off for you, so it was not run.");
                match card.answered() {
                    Some(true) => return Ok(()),
                    Some(false) => bail!("The player said no."),
                    None if Instant::now() >= end => bail!("The player did not answer, which is a no."),
                    None => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        c.shelf.take_card(&card);
        (self.notice)("");
        self.refused |= answer.is_err();
        answer
    }

    fn run(&mut self, a: &Value, c: &Call, name: &str) -> Result<String> {
        const OFF: &str = "You may start a macro only while the player lets you use the controller. Tell them to turn on the controller button below the chat's input and ask again.";
        ensure!(c.plays(), OFF);
        let shown = ok_of(self.kept.to_run(name))?;
        let options = RunOptions::from_json(a).map_err(|e| anyhow::anyhow!(e.0))?;
        let plan = ok_of(shown.def.plan_with(&options))?;
        let runner = self.runner()?;
        ok_of(runner.lock().unwrap().is_free())?;
        self.approved(c, Wants::Run(plan.clone()), &shown)?;
        ensure!(self.kept.is_as_shown(&shown), "The macro changed while the player looked at it. It was not run.");
        ok_of(runner.lock().unwrap().start_approved(&shown.def, plan, shown.digest.as_deref()))?;
        c.did(Did::Ran(shown.def.name.clone()));
        Ok(format!(
            "The player approved it and {} was started. What it prints and how it ends is in macro_status.",
            shown.def.name
        ))
    }

    fn delete(&mut self, c: &Call, name: &str) -> Result<String> {
        let shown = ok_of(self.kept.to_delete(name))?;
        let runner = self.runner()?;
        ok_of(runner.lock().unwrap().is_free())?;
        self.approved(c, Wants::Delete, &shown)?;
        {
            // nothing starts it meanwhile
            let runner = runner.lock().unwrap();
            ok_of(runner.is_free())?;
            ok_of(self.kept.delete(&shown))?;
        }
        c.did(Did::DeletedMacro(shown.def.name.clone()));
        (self.changed)();
        Ok(format!("The player approved it. {} was deleted. {}", shown.def.name, files::deleted_goes()))
    }

    fn recording(&self, a: &Value, c: &Call) -> Result<Watched> {
        let number = a["recording"].as_u64().context("recording is the number macro_watch gave.")?;
        self.watches.open(number, c.shelf.game())
    }

    /// Shows what was at `region` in full size, and keeps it to cut from. `stream` is the height of the whole picture.
    fn show(
        &mut self,
        (width, height, rgb): (usize, usize, Vec<u8>),
        region: [u32; 4],
        stream: usize,
        when: &str,
        shown: &mut Vec<Value>,
    ) -> Result<()> {
        let small = (width.min(1280), height.min(720));
        let png = if small == (width, height) {
            psconnector_protocol::png(width, height, &rgb, false)?
        } else {
            let all = Frame::new(width, height, psconnector::PixelFormat::Rgb8, rgb.clone(), 0);
            psconnector_protocol::png(small.0, small.1, &record::downscale(&all, record::FULL, small), false)?
        };
        self.number += 1;
        shown.push(json!({"type": "text", "text": format!("Picture {}, {when}, region {region:?}", self.number)}));
        shown.push(image(&png));
        self.seen.push_back(Seen { number: self.number, region, width, height, rgb, stream });
        while self.seen.len() > 1 && self.seen.iter().map(|s| s.rgb.len()).sum::<usize>() > SEEN {
            self.seen.pop_front();
        }
        Ok(())
    }

    fn look(&mut self, a: &Value, c: &Call) -> Result<Value> {
        let region = region(&a["region"])?.unwrap_or(FULL);
        let over = seconds(&a["over"], 10.0)?.unwrap_or(0.0);
        let count = match &a["count"] {
            Value::Null => {
                if over > 0.0 {
                    4
                } else {
                    1
                }
            }
            n => n.as_u64().filter(|n| (1..=AT_ONCE as u64).contains(n)).context("count is 1 to 12.")? as usize,
        };
        let step = if count > 1 { over / (count - 1) as f64 } else { 0.0 };
        let mut shown = Vec::new();
        c.camera()?;
        if a["recording"].is_null() {
            let start = Instant::now();
            // all are taken first: making them ready to send takes longer than the time between two
            let mut frames = Vec::new();
            for i in 0..count {
                c.sleep(start + Duration::from_secs_f64(step * i as f64))?;
                c.take_look()?;
                let f = c.frame()?;
                let at = start.elapsed().as_secs_f64();
                frames.push((at, f.height, part(f.width, f.height, f.rgb(), region)?));
            }
            for (at, stream, part) in frames {
                self.show(part, region, stream, &format!("now + {at:.2} s"), &mut shown)?;
            }
        } else {
            let w = self.recording(a, c)?;
            let at = seconds(&a["at"], LONGEST)?.unwrap_or(0.0);
            for i in 0..count {
                c.check()?;
                c.take_look()?;
                let n = w.at(at + step * i as f64);
                let when = format!("at {:.2} s of recording {}", w.pictures[n], w.number);
                self.show(part(w.width, w.height, &w.rgb(n)?, region)?, region, w.height, &when, &mut shown)?;
            }
        }
        c.did(Did::Screen);
        Ok(json!({"content": shown}))
    }

    fn watch(&mut self, a: &Value, c: &mut Call) -> Result<String> {
        let long = seconds(&a["seconds"], LONGEST)?.filter(|s| *s >= 1.0).context("seconds is 1 to 60.")?;
        c.frame()?;
        let camera = c.camera()?.clone();
        let plays = !a["steps"].is_null();
        ensure!(!plays || c.controller.is_some(), "The player has not turned the controller on for you.");
        let mut controller = if plays { c.controller.take() } else { None };
        let pad = (self.pad)();
        (self.notice)(&format!("Recording {long:.0} s for AI Chat"));
        let made = self.watches.record(c.shelf.game(), &camera, &self.recorder, || {
            let end = Instant::now() + Duration::from_secs_f64(long);
            if let Some(controller) = &mut controller {
                controller.play(&a["steps"], LONGEST, &self.recorder, c.active, &mut || Ok(()))?;
            }
            c.sleep(end)
        });
        (self.notice)("");
        if plays {
            *c.controller = controller;
            c.did(Did::Played);
        }
        let w = made?;
        c.did(Did::Watched);
        let pressed: Vec<_> = w.presses().iter().take(200).map(|(t, b)| json!([t, b.name()])).collect();
        let about = json!({
            "recording": w.number, "seconds": (w.seconds * 10.0).round() / 10.0, "pictures": w.pictures.len(),
            "presses": pressed, "sticks_and_touches": w.events.iter().any(|e| e.get("b").is_none()),
        });
        let missing = match (plays, pad) {
            (false, false) => {
                " The player's controller is not connected to this computer, so their presses are not in it."
            }
            _ => "",
        };
        Ok(format!(
            "{about} See it with macro_look and its number. What a press answers is on the screen a little before it: look at 0.2 s before the first press of each group, first whole, then the part that matters, and cut the symbols there with macro_picture.{missing}"
        ))
    }

    fn picture(&mut self, a: &Value, name: &str, file: &str) -> Result<String> {
        let number = a["picture"].as_u64().context("picture is the number macro_look gave.")?;
        let seen = self.seen.iter().find(|s| s.number == number);
        let seen = seen.with_context(|| format!("There is no picture {number} any more. Look again."))?;
        let [x, y, w, h] = region(&a["region"])?.unwrap_or(seen.region);
        let [sx, sy, sw, sh] = seen.region;
        ensure!(
            x >= sx && y >= sy && x + w <= sx + sw && y + h <= sy + sh,
            "The region is not in picture {number}, which shows {:?}.",
            seen.region
        );
        let across = |v: u32| (v - sx) as usize * seen.width / sw as usize;
        let down = |v: u32| (v - sy) as usize * seen.height / sh as usize;
        let (x0, x1, y0, y1) = (across(x), across(x + w), down(y), down(y + h));
        ensure!(x1 > x0 && y1 > y0, "The region is too small.");
        let rgb: Vec<u8> = (y0..y1)
            .flat_map(|row| &seen.rgb[(row * seen.width + x0) * 3..(row * seen.width + x1) * 3])
            .copied()
            .collect();
        let (low, high) = (rgb.iter().min().unwrap_or(&0), rgb.iter().max().unwrap_or(&0));
        ensure!(high - low > 24, "That part is all one colour: a script cannot find it. Cut one with something in it.");
        let png = with_stream((x1 - x0, y1 - y0), &rgb, seen.stream)?;
        let about = format!("{file}, {} × {} pixels, from region {:?}", x1 - x0, y1 - y0, [x, y, w, h]);
        if ok_of(self.kept.add(name, file, &png))? {
            return Ok(format!("Saved {about}."));
        }
        self.cut.retain(|(n, f, _)| (n.as_str(), f.as_str()) != (name, file));
        self.cut.push((name.into(), file.into(), png));
        Ok(format!("Cut {about}. It is saved with the macro {name}."))
    }

    fn save(&mut self, a: &Value, c: &Call, name: &str, script: &str) -> Result<String> {
        let needs = a.get("needs").filter(|n| !n.is_null()).cloned();
        let limit_min = a.get("limit_min").filter(|n| !n.is_null());
        let mut files: Vec<_> =
            self.cut.iter().filter(|(n, ..)| n == name).map(|(_, f, b)| (f.clone(), b.clone())).collect();
        if !a["recording"].is_null() {
            let w = self.recording(a, c)?;
            files.push((format!("recording-{}.json", w.number), w.to_macro()));
        }
        let added: Vec<_> = files.iter().map(|(f, _)| f.clone()).collect();
        let draft = Draft {
            name,
            about: a["about"].as_str(),
            script,
            needs: needs.map(serde_json::from_value).transpose().context("needs is a list of names.")?,
            limit_min: limit_min
                .map(|n| n.as_u64().and_then(|n| n.try_into().ok()).context("limit_min is a number of minutes."))
                .transpose()?,
            options: a.get("options").filter(|o| !o.is_null()).cloned(),
            files,
        };
        let saved = ok_of(self.kept.save(&draft))?;
        self.cut.retain(|(n, ..)| n != name);
        let (name, new) = (saved.name.clone(), saved.before.is_none());
        c.shelf.macro_saved(c.turn, saved);
        c.did(Did::SavedMacro(name.clone()));
        (self.changed)();
        let with = if added.is_empty() { String::new() } else { format!(" with {}", added.join(", ")) };
        Ok(format!("{} the macro {name}{with}. It was not run.", if new { "Saved" } else { "Changed" }))
    }

    fn test(&mut self, a: &Value, c: &Call, name: &str) -> Result<Value> {
        let (w, folder) = (self.recording(a, c)?, ok_of(self.kept.folder(name))?);
        let values = match &a["values"] {
            Value::Null => Default::default(),
            v => v.as_object().context("values is an object: each option's key and its value.")?.clone(),
        };
        let tried = tryout::run(&folder, &w, &values, &|| !(c.active)())?;
        c.did(Did::Tested(name.trim().into(), tried.passed));
        let result = json!({"passed": tried.passed, "result": tried.says, "printed": tried.log}).to_string();
        let mut shown = vec![json!({"type": "text", "text": result})];
        if !tried.passed && c.camera.is_some() && c.take_look().is_ok() {
            let n = w.at(tried.at);
            let when = format!("at {:.2} s, where it ended", w.pictures[n]);
            self.show((w.width, w.height, w.rgb(n)?), FULL, w.height, &when, &mut shown)?;
        }
        Ok(json!({"content": shown}))
    }
}

fn part(w: usize, h: usize, rgb: &[u8], region: [u32; 4]) -> Result<(usize, usize, Vec<u8>)> {
    crate::commands::part(w, h, rgb, region).context("There is nothing in that region.")
}

fn image(png: &[u8]) -> Value {
    json!({"type": "image", "mimeType": "image/png", "data": STANDARD.encode(png)})
}

/// A PNG that says how high the stream was, as the helper's `cut` writes it.
fn with_stream((w, h): (usize, usize), rgb: &[u8], stream: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut png = png::Encoder::new(&mut bytes, w as u32, h as u32);
    png.set_color(png::ColorType::Rgb);
    png.add_text_chunk("stream".into(), stream.to_string())?;
    png.write_header()?.write_image_data(rgb)?;
    Ok(bytes)
}

fn region(v: &Value) -> Result<Option<[u32; 4]>> {
    if v.is_null() {
        return Ok(None);
    }
    let r: [u32; 4] = serde_json::from_value(v.clone()).context("region is [x, y, width, height].")?;
    let [x, y, w, h] = r;
    let fits = w > 0 && h > 0 && x.saturating_add(w) <= 1280 && y.saturating_add(h) <= 720;
    ensure!(fits, "region is [x, y, width, height] within 1280 × 720.");
    Ok(Some(r))
}

fn seconds(v: &Value, most: f64) -> Result<Option<f64>> {
    if v.is_null() {
        return Ok(None);
    }
    let s = v.as_f64().filter(|s| (0.0..=most).contains(s));
    s.map(Some).with_context(|| format!("Times are in seconds, at most {most:.0}."))
}

/// The tools, without those that need the screen when it is off.
pub(super) fn list(sees: bool, steps: &Value) -> Vec<Value> {
    let tool = super::tools::tool;
    let string = |about: &str| json!({"type": "string", "description": about});
    let name = || string("The macro's name, as macro_list gives it");
    let area = || json!({"type": "array", "items": {"type": "integer"}, "minItems": 4, "maxItems": 4, "description": "[x, y, width, height] in 1280 × 720 coordinates; the whole screen if not given"});
    let recording = |about: &str| json!({"type": "integer", "description": about});
    let values = |about: &str| json!({"type": "object", "description": format!("For the options in its macro.json: each key with its value, such as {{\"count\": 10}}. {about}")});
    let mut all = vec![
        tool(
            "macro_list",
            "List the player's macros: what each does, and whether it is yours, which are those an AI wrote and may change.",
            json!({}),
            &[],
        ),
        tool(
            "macro_read",
            "Read a macro: its macro.json and the names of its files, or one of those files. Pictures too, such as the screens its last run kept under data/screens.",
            json!({"name": name(), "file": string("A name from its files, such as main.py")}),
            &["name"],
        ),
        tool(
            "macro_draft",
            "Call this first when the player asks for a macro or for a change to yours. It tells how a macro is written and what a script can call, and gives you 30 minutes and 200 pictures for this question.",
            json!({"name": string("What it is called, or will be: a few words, in the player's language")}),
            &["name"],
        ),
        tool(
            "macro_picture",
            "Cut a picture for a script to find on the screen out of one macro_look showed you, and keep it with the macro. Cut close around what stays the same.",
            json!({
                "name": name(),
                "picture": {"type": "integer", "description": "The number macro_look gave it"},
                "region": area(),
                "file": string("A new file name ending in .png"),
            }),
            &["name", "picture", "region", "file"],
        ),
        tool(
            "macro_install",
            "Install something for scripts before you test one. Names: python (Python, numpy, Pillow; always there), text (reading English), text-kor, text-jpn and other languages, opencv. Nothing else can be installed.",
            json!({"names": {"type": "array", "items": {"type": "string"}}}),
            &["names"],
        ),
        tool(
            "macro_save",
            "Save a new macro, or change one that is yours, only when the player asks for it. Give the whole script each time; what else you leave out stays as it is. It is not run. The player can undo a change in the chat.",
            json!({
                "name": string("A few words, in the player's language"),
                "about": string("One sentence on what it does, in the player's language"),
                "script": string("The whole main.py, 64 KB at most"),
                "needs": {"type": "array", "items": {"type": "string"}, "description": "What is installed for it, such as [\"text\", \"text-kor\"]"},
                "limit_min": {"type": "integer", "minimum": 0, "description": "Minutes it may run unless the player sets another limit; 0 for none"},
                "options": {"type": "array", "items": {"type": "object"}, "description": "What the player chooses in the bar before a run, read with ps.option(key), such as [{\"key\": \"count\", \"label\": \"How many\", \"min\": 0, \"max\": 99, \"default\": 0}, {\"key\": \"kind\", \"label\": \"Kind\", \"choices\": [\"a\", \"b\"]}, {\"key\": \"careful\", \"label\": \"Careful\", \"default\": false}]. Labels in the player's language. An empty list takes them away"},
                "recording": recording("Keeps the presses of this recording with the macro as recording-N.json, for ps.play. Only for a way that is the same each time"),
            }),
            &["name", "script"],
        ),
        tool(
            "macro_test",
            "Run a saved macro's script with a recording as its screen. Nothing reaches the PS5. At each press of the recording the screen waits for the script to press the same. Tells the first press that differs, with the screen there, and what the script printed. Sticks and touches are not compared.",
            json!({"name": name(), "recording": recording("The number macro_watch gave"), "values": values("Give what fits what was done in the recording.")}),
            &["name", "recording"],
        ),
        tool(
            "macro_run",
            "Start a macro on the PS5, yours or the player's, only when the player asks for it. They see a card with what it is and how long it may run, and decide: this waits for that, two minutes at most. Returns once it was started, not when it ends. Needs the controller button on.",
            json!({
                "name": name(),
                "limit_min": {"type": "integer", "minimum": 0, "description": "Minutes it may run; 0 for no limit, its own if not given. For a first try give a few"},
                "after": {"type": "string", "enum": ["none", "standby"], "description": "standby puts the PS5 in rest mode afterwards, only when the player asked for that"},
                "repeat": {"type": "integer", "minimum": 0, "description": "Recordings only: how many times it is played; 0 until stopped"},
                "values": values("The player sees them on the card. Its defaults where not given; what is set in the bar does not count."),
            }),
            &["name"],
        ),
        tool(
            "macro_status",
            "Which macro runs, for how long, the last lines it printed and how the last one ended.",
            json!({
                "lines": {"type": "integer", "minimum": 1, "maximum": 200, "description": "How many lines, 10 if not given"},
                "wait": {"type": "number", "minimum": 0, "maximum": FOLLOWS, "description": "Wait up to so many seconds for the macro to end first"},
            }),
            &[],
        ),
        tool(
            "macro_stop",
            "Stop the macro that runs, and cancel a scheduled one. Only when the player asks, or when one you started does what it should not.",
            json!({}),
            &[],
        ),
        tool(
            "macro_delete",
            "Delete a macro of yours with all its files, only when the player asks for it. They see a card and decide: this waits for that, two minutes at most.",
            json!({"name": name()}),
            &["name"],
        ),
    ];
    if sees {
        all.push(tool(
            "macro_look",
            "See a part of the screen in full size, now or in a recording, once or several times over some seconds. Each picture has a number for macro_picture.",
            json!({
                "region": area(),
                "over": {"type": "number", "description": "Seconds the pictures are spread over, at most 10"},
                "count": {"type": "integer", "minimum": 1, "maximum": AT_ONCE, "description": "How many; 1, or 4 with over"},
                "recording": recording("Look at this recording instead of the screen now"),
                "at": {"type": "number", "description": "Where in the recording, in seconds from its start"},
            }),
            &[],
        ));
        let mut args = json!({
            "seconds": {"type": "number", "minimum": 1, "maximum": LONGEST, "description": "How long, with the steps in it"},
        });
        let about = if steps.is_null() {
            "Record the screen, 10 pictures a second, and what the player presses meanwhile. Say first what they should do, as it starts at once. The last two recordings are kept."
        } else {
            args["steps"] = steps.clone();
            "Record the screen, 10 pictures a second, with the presses made meanwhile: your steps, or without steps those of the player showing how it is done. Say first what they should do, as it starts at once. The last two recordings are kept."
        };
        all.push(tool("macro_watch", about, args, &["seconds"]));
    }
    all
}

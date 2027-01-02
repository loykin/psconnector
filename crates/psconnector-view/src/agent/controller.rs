//! The player's controller in an AI's hands, for one question and only while the player lets it. What is pressed is
//! let go again before a call ends, however it ends.
use anyhow::{Context, Result, bail, ensure};
use psconnector::Button;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use crate::macros::record::Recorder;
use crate::session::Shared;

/// Longest one call may take: the program waits for it, and the player may want to say something
pub(super) const LONGEST: f64 = 20.0;
const STEPS: usize = 40;
/// Between two presses, for the game to see two
const GAP: f64 = 0.12;
/// From the last press to the picture of what it did, in seconds
const SETTLES: f64 = 0.5;
/// Pictures one call may bring, with the one at its end
pub(super) const PICTURES: usize = 6;
/// How often a hold looks whether it has to end
const TICK: Duration = Duration::from_millis(20);

/// Where presses go, and who else is at the controller.
pub(super) trait Pad: Send {
    fn button(&self, b: Button, down: bool);
    fn stick(&self, right: bool, x: f32, y: f32);
    /// Counts what the player does on their own pad
    fn moves(&self) -> u64;
    /// A macro plays
    fn taken(&self) -> bool;
}

struct Ps5(Weak<Shared>);

impl Pad for Ps5 {
    fn button(&self, b: Button, down: bool) {
        if let Some(s) = self.0.upgrade() {
            if down { s.client().press(b) } else { s.client().release(b) }
        }
    }

    fn stick(&self, right: bool, x: f32, y: f32) {
        if let Some(s) = self.0.upgrade() {
            s.client().stick(right, x, y);
        }
    }

    fn moves(&self) -> u64 {
        self.0.upgrade().map_or(0, |s| s.recorder.moves())
    }

    fn taken(&self) -> bool {
        self.0.upgrade().is_some_and(|s| s.playing.load(Ordering::SeqCst) || s.runner.lock().unwrap().running.is_some())
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Buttons { buttons: Vec<Button>, hold: f64, times: u32 },
    Stick { right: bool, x: f32, y: f32, hold: f64 },
    Wait(f64),
    Look,
}

impl Step {
    fn read(v: &Value, longest: f64) -> Result<Self> {
        let seconds = |key: &str, without: f64| match &v[key] {
            Value::Null => Ok(without),
            s => s.as_f64().filter(|s| (0.0..=longest).contains(s)).with_context(|| format!("{key} is in seconds.")),
        };
        if let Some(names) = v["button"].as_str() {
            let buttons = names.split('+').map(|name| {
                let name = name.trim();
                let b = Button::parse(name).with_context(|| format!("There is no button {name}."))?;
                // these leave the game: to the store, other people or rest mode
                ensure!(!matches!(b, Button::Ps | Button::Share), "{name} is the player's own.");
                Ok(b)
            });
            let times = v["times"].as_u64().unwrap_or(1).clamp(1, 50) as u32;
            return Ok(Self::Buttons { buttons: buttons.collect::<Result<_>>()?, hold: seconds("hold", 0.08)?, times });
        }
        if let Some(which) = v["stick"].as_str() {
            let right = match which {
                "left" => false,
                "right" => true,
                _ => bail!("stick is left or right."),
            };
            let axis = |key: &str| v[key].as_f64().unwrap_or(0.0).clamp(-1.0, 1.0) as f32;
            return Ok(Self::Stick { right, x: axis("x"), y: axis("y"), hold: seconds("hold", 0.3)? });
        }
        if v["look"] == true {
            return Ok(Self::Look);
        }
        ensure!(!v["wait"].is_null(), "A step has button, stick, wait or look.");
        Ok(Self::Wait(seconds("wait", 0.0)?))
    }

    fn seconds(&self) -> f64 {
        match self {
            Self::Buttons { hold, times, .. } => f64::from(*times) * (hold + GAP),
            Self::Stick { hold, .. } | Self::Wait(hold) => *hold,
            Self::Look => SETTLES,
        }
    }
}

fn read(steps: &Value, longest: f64) -> Result<Vec<Step>> {
    let steps = steps.as_array().context("Missing steps.")?;
    ensure!((1..=STEPS).contains(&steps.len()), "Give 1 to {STEPS} steps.");
    let mut steps = steps.iter().map(|s| Step::read(s, longest)).collect::<Result<Vec<_>>>()?;
    if steps.last() != Some(&Step::Look) {
        steps.push(Step::Look);
    }
    let looks = steps.iter().filter(|s| **s == Step::Look).count();
    ensure!(looks <= PICTURES, "One call brings at most {PICTURES} pictures, with the one at its end.");
    let all: f64 = steps.iter().map(Step::seconds).sum();
    ensure!(all <= longest, "These steps take {all:.0} s. One call may take {longest:.0} s.");
    Ok(steps)
}

/// A pad that also writes down what an AI does on it.
struct Told<'a> {
    pad: &'a dyn Pad,
    recorder: &'a Recorder,
}

impl Told<'_> {
    fn button(&self, b: Button, down: bool) {
        self.pad.button(b, down);
        self.recorder.sent_button(b, down);
    }

    fn stick(&self, right: bool, x: f32, y: f32) {
        self.pad.stick(right, x, y);
        self.recorder.sent_stick(right, x, y);
    }
}

/// What is held now; let go when this goes away, also with a panic.
struct Held<'a> {
    pad: &'a Told<'a>,
    buttons: BTreeSet<u8>,
    sticks: [bool; 2],
}

impl Held<'_> {
    fn let_go(&mut self) {
        for b in Button::ALL.into_iter().filter(|b| self.buttons.contains(&(*b as u8))) {
            self.pad.button(b, false);
        }
        self.buttons.clear();
        for right in [false, true] {
            if std::mem::take(&mut self.sticks[usize::from(right)]) {
                self.pad.stick(right, 0.0, 0.0);
            }
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.let_go();
    }
}

pub(super) struct Controller {
    pad: Box<dyn Pad>,
    /// The player's switch, which also ends what is under way
    allowed: Arc<AtomicBool>,
    /// What the player had done on their pad when the AI first took it. Anything more takes it back
    moves: Option<u64>,
}

impl Controller {
    pub(super) fn new(shared: Weak<Shared>, allowed: Arc<AtomicBool>) -> Self {
        Self { pad: Box::new(Ps5(shared)), allowed, moves: None }
    }

    /// Whether the player still lets it.
    pub(super) fn is_allowed(&self) -> bool {
        self.allowed.load(Ordering::Acquire)
    }

    /// Plays the steps of one call. `active` is whether the question is still one to answer, `look` takes a picture:
    /// where a step asks for it, and at the end. They may take `longest` seconds.
    pub(super) fn play(
        &mut self,
        steps: &Value,
        longest: f64,
        recorder: &Recorder,
        active: &dyn Fn() -> bool,
        look: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let steps = read(steps, longest)?;
        let before = *self.moves.get_or_insert_with(|| self.pad.moves());
        let may = || {
            ensure!(active(), "The player stopped this, chose another game or ended the session.");
            ensure!(self.allowed.load(Ordering::Acquire), "The player turned the controller off for you.");
            ensure!(self.pad.moves() == before, "The player took the controller. Leave it to them for this question.");
            ensure!(!self.pad.taken(), "A macro is playing.");
            Ok(())
        };
        let wait = |seconds: f64| -> Result<()> {
            let end = Instant::now() + Duration::from_secs_f64(seconds);
            loop {
                may()?;
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(());
                }
                std::thread::sleep(left.min(TICK));
            }
        };
        let pad = Told { pad: &*self.pad, recorder };
        let mut held = Held { pad: &pad, buttons: BTreeSet::new(), sticks: [false; 2] };
        may()?;
        for step in steps {
            match step {
                Step::Buttons { buttons, hold, times } => {
                    for _ in 0..times {
                        for &b in &buttons {
                            held.buttons.insert(b as u8);
                            pad.button(b, true);
                        }
                        wait(hold)?;
                        held.let_go();
                        wait(GAP)?;
                    }
                }
                Step::Stick { right, x, y, hold } => {
                    held.sticks[usize::from(right)] = true;
                    pad.stick(right, x, y);
                    wait(hold)?;
                    held.let_go();
                }
                Step::Wait(seconds) => wait(seconds)?,
                Step::Look => {
                    wait(SETTLES)?;
                    look()?;
                }
            }
        }
        Ok(())
    }
}

pub(super) const ABOUT: &str = "Press buttons and move sticks on the player's controller, then get the picture of what that did. Steps are played in order, each let go before the next. Put what you are sure of into one call, with look steps between them for more pictures: to read a list, move less than a page, look, move, look.";

pub(super) fn arguments() -> Value {
    json!({"steps": {"type": "array", "minItems": 1, "maxItems": STEPS, "items": {
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "button": {"type": "string", "description": "up down left right cross circle square triangle l1 r1 l2 r2 l3 r3 options touchpad; l1+cross for both at once"},
            "times": {"type": "integer", "minimum": 1, "maximum": 50, "description": "Presses of button, 1 if not given"},
            "stick": {"type": "string", "enum": ["left", "right"]},
            "x": {"type": "number", "description": "-1 left to 1 right"},
            "y": {"type": "number", "description": "-1 up to 1 down"},
            "hold": {"type": "number", "description": "Seconds to hold the button or stick"},
            "wait": {"type": "number", "description": "A step that only waits, in seconds"},
            "look": {"type": "boolean", "description": "A step that takes a picture. One is always taken at the end; at most 6 in a call"},
        }
    }, "description": "Each step has one of button, stick, wait or look. All together at most 20 seconds"}})
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    /// Writes down what it gets, and plays the player's part.
    #[derive(Clone, Default)]
    pub(in crate::agent) struct Fake {
        pub log: Arc<Mutex<Vec<String>>>,
        pub moves: Arc<AtomicU64>,
        pub macro_on: Arc<AtomicBool>,
    }

    impl Pad for Fake {
        fn button(&self, b: Button, down: bool) {
            self.log.lock().unwrap().push(format!("{}{}", if down { '+' } else { '-' }, b.name()));
        }
        fn stick(&self, right: bool, x: f32, y: f32) {
            self.log.lock().unwrap().push(format!("{} {x} {y}", if right { "right" } else { "left" }));
        }
        fn moves(&self) -> u64 {
            self.moves.load(Ordering::SeqCst)
        }
        fn taken(&self) -> bool {
            self.macro_on.load(Ordering::SeqCst)
        }
    }

    impl Fake {
        pub(in crate::agent) fn controller(&self) -> Controller {
            self.allowed_by(Arc::new(AtomicBool::new(true)))
        }

        pub(in crate::agent) fn allowed_by(&self, allowed: Arc<AtomicBool>) -> Controller {
            Controller { pad: Box::new(self.clone()), allowed, moves: None }
        }

        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    #[test]
    fn steps_are_played_in_order_and_let_go() {
        let pad = Fake::default();
        let steps = json!([
            {"button": "down", "times": 2, "hold": 0.01},
            {"button": "L1+cross"},
            {"stick": "right", "y": 2, "hold": 0.01},
            {"look": true},
            {"wait": 0.01},
        ]);
        let mut looks = 0;
        let mut look = || {
            looks += 1;
            Ok(())
        };
        pad.controller().play(&steps, LONGEST, &Recorder::default(), &|| true, &mut look).unwrap();
        assert_eq!(looks, 2, "the one asked for and the one at the end");
        let log = pad.log();
        assert_eq!(log[..4], ["+down", "-down", "+down", "-down"]);
        assert_eq!(log[4..6], ["+l1", "+cross"]);
        assert_eq!(log[8..], ["right 0 1", "right 0 0"]);
    }

    #[test]
    fn nothing_is_pressed_when_one_step_is_wrong() {
        let pad = Fake::default();
        for bad in [
            json!({"button": "ps"}),
            json!({"button": "cross+share"}),
            json!({"button": "jump"}),
            json!({"stick": "up"}),
            json!({"hold": 1}),
            json!({"wait": -1}),
            json!({"button": "cross", "hold": 1, "times": 50}),
        ] {
            assert!(
                pad.controller()
                    .play(&json!([{"button": "up"}, bad]), LONGEST, &Recorder::default(), &|| true, &mut || Ok(()))
                    .is_err(),
                "{bad}"
            );
        }
        assert!(pad.controller().play(&json!([]), LONGEST, &Recorder::default(), &|| true, &mut || Ok(())).is_err());
        assert!(pad.log().is_empty());
    }

    /// Whatever ends a hold lets go at once, and what the player took stays theirs for the question.
    #[test]
    fn the_player_gets_the_controller_back_at_once() {
        let long = json!([{"button": "r2", "hold": 15}]);
        for end in 0..4 {
            let pad = Fake::default();
            let mut c = pad.controller();
            let (allowed, stopped) = (c.allowed.clone(), AtomicBool::new(false));
            let started = Instant::now();
            std::thread::scope(|s| {
                s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(80));
                    match end {
                        0 => stopped.store(true, Ordering::SeqCst),
                        1 => allowed.store(false, Ordering::SeqCst),
                        2 => drop(pad.moves.fetch_add(1, Ordering::SeqCst)),
                        _ => pad.macro_on.store(true, Ordering::SeqCst),
                    }
                });
                assert!(
                    c.play(&long, LONGEST, &Recorder::default(), &|| !stopped.load(Ordering::SeqCst), &mut || Ok(()))
                        .is_err()
                );
            });
            assert!(started.elapsed() < Duration::from_secs(1));
            assert_eq!(pad.log(), ["+r2", "-r2"]);
            if end == 2 {
                assert!(
                    c.play(&json!([{"button": "up"}]), LONGEST, &Recorder::default(), &|| true, &mut || Ok(()))
                        .is_err()
                );
                assert_eq!(pad.log().len(), 2);
            }
        }
    }
}

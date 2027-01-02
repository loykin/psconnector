//! Any game controller SDL knows drives the PS5: Xbox, Switch, DualShock 4, 8BitDo and the many in its list. Runs on
//! its own thread; input goes to the same send queue as macro input. The DualSense has a driver of its own, and SDL
//! leaves it alone.
//!
//! Sticks are only sent when they move, so an idle pad does not override a macro's stick commands.

mod sdl;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use psconnector::Button;
use sdl3_sys::gamepad::*;
use sdl3_sys::joystick::{SDL_HAT_DOWN, SDL_HAT_LEFT, SDL_HAT_RIGHT, SDL_HAT_UP};

use super::{dualsense, switch2};
use crate::input::labels::Labels;
use crate::input::pads::{Change, Control, Pads};
use crate::input::sticks::Sticks;
use crate::platform::hid;
use sdl::{Event, Found, Input, Opened, Sdl};

/// How often SDL is asked for input while a pad is connected, and for new pads while there is none
const EVERY: Duration = Duration::from_millis(2);
const EVERY_WITHOUT_PAD: Duration = Duration::from_millis(250);
/// When it is made to look again for a pad it missed: this long after a device came or went. While a pad is connected
/// only then, as no input is read meanwhile.
const LOOK_AGAIN: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(3), Duration::from_secs(8)];
const LOOK_WITHOUT_PAD: Duration = Duration::from_secs(3);

/// A button of SDL's layout, which goes by the place, not by what is printed on it. Those without a place on a PS5
/// controller have a name.
fn control(b: SDL_GamepadButton, labels: &Labels) -> Control {
    match b {
        SDL_GAMEPAD_BUTTON_SOUTH => Button::Cross,
        SDL_GAMEPAD_BUTTON_EAST => Button::Circle,
        SDL_GAMEPAD_BUTTON_WEST => Button::Square,
        SDL_GAMEPAD_BUTTON_NORTH => Button::Triangle,
        SDL_GAMEPAD_BUTTON_LEFT_SHOULDER => Button::L1,
        SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER => Button::R1,
        SDL_GAMEPAD_BUTTON_BACK => Button::Share,
        SDL_GAMEPAD_BUTTON_START => Button::Options,
        SDL_GAMEPAD_BUTTON_GUIDE => Button::Ps,
        SDL_GAMEPAD_BUTTON_LEFT_STICK => Button::L3,
        SDL_GAMEPAD_BUTTON_RIGHT_STICK => Button::R3,
        SDL_GAMEPAD_BUTTON_DPAD_UP => Button::Up,
        SDL_GAMEPAD_BUTTON_DPAD_DOWN => Button::Down,
        SDL_GAMEPAD_BUTTON_DPAD_LEFT => Button::Left,
        SDL_GAMEPAD_BUTTON_DPAD_RIGHT => Button::Right,
        SDL_GAMEPAD_BUTTON_TOUCHPAD => Button::Touchpad,
        other => {
            let name = match other {
                // as Xbox numbers them
                SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1 => PADDLES[0],
                SDL_GAMEPAD_BUTTON_RIGHT_PADDLE2 => PADDLES[1],
                SDL_GAMEPAD_BUTTON_LEFT_PADDLE1 => PADDLES[2],
                SDL_GAMEPAD_BUTTON_LEFT_PADDLE2 => PADDLES[3],
                SDL_GAMEPAD_BUTTON_MISC1 => labels.extra(),
                SDL_GamepadButton(n) => return Control::Other(format!("Extra {n}")),
            };
            return Control::Other(name.into());
        }
    }
    .into()
}

const MICROSOFT: u16 = 0x045E;
/// What the window calls an Xbox Elite.
const XBOX_ELITE: &str = "Xbox Elite";
const PADDLES: [&str; 4] = ["Paddle 1", "Paddle 2", "Paddle 3", "Paddle 4"];

fn paddle(i: usize) -> Control {
    Control::Other(PADDLES[i].into())
}

/// What the window calls a pad: short, and the same on every system. The choice of buttons goes by it.
fn pad_name(found: &Found) -> String {
    const ELITE: [u16; 4] = [0x02E3, 0x0B00, 0x0B05, 0x0B22];
    if found.vendor == MICROSOFT {
        return if ELITE.contains(&found.product) { XBOX_ELITE } else { "Xbox" }.to_string();
    }
    let name = found.name.trim().trim_start_matches("Nintendo ");
    let name = name.trim_end_matches(" Controller").trim_end_matches(" Wireless");
    if name.is_empty() { "Controller" } else { name }.to_string()
}

/// The gamepads that are keyboards too, by their ids. SDL's own list leaves the keyboards out.
fn keyboards() -> Vec<(u16, u16)> {
    const DESKTOP: u16 = 1;
    const GAMEPAD: u16 = 5;
    const KEYBOARD: u16 = 6;
    let _listing = hid::one_at_a_time();
    let Ok(api) = hidapi::HidApi::new() else { return Vec::new() };
    let of = |usage| api.device_list().filter(move |d| d.usage_page() == DESKTOP && d.usage() == usage);
    of(GAMEPAD)
        .filter(|pad| of(KEYBOARD).any(|k| k.path() == pad.path()))
        .map(|d| (d.vendor_id(), d.product_id()))
        .collect()
}

/// The same for a pad SDL could not open.
fn keyboard_name(&(vendor, product): &(u16, u16)) -> String {
    pad_name(&Found { vendor, product, name: String::new(), labels: Labels::default() })
}

/// The buttons the pad has beyond those of a PS5 controller, for the list in Settings.
fn extra_buttons(found: &Found, opened: &Opened) -> Vec<Control> {
    // SDL names the paddles of every Elite, but not every system passes them on from a cable
    let no_paddles = found.vendor == MICROSOFT && opened.cable && !hid::XBOX_PADDLES_ON_CABLE;
    let extra = opened.buttons.iter().map(|b| control(*b, &found.labels)).filter(|c| matches!(c, Control::Other(_)));
    extra.filter(|c| !(no_paddles && c.key().starts_with("Paddle"))).collect()
}

pub(crate) struct Driver;

impl crate::input::ControllerDriver for Driver {
    fn name(&self) -> &'static str {
        "any gamepad (SDL)"
    }

    fn start(&self, ctx: &crate::input::DriverContext) -> Option<Arc<dyn crate::input::PadOutput>> {
        let pads = ctx.pads.clone();
        let started = std::thread::Builder::new().name("gamepads".into()).spawn(move || run(&pads));
        if let Err(e) = started {
            log::warn!("game controller input unavailable: {e}");
        }
        None
    }
}

/// Reads every pad there is, for the whole program.
fn run(pads: &Arc<Pads>) {
    let mut sdl = match Sdl::start(&dualsense::IDS) {
        Ok(s) => s,
        Err(e) => {
            log::warn!("game controller input unavailable: {e}");
            return;
        }
    };
    let mut connected: HashMap<sdl::Id, (String, Reader)> = HashMap::new();
    let mut paddles: HashMap<sdl::Id, hid::PaddleReader> = HashMap::new();
    let (mut devices, mut changed, mut looks) = (sdl.devices_changed(), Instant::now(), 0);
    let (mut looked, mut asked) = (Instant::now(), false);
    loop {
        let now = sdl.devices_changed();
        if now != devices {
            (devices, changed, looks) = (now, Instant::now(), 0);
            pads.devices_changed();
        }
        let after_change = LOOK_AGAIN.get(looks).is_some_and(|after| changed.elapsed() >= *after);
        let mut look = after_change;
        if looked.elapsed() >= LOOK_WITHOUT_PAD {
            // not while another driver's pad is played with, unless the user has just allowed one that was blocked
            look |= pads.all().is_empty() || (pads.blocked().is_some() && hid::may_read_keyboards());
            looked = Instant::now();
        }
        if look {
            sdl.look_again();
            looked = Instant::now();
            looks += usize::from(after_change);
            let blocked = if hid::may_read_keyboards() { None } else { keyboards().first().map(keyboard_name) };
            if let Some(pad) = &blocked
                && !asked
            {
                asked = true;
                log::warn!("game controller {pad}: the system does not let the app read it yet");
                hid::ask_to_read_keyboards();
            }
            pads.set_blocked(blocked);
        }
        while let Some((id, event)) = sdl.next() {
            match event {
                Event::Connected(found) if switch2::is(found.vendor, found.product) => switch2::take(pads.clone()),
                Event::Connected(found) => {
                    let pad = pad_name(&found);
                    match sdl.open(id) {
                        Ok(opened) => {
                            let raw_axes = opened.raw_axes;
                            let layout = if raw_axes.is_some() { ", which SDL has no layout for" } else { "" };
                            log::info!("game controller: {pad} ({}{layout})", found.name);
                            pads.connected(&pad, found.labels);
                            pads.has(&pad, extra_buttons(&found, &opened));
                            if pad == XBOX_ELITE {
                                if let Some(advice) = hid::XBOX_PADDLE_ADVICE {
                                    pads.advise(&pad, advice);
                                }
                                if !opened.cable {
                                    paddles.extend(hid::PaddleReader::start().map(|r| (id, r)));
                                }
                            }
                            connected.insert(id, (pad, Reader::new(raw_axes, found.labels)));
                        }
                        Err(e) => log::warn!("game controller {pad}: {e}"),
                    }
                }
                Event::Disconnected => {
                    sdl.close(id);
                    paddles.remove(&id);
                    if let Some((pad, _)) = connected.remove(&id) {
                        log::info!("game controller gone: {pad}");
                        pads.gone(&pad);
                    }
                }
                Event::Input(input) => {
                    if let Some((pad, reader)) = connected.get_mut(&id) {
                        pads.apply(pad, reader.read(input));
                    }
                }
            }
        }
        for (id, reader) in &paddles {
            let Some((pad, _)) = connected.get(id) else { continue };
            while let Some(held) = reader.next() {
                read_paddles(pads, pad, held);
            }
        }
        std::thread::sleep(if connected.is_empty() { EVERY_WITHOUT_PAD } else { EVERY });
    }
}

fn read_paddles(pads: &Pads, pad: &str, held: [bool; 4]) {
    pads.has(pad, (0..PADDLES.len()).map(paddle));
    pads.apply(pad, held.into_iter().enumerate().map(|(i, down)| Change::Button(paddle(i), down)));
}

/// Turns one pad's input into what all pads share.
#[derive(Default)]
struct Reader {
    sticks: Sticks,
    /// Axes of a pad without a layout
    raw_axes: usize,
    hat: u8,
    labels: Labels,
}

impl Reader {
    fn new(raw_axes: Option<usize>, labels: Labels) -> Self {
        Self { raw_axes: raw_axes.unwrap_or(0), labels, ..Self::default() }
    }

    fn read(&mut self, input: Input) -> Vec<Change> {
        match input {
            Input::Button(b, down) => vec![Change::Button(control(b, &self.labels), down)],
            Input::Axis(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, v) => vec![trigger(false, v)],
            Input::Axis(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, v) => vec![trigger(true, v)],
            Input::Axis(SDL_GAMEPAD_AXIS_LEFTX, v) => self.stick(0, v),
            Input::Axis(SDL_GAMEPAD_AXIS_LEFTY, v) => self.stick(1, v),
            Input::Axis(SDL_GAMEPAD_AXIS_RIGHTX, v) => self.stick(2, v),
            Input::Axis(SDL_GAMEPAD_AXIS_RIGHTY, v) => self.stick(3, v),
            Input::Axis(..) => Vec::new(),
            Input::RawButton(n, down) => vec![Change::Button(Control::Other(format!("Button {}", n + 1)), down)],
            // the left stick is first on nearly every pad; the right one follows where there is nothing else
            Input::RawAxis(i, v) if i < 2 || (i < 4 && self.raw_axes == 4) => self.stick(i.into(), v),
            Input::RawAxis(..) => Vec::new(),
            Input::Hat(now) => {
                let before = std::mem::replace(&mut self.hat, now);
                [
                    (SDL_HAT_UP, Button::Up),
                    (SDL_HAT_DOWN, Button::Down),
                    (SDL_HAT_LEFT, Button::Left),
                    (SDL_HAT_RIGHT, Button::Right),
                ]
                .into_iter()
                .filter(|(bit, _)| (before ^ now) & bit != 0)
                .map(|(bit, b)| Change::Button(b.into(), now & bit != 0))
                .collect()
            }
        }
    }

    /// One axis moved: 0/1 left x/y, 2/3 right x/y. y points down, as the PS5 has it.
    fn stick(&mut self, axis: usize, v: i16) -> Vec<Change> {
        self.sticks.set_raw(axis, part(v));
        let right = axis >= 2;
        self.sticks.changed(right).map(|(x, y)| Change::Stick { right, x, y }).into_iter().collect()
    }
}

fn part(v: i16) -> f32 {
    (f32::from(v) / f32::from(i16::MAX)).max(-1.0)
}

fn trigger(right: bool, v: i16) -> Change {
    Change::Trigger { right, value: part(v).max(0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(vendor: u16, product: u16, name: &str) -> String {
        pad_name(&Found { vendor, product, name: name.into(), labels: Labels::default() })
    }

    #[test]
    fn a_pad_has_a_short_name() {
        assert_eq!(named(0x045E, 0x0B12, "Xbox Series X Controller"), "Xbox");
        assert_eq!(named(0x045E, 0x0B00, "Xbox One Elite 2 Controller"), "Xbox Elite");
        assert_eq!(named(0x057E, 0x2009, "Nintendo Switch Pro Controller"), "Switch Pro");
        assert_eq!(named(0x1234, 1, "Some Wireless Controller"), "Some");
        assert_eq!(named(0, 0, ""), "Controller");
    }

    #[test]
    fn buttons_go_by_their_place_and_extra_ones_by_name() {
        let mut r = Reader::new(None, Labels::default());
        let cross = Change::Button(Button::Cross.into(), true);
        assert_eq!(r.read(Input::Button(SDL_GAMEPAD_BUTTON_SOUTH, true)), [cross]);
        let paddle = Change::Button(Control::Other("Paddle 1".into()), true);
        assert_eq!(r.read(Input::Button(SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1, true)), [paddle]);
    }

    /// Nobody has to press a paddle to find it in Settings.
    #[test]
    fn a_pad_says_which_extra_buttons_it_has() {
        let found = Found { vendor: MICROSOFT, product: 0x0B05, name: String::new(), labels: Labels::default() };
        let buttons = vec![SDL_GAMEPAD_BUTTON_SOUTH, SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1, SDL_GAMEPAD_BUTTON_LEFT_PADDLE1];
        let mut opened = Opened { raw_axes: None, buttons, cable: false };
        let paddles = ["Paddle 1", "Paddle 3"].map(|p| Control::Other(p.into()));
        assert_eq!(extra_buttons(&found, &opened), paddles);
        opened.cable = true;
        assert_eq!(extra_buttons(&found, &opened).is_empty(), !hid::XBOX_PADDLES_ON_CABLE);
    }

    #[test]
    fn paddles_read_apart_can_be_chosen_for() {
        let (p, sent) = crate::input::pads::tests::pads(serde_json::json!({}));
        p.connected(XBOX_ELITE, Labels::default());
        read_paddles(&p, XBOX_ELITE, [false; 4]);
        assert!((0..4).all(|i| p.controls(XBOX_ELITE).contains(&paddle(i))));
        p.choose(XBOX_ELITE, &paddle(2), Some(Button::Touchpad));
        read_paddles(&p, XBOX_ELITE, [false, false, true, false]);
        read_paddles(&p, XBOX_ELITE, [true, false, true, false]);
        assert_eq!(sent.take().len(), 1, "one press, and nothing for the paddle without a choice");
        read_paddles(&p, XBOX_ELITE, [false; 4]);
        assert_eq!(sent.take().len(), 1);
    }

    #[test]
    fn an_idle_pad_sends_nothing_and_centering_is_sent_once() {
        let mut r = Reader::new(None, Labels::default());
        assert_eq!(r.read(Input::Axis(SDL_GAMEPAD_AXIS_LEFTX, 900)), [], "drift inside the dead zone is ignored");
        let up = r.read(Input::Axis(SDL_GAMEPAD_AXIS_LEFTY, i16::MIN));
        assert!(matches!(up[..], [Change::Stick { right: false, y: -1.0, .. }]), "{up:?}");
        let middle = Change::Stick { right: false, x: 0.0, y: 0.0 };
        assert_eq!(r.read(Input::Axis(SDL_GAMEPAD_AXIS_LEFTY, 0)), [middle]);
        assert_eq!(r.read(Input::Axis(SDL_GAMEPAD_AXIS_LEFTY, 30)), []);
        let pulled = Change::Trigger { right: true, value: 1.0 };
        assert_eq!(r.read(Input::Axis(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, i16::MAX)), [pulled]);
    }

    #[test]
    fn a_pad_without_a_layout_has_numbered_buttons_a_d_pad_and_sticks() {
        let mut r = Reader::new(Some(4), Labels::default());
        assert_eq!(r.read(Input::RawButton(0, true)), [Change::Button(Control::Other("Button 1".into()), true)]);
        assert_eq!(r.read(Input::Hat(SDL_HAT_UP)), [Change::Button(Button::Up.into(), true)]);
        let turned = [Change::Button(Button::Up.into(), false), Change::Button(Button::Left.into(), true)];
        assert_eq!(r.read(Input::Hat(SDL_HAT_LEFT)), turned);
        let right = Change::Stick { right: true, x: 1.0, y: 0.0 };
        assert_eq!(r.read(Input::RawAxis(2, i16::MAX)), [right]);
        // more axes: some are triggers, and which differs
        assert_eq!(Reader::new(Some(6), Labels::default()).read(Input::RawAxis(2, i16::MAX)), []);
    }
}

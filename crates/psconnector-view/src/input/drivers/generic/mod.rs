//! A game controller connected to this computer (DualSense, Xbox pad, ...) drives the PS5, like the
//! official Remote Play app. Runs on its own thread; input goes to the same send queue as macro input.
//! A pad the system shows gilrs without any buttons is read through the system's own controller support.
//!
//! Sticks are only sent when they move, so an idle pad does not override a macro's stick commands.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gilrs::{Axis, Button as Pad, EventType, Gamepad, GamepadId, GilrsBuilder};
use psconnector::Button;

use super::switch2;
use crate::input::pads::{Change, Control, Pads};
use crate::input::sticks::Sticks;
use crate::platform;

/// How often the time from the pad's report to sending it is logged (only when there was input)
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// Time from the OS reporting a pad event to it being handed to the stream, in microseconds.
#[derive(Default)]
struct Delay {
    samples: Vec<u64>,
    since: Option<std::time::Instant>,
}

impl Delay {
    fn add(&mut self, at: std::time::SystemTime) {
        if let Ok(d) = std::time::SystemTime::now().duration_since(at) {
            self.samples.push(d.as_micros() as u64);
        }
        let since = *self.since.get_or_insert_with(std::time::Instant::now);
        if since.elapsed() >= REPORT_EVERY && !self.samples.is_empty() {
            self.samples.sort_unstable();
            let n = self.samples.len();
            let pct = |p: usize| self.samples[(n * p / 100).min(n - 1)] as f64 / 1000.0;
            log::info!(
                "pad: {n} events in 10 s, report-to-send p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms",
                pct(50),
                pct(99),
                *self.samples.last().unwrap() as f64 / 1000.0
            );
            self.samples.clear();
            self.since = Some(std::time::Instant::now());
        }
    }
}

fn map(b: Pad) -> Option<Button> {
    Some(match b {
        Pad::South => Button::Cross,
        Pad::East => Button::Circle,
        Pad::West => Button::Square,
        Pad::North => Button::Triangle,
        Pad::LeftTrigger => Button::L1,
        Pad::RightTrigger => Button::R1,
        Pad::LeftTrigger2 => Button::L2,
        Pad::RightTrigger2 => Button::R2,
        Pad::Select => Button::Share,
        Pad::Start => Button::Options,
        Pad::Mode => Button::Ps,
        Pad::LeftThumb => Button::L3,
        Pad::RightThumb => Button::R3,
        Pad::DPadUp => Button::Up,
        Pad::DPadDown => Button::Down,
        Pad::DPadLeft => Button::Left,
        Pad::DPadRight => Button::Right,
        _ => return None,
    })
}

/// A pad button gilrs leaves unnamed (the DualSense touchpad click, paddles, anything on a pad nobody knows), by
/// its raw code, which depends on the system.
fn unnamed(raw: u32) -> Control {
    const BUTTONS: u32 = 9; // the usage page
    match (platform::hid::unnamed_button(raw), raw >> 16, raw & 0xFFFF) {
        (Some(b), ..) => b.into(),
        (None, 0 | BUTTONS, n) => Control::Other(format!("Button {n}")),
        (None, page, n) => Control::Other(format!("Button {page}-{n}")),
    }
}

/// Whether gilrs finds nothing to press on this pad (an Xbox pad on a cable, on macOS).
fn reads_nothing(p: &Gamepad<'_>) -> bool {
    [Pad::South, Pad::North, Pad::West].iter().all(|b| p.button_code(*b).is_none())
        && [Axis::LeftStickX, Axis::LeftStickY].iter().all(|a| p.axis_code(*a).is_none())
}

/// What the window calls a pad: its model where a driver knows it, else the system's name for it.
fn pad_name(vendor: Option<u16>, product: Option<u16>, system: &str) -> String {
    const MICROSOFT: u16 = 0x045E;
    const ELITE: [u16; 4] = [0x02E3, 0x0B00, 0x0B05, 0x0B22];
    // the battery and the choice of buttons go by the name, so this must not depend on the system
    if let Some(model) = vendor.zip(product).and_then(|(v, p)| super::dualsense::model(v, p)) {
        return model.to_string();
    }
    if vendor == Some(MICROSOFT) {
        return if product.is_some_and(|p| ELITE.contains(&p)) { "Xbox Elite" } else { "Xbox" }.to_string();
    }
    if switch2::is(vendor, product) {
        return switch2::NAME.to_string();
    }
    // to keep the bar short
    system.trim_end_matches(" Wireless Controller").to_string()
}

/// The stick slot (0/1 left x/y, 2/3 right x/y) and value, y pointing down as the PS5 expects, for a gilrs
/// axis; None for an axis that is not a stick.
fn stick_axis(axis: Axis, v: f32) -> Option<(usize, f32)> {
    // gilrs Y points up, the PS5 expects Y down
    match axis {
        Axis::LeftStickX => Some((0, v)),
        Axis::LeftStickY => Some((1, -v)),
        Axis::RightStickX => Some((2, v)),
        Axis::RightStickY => Some((3, -v)),
        _ => None,
    }
}

/// Any pad gilrs knows: buttons and sticks. Plays nothing of the console's output.
pub(crate) struct Driver;

impl crate::input::ControllerDriver for Driver {
    fn name(&self) -> &'static str {
        "any gamepad (gilrs)"
    }

    fn start(&self, ctx: &crate::input::DriverContext) -> Option<Arc<dyn crate::input::PadOutput>> {
        spawn(ctx.pads.clone());
        None
    }
}

/// Starts the controller thread. Runs for the whole program.
fn spawn(pads: Arc<Pads>) {
    std::thread::spawn(move || {
        // no force feedback: nothing here makes the pad rumble, and gilrs's rumble thread wakes every tick
        let mut gilrs = match GilrsBuilder::new().with_force_feedback(false).build() {
            Ok(g) => g,
            Err(e) => {
                log::warn!("game controller input unavailable: {e}");
                return;
            }
        };
        let mut connected: HashMap<GamepadId, (String, Option<Reader>)> = HashMap::new();
        let mut delay = Delay::default();
        loop {
            // wakes as soon as the OS reports input; nothing else runs on this thread, so no timeout
            let Some(ev) = gilrs.next_event_blocking(None) else { continue };
            match ev.event {
                // pads show up a moment after start (as Connected events), not right away
                EventType::Connected => {
                    let p = gilrs.gamepad(ev.id);
                    let pad = pad_name(p.vendor_id(), p.product_id(), p.os_name());
                    log::info!("game controller: {pad}");
                    pads.connected(&pad);
                    // one that is read elsewhere is only watched here for being connected
                    let reader = if switch2::is(p.vendor_id(), p.product_id()) {
                        switch2::take(pads.clone());
                        None
                    } else if reads_nothing(&p) {
                        read_through_system(p.os_name(), &pad, &pads);
                        None
                    } else {
                        Some(Reader::new(|a| p.axis_code(a).is_some()))
                    };
                    connected.insert(ev.id, (pad, reader));
                }
                EventType::Disconnected => {
                    if let Some((pad, _)) = connected.remove(&ev.id) {
                        pads.gone(&pad);
                    }
                }
                event => {
                    if let Some((pad, Some(reader))) = connected.get_mut(&ev.id) {
                        pads.apply(pad, reader.read(event));
                        if matches!(
                            event,
                            EventType::ButtonPressed(..) | EventType::ButtonReleased(..) | EventType::AxisChanged(..)
                        ) {
                            delay.add(ev.time);
                        }
                    }
                }
            }
        }
    });
}

/// Reads a pad gilrs cannot through the system's controller support, if the system has that.
fn read_through_system(system_name: &str, pad: &str, pads: &Arc<Pads>) {
    let (name, pads, sticks) = (pad.to_owned(), pads.clone(), Mutex::new(Sticks::default()));
    let read = platform::system_pad::read(system_name, move |change| {
        let change = match change {
            Change::Stick { right, x, y } => {
                let mut s = sticks.lock().unwrap();
                let i = if right { 2 } else { 0 };
                s.set_raw(i, x);
                s.set_raw(i + 1, y);
                s.changed(right).map(|(x, y)| Change::Stick { right, x, y })
            }
            other => Some(other),
        };
        pads.apply(&name, change);
    });
    if !read {
        log::warn!("{pad}: the system reports no buttons for it");
    }
}

/// Turns one pad's gilrs events into what all pads share.
struct Reader {
    sticks: Sticks,
    /// L2 / R2 have said how far they are pulled; until then they are pressed or released
    analog_trigger: [bool; 2],
    /// Stick axes gilrs has a name for on this pad
    named: [bool; 4],
}

impl Reader {
    fn new(has: impl Fn(Axis) -> bool) -> Self {
        let named = [Axis::LeftStickX, Axis::LeftStickY, Axis::RightStickX, Axis::RightStickY].map(has);
        Self { sticks: Sticks::default(), analog_trigger: [false; 2], named }
    }

    fn read(&mut self, event: EventType) -> Option<Change> {
        match event {
            EventType::ButtonChanged(t @ (Pad::LeftTrigger2 | Pad::RightTrigger2), value, _) => {
                let right = t == Pad::RightTrigger2;
                self.analog_trigger[usize::from(right)] = true;
                Some(Change::Trigger { right, value })
            }
            EventType::ButtonPressed(b, code) | EventType::ButtonReleased(b, code) => {
                let down = matches!(event, EventType::ButtonPressed(..));
                let control = match b {
                    Pad::LeftTrigger2 if self.analog_trigger[0] => return None,
                    Pad::RightTrigger2 if self.analog_trigger[1] => return None,
                    b => map(b).map_or_else(|| unnamed(code.into_u32()), Into::into),
                };
                Some(Change::Button(control, down))
            }
            EventType::AxisChanged(axis, v, code) => {
                let (i, v) = match stick_axis(axis, v) {
                    Some(known) => known,
                    None => {
                        let i = platform::hid::unnamed_axis(code.into_u32()).filter(|i| !self.named[*i])?;
                        (i, v)
                    }
                };
                self.sticks.set_raw(i, v);
                let right = i >= 2;
                self.sticks.changed(right).map(|(x, y)| Change::Stick { right, x, y })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dualsense_is_named_by_its_ids_not_by_the_system() {
        assert_eq!(pad_name(Some(0x054C), Some(0x0DF2), "HID 준수 게임 컨트롤러"), "DualSense Edge");
        assert_eq!(pad_name(Some(0x054C), Some(0x0CE6), "DualSense Wireless Controller"), "DualSense");
        assert_eq!(pad_name(Some(0x045E), Some(0x0B12), "Xbox Wireless Controller"), "Xbox");
        assert_eq!(pad_name(Some(0x045E), Some(0x0B00), "Controller"), "Xbox Elite", "on a cable");
        assert_eq!(pad_name(None, None, "Some pad"), "Some pad");
    }

    #[test]
    fn a_button_nobody_knows_has_a_name_of_its_own() {
        assert_eq!(unnamed(0x0009_0015), Control::Other("Button 21".into()));
        assert_eq!(unnamed(0x000C_0223), Control::Other("Button 12-547".into()));
    }

    #[test]
    fn idle_pad_sends_nothing_and_centering_is_sent_once() {
        let mut s = Sticks::default();
        let set = |s: &mut Sticks, axis, v| {
            let (i, v) = stick_axis(axis, v).unwrap();
            s.set_raw(i, v);
        };
        set(&mut s, Axis::LeftStickX, 0.03);
        assert_eq!(s.changed(false), None, "drift inside the dead zone is ignored");
        set(&mut s, Axis::LeftStickY, 1.0);
        assert_eq!(s.changed(false), Some((0.03, -1.0)), "up on the pad is negative Y on the PS5");
        assert_eq!(s.changed(false), None);
        set(&mut s, Axis::LeftStickX, 0.0);
        set(&mut s, Axis::LeftStickY, 0.02);
        assert_eq!(s.changed(false), Some((0.0, 0.0)));
        assert_eq!(s.changed(false), None);
    }
}

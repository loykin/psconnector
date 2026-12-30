//! A game controller connected to this computer (DualSense, Xbox pad, ...) drives the PS5, like the
//! official Remote Play app. Runs on its own thread; input goes to the same send queue as macro input.
//!
//! Sticks are only sent when they move, so an idle pad does not override a macro's stick commands.
//! While Record is on, everything sent is also handed to the recorder.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gilrs::{Axis, Button as Pad, EventType, Gilrs, GilrsBuilder};
use psconnector::{Button, Client};

use crate::input::sticks::Sticks;

/// How often the time from the pad's report to sending it is logged (only when there was input)
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// L2 / R2 once the pad has reported how far they are pulled (sent as that instead of pressed / released).
fn is_analog(b: Button, analog_trigger: &[bool; 2]) -> bool {
    match b {
        Button::L2 => analog_trigger[0],
        Button::R2 => analog_trigger[1],
        _ => false,
    }
}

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

/// PS5 buttons for pad buttons gilrs leaves unnamed (the DualSense touchpad click, the Edge's extra
/// buttons), by their raw code, which depends on the system.
fn unnamed(raw: u32) -> Option<Button> {
    crate::platform::hid::unnamed_button(raw)
}

/// What the window calls a pad: its model where a driver knows it, else the system's name for it.
fn pad_name(vendor: Option<u16>, product: Option<u16>, system: &str) -> String {
    // the battery is shown for a pad whose name says DualSense, so this must not depend on the system
    match vendor.zip(product).and_then(|(v, p)| super::dualsense::model(v, p)) {
        Some(model) => model.to_string(),
        // to keep the bar short
        None => system.trim_end_matches(" Wireless Controller").to_string(),
    }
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
        let client = ctx.client.clone();
        spawn(move || client(), ctx.pad_name.clone(), ctx.recorder.clone());
        None
    }
}

/// Starts the controller thread. `name` holds the connected pad's name for the window.
/// `client` gives the current connection (it changes when the viewer reconnects; None = not connected,
/// input is dropped). Runs for the whole program.
fn spawn(
    client: impl Fn() -> Option<Arc<Client>> + Send + 'static,
    name: Arc<Mutex<Option<String>>>,
    recorder: Arc<crate::macros::record::Recorder>,
) {
    std::thread::spawn(move || {
        // no force feedback: nothing here makes the pad rumble, and gilrs's rumble thread wakes every tick
        let mut gilrs = match GilrsBuilder::new().with_force_feedback(false).build() {
            Ok(g) => g,
            Err(e) => {
                log::warn!("game controller input unavailable: {e}");
                return;
            }
        };
        // pads show up a moment after start (as Connected events), not right away
        let update_name = |g: &Gilrs| {
            let first = g.gamepads().next().map(|(_, p)| pad_name(p.vendor_id(), p.product_id(), p.os_name()));
            if let Some(n) = &first {
                log::info!("game controller: {n}");
            }
            *name.lock().unwrap() = first;
        };
        let mut sticks = Sticks::default();
        // L2 / R2 go as how far they are pulled once the pad reports that; until then as pressed / released
        let mut analog_trigger = [false; 2];
        let mut logged = std::collections::HashSet::new();
        let mut delay = Delay::default();
        loop {
            // wakes as soon as the OS reports input; nothing else runs on this thread, so no timeout
            let Some(ev) = gilrs.next_event_blocking(None) else { continue };
            if matches!(
                ev.event,
                EventType::ButtonPressed(..) | EventType::ButtonReleased(..) | EventType::AxisChanged(..)
            ) {
                delay.add(ev.time);
            }
            match ev.event {
                // buttons gilrs has no name for: the touchpad click is one of them
                EventType::ButtonPressed(Pad::Unknown, code) | EventType::ButtonReleased(Pad::Unknown, code) => {
                    let down = matches!(ev.event, EventType::ButtonPressed(..));
                    match (unnamed(code.into_u32()), client()) {
                        (Some(b), Some(c)) => {
                            if down {
                                c.press(b);
                            } else {
                                c.release(b);
                            }
                            recorder.button(b, down);
                        }
                        (None, _) if down && logged.insert(code) => {
                            log::debug!("pad: unmapped button {code} (raw {:#x})", code.into_u32());
                        }
                        _ => {}
                    }
                }
                EventType::ButtonChanged(t @ (Pad::LeftTrigger2 | Pad::RightTrigger2), v, _) => {
                    let right = t == Pad::RightTrigger2;
                    analog_trigger[usize::from(right)] = true;
                    if let Some(c) = client() {
                        c.trigger(right, v);
                    }
                }
                EventType::ButtonPressed(b, _) => {
                    if let (Some(b), Some(c)) = (map(b), client()) {
                        if !is_analog(b, &analog_trigger) {
                            c.press(b);
                        }
                        recorder.button(b, true);
                    }
                }
                EventType::ButtonReleased(b, _) => {
                    if let (Some(b), Some(c)) = (map(b), client()) {
                        if !is_analog(b, &analog_trigger) {
                            c.release(b);
                        }
                        recorder.button(b, false);
                    }
                }
                EventType::AxisChanged(axis, v, _) => {
                    if let Some((i, v)) = stick_axis(axis, v)
                        && let right = i >= 2
                        && let Some((x, y)) = {
                            sticks.set_raw(i, v);
                            sticks.changed(right)
                        }
                        && let Some(c) = client()
                    {
                        c.stick(right, x, y);
                        recorder.stick(right, x, y);
                    }
                }
                EventType::Connected => update_name(&gilrs),
                EventType::Disconnected => {
                    // let go of everything the pad might have been holding
                    if let Some(c) = client() {
                        for b in Button::ALL {
                            c.release(b);
                        }
                        for right in [false, true] {
                            c.stick(right, 0.0, 0.0);
                        }
                    }
                    sticks = Sticks::default();
                    update_name(&gilrs);
                }
                _ => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dualsense_is_named_by_its_ids_not_by_the_system() {
        assert_eq!(pad_name(Some(0x054C), Some(0x0DF2), "HID 준수 게임 컨트롤러"), "DualSense Edge");
        assert_eq!(pad_name(Some(0x054C), Some(0x0CE6), "DualSense Wireless Controller"), "DualSense");
        assert_eq!(pad_name(Some(0x045E), Some(0x0B12), "Xbox Wireless Controller"), "Xbox");
        assert_eq!(pad_name(None, None, "Some pad"), "Some pad");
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

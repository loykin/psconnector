//! Buttons, sticks and triggers read from the DualSense's own full input report.
//!
//! Over Bluetooth the pad switches to its full report (0x31) once its calibration is read or an output
//! report is written, which touch, motion, trigger effects and haptics all need. macOS then passes no button
//! changes on to programs that read the pad through it (its HID elements describe the short report). Layout as the
//! Linux driver (hid-playstation) reads it.

use psconnector::Button;

use crate::input::pads::Change;
use crate::input::sticks::Sticks;

/// Button state, sticks (0-255, 128 centred, y down) and triggers (0-255) in one report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    buttons: u32,
    sticks: [u8; 4],
    triggers: [u8; 2],
}

/// Report bit → button: (byte from the start of the payload, bit mask, button). The d-pad is a hat whose
/// four directions take the next bits of `State::buttons`.
const BITS: [(usize, u8, Button); 12] = [
    (7, 0x10, Button::Square),
    (7, 0x20, Button::Cross),
    (7, 0x40, Button::Circle),
    (7, 0x80, Button::Triangle),
    (8, 0x01, Button::L1),
    (8, 0x02, Button::R1),
    (8, 0x10, Button::Share),
    (8, 0x20, Button::Options),
    (8, 0x40, Button::L3),
    (8, 0x80, Button::R3),
    (9, 0x01, Button::Ps),
    (9, 0x02, Button::Touchpad),
];

/// The d-pad hat value (0 = up, clockwise to 7 = up-left, 8 = none) as up / right / down / left.
fn hat(v: u8) -> [bool; 4] {
    match v {
        0 => [true, false, false, false],
        1 => [true, true, false, false],
        2 => [false, true, false, false],
        3 => [false, true, true, false],
        4 => [false, false, true, false],
        5 => [false, false, true, true],
        6 => [false, false, false, true],
        7 => [true, false, false, true],
        _ => [false; 4],
    }
}

const DPAD: [Button; 4] = [Button::Up, Button::Right, Button::Down, Button::Left];

/// A full input report (Bluetooth 0x31, or USB 0x01); `None` for the short Bluetooth report.
pub(super) fn parse(report: &[u8]) -> Option<State> {
    let base = match report.first()? {
        0x01 if report.len() >= 64 => 1,
        0x31 if report.len() >= 78 => 2,
        _ => return None,
    };
    let p = &report[base..];
    let mut buttons = 0u32;
    for (i, &(byte, mask, _)) in BITS.iter().enumerate() {
        if p[byte] & mask != 0 {
            buttons |= 1 << i;
        }
    }
    for (i, on) in hat(p[7] & 0x0F).into_iter().enumerate() {
        if on {
            buttons |= 1 << (12 + i);
        }
    }
    Some(State { buttons, sticks: [p[0], p[1], p[2], p[3]], triggers: [p[4], p[5]] })
}

fn button(i: usize) -> Button {
    if i < 12 { BITS[i].2 } else { DPAD[i - 12] }
}

/// Turns successive reports into changes to send.
#[derive(Default)]
pub(super) struct Tracker {
    last: Option<State>,
    sticks: Sticks,
}

impl Tracker {
    pub(super) fn update(&mut self, now: State) -> Vec<Change> {
        let before = self.last.unwrap_or_default();
        self.last = Some(now);
        let mut out = Vec::new();
        let changed = before.buttons ^ now.buttons;
        for i in 0..16 {
            if changed & (1 << i) != 0 {
                out.push(Change::Button(button(i).into(), now.buttons & (1 << i) != 0));
            }
        }
        for (i, &v) in now.sticks.iter().enumerate() {
            self.sticks.set_raw(i, ((f32::from(v) - 128.0) / 127.0).clamp(-1.0, 1.0));
        }
        for right in [false, true] {
            if let Some((x, y)) = self.sticks.changed(right) {
                out.push(Change::Stick { right, x, y });
            }
        }
        for (i, right) in [false, true].into_iter().enumerate() {
            if before.triggers[i] != now.triggers[i] {
                out.push(Change::Trigger { right, value: f32::from(now.triggers[i]) / 255.0 });
            }
        }
        out
    }

    /// The pad went away: everything released.
    pub(super) fn release_all(&mut self) -> Vec<Change> {
        let idle = State { buttons: 0, sticks: [128; 4], triggers: [0; 2] };
        let mut out = self.update(idle);
        self.last = None;
        // a stick already centred is not "changed"; say so anyway
        for right in [false, true] {
            if !out.iter().any(|c| matches!(c, Change::Stick { right: r, .. } if *r == right)) {
                out.push(Change::Stick { right, x: 0.0, y: 0.0 });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cable's report has the same after its first byte as Bluetooth's after its second.
    #[test]
    fn a_report_over_usb_says_the_same() {
        let bt = bt(|p| p[7] = 0x20 | 0x02);
        let mut usb = vec![0x01];
        usb.extend_from_slice(&bt[2..65]);
        assert_eq!((usb.len(), parse(&usb)), (64, parse(&bt)));
    }

    fn bt(f: impl Fn(&mut [u8])) -> Vec<u8> {
        let mut r = vec![0u8; 78];
        r[0] = 0x31;
        let p = &mut r[2..];
        p[..4].copy_from_slice(&[128; 4]);
        p[7] = 0x08; // d-pad released
        f(p);
        r
    }

    #[test]
    fn buttons_dpad_sticks_and_triggers_become_changes() {
        let mut t = Tracker::default();
        assert_eq!(t.update(parse(&bt(|_| {})).unwrap()), vec![]);
        let pressed = parse(&bt(|p| {
            p[7] = 0x20 | 0x02; // cross, d-pad right
            p[9] = 0x02; // touchpad click
            p[0] = 255; // left stick right
            p[5] = 200; // R2
        }))
        .unwrap();
        let c = t.update(pressed);
        assert!(c.contains(&Change::Button(Button::Cross.into(), true)));
        assert!(c.contains(&Change::Button(Button::Right.into(), true)));
        assert!(c.contains(&Change::Button(Button::Touchpad.into(), true)));
        assert!(c.contains(&Change::Stick { right: false, x: 1.0, y: 0.0 }));
        assert!(
            c.iter()
                .any(|c| matches!(c, Change::Trigger { right: true, value } if (*value - 200.0 / 255.0).abs() < 1e-6))
        );
        assert_eq!(t.update(pressed), vec![], "no change, nothing sent");
        let released = t.update(parse(&bt(|_| {})).unwrap());
        assert!(released.contains(&Change::Button(Button::Cross.into(), false)));
        assert!(released.contains(&Change::Stick { right: false, x: 0.0, y: 0.0 }));
    }

    #[test]
    fn the_short_bluetooth_report_has_no_buttons_here() {
        assert_eq!(parse(&[0x01; 10]), None);
    }

    #[test]
    fn up_left_on_the_hat_is_two_directions() {
        assert_eq!(hat(7), [true, false, false, true]);
        assert_eq!(hat(8), [false; 4]);
    }
}

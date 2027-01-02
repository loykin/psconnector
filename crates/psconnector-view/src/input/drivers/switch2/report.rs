//! The Switch 2 Pro Controller's report and its sticks' calibration.

use psconnector::Button;

use crate::input::pads::{Change, Control};
use crate::input::sticks::Sticks;

pub(super) const ID: u8 = 9;

/// A bit of the three button bytes: a button every pad has, or one by the name printed on it. Bits without a button
/// are empty.
const BITS: [Result<Button, &str>; 21] = [
    Ok(Button::Cross),
    Ok(Button::Circle),
    Ok(Button::Square),
    Ok(Button::Triangle),
    Ok(Button::R1),
    Ok(Button::R2),
    Ok(Button::Options),
    Ok(Button::R3),
    Ok(Button::Down),
    Ok(Button::Right),
    Ok(Button::Left),
    Ok(Button::Up),
    Ok(Button::L1),
    Ok(Button::L2),
    Ok(Button::Share),
    Ok(Button::L3),
    Ok(Button::Ps),
    Err("Capture"),
    Err("GR"),
    Err("GL"),
    Err("C"),
];

pub(super) fn extra_buttons() -> impl Iterator<Item = Control> {
    BITS.iter().filter_map(|b| b.err()).filter(|name| !name.is_empty()).map(|name| Control::Other(name.into()))
}

/// Two 12-bit numbers in three bytes.
fn pair(b: &[u8]) -> [f32; 2] {
    let x = u16::from(b[0]) | u16::from(b[1] & 0x0F) << 8;
    let y = u16::from(b[1] >> 4) | u16::from(b[2]) << 4;
    [f32::from(x), f32::from(y)]
}

/// The command that reads 64 bytes of the pad's memory. Nothing here writes to it.
pub(super) fn read_memory(address: u32) -> [u8; 16] {
    let mut c = [0x02, 0x91, 0, 0x01, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    c[12..].copy_from_slice(&address.to_le_bytes());
    c
}

/// One stick: its middle, and how far it goes from there up (or right) and down (or left).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stick {
    middle: [f32; 2],
    up: [f32; 2],
    down: [f32; 2],
}

impl Stick {
    /// None where the memory holds no calibration (all ones, or zeros)
    fn parse(b: &[u8]) -> Option<Self> {
        let s = Self { middle: pair(b.get(..3)?), up: pair(b.get(3..6)?), down: pair(b.get(6..9)?) };
        let travel = s.up.iter().chain(&s.down);
        (s.middle.iter().all(|m| (1000.0..3100.0).contains(m)) && travel.copied().all(|t| (500.0..2500.0).contains(&t)))
            .then_some(s)
    }

    /// -1 to 1, y up
    fn place(&self, raw: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| {
            let off = raw[i] - self.middle[i];
            (off / if off < 0.0 { self.down[i] } else { self.up[i] }).clamp(-1.0, 1.0)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Calibration([Stick; 2]);

impl Default for Calibration {
    fn default() -> Self {
        // about what these sticks reach
        Self([Stick { middle: [2048.0; 2], up: [1500.0; 2], down: [1500.0; 2] }; 2])
    }
}

impl Calibration {
    /// From the replies to reading the factory's values of the left and right stick, then the player's own.
    pub(super) fn of(replies: &[Vec<u8>]) -> Self {
        const HEADER: usize = 0x10;
        const FACTORY: usize = HEADER + 0x28;
        const OWN: [u8; 2] = [0xB2, 0xA1];
        let mut all = Self::default();
        for (i, stick) in all.0.iter_mut().enumerate() {
            let factory = replies.get(i).and_then(|r| Stick::parse(r.get(FACTORY..)?));
            let own = replies.get(i + 2).and_then(|r| Stick::parse(r.get(HEADER..)?.strip_prefix(&OWN)?));
            if let Some(s) = own.or(factory) {
                *stick = s;
            }
        }
        all
    }
}

/// Turns successive reports into changes.
pub(super) struct Tracker {
    buttons: u32,
    sticks: Sticks,
    calibration: Calibration,
}

impl Tracker {
    pub(super) fn new(calibration: Calibration) -> Self {
        Self { buttons: 0, sticks: Sticks::default(), calibration }
    }

    pub(super) fn update(&mut self, report: &[u8]) -> Vec<Change> {
        let mut out = Vec::new();
        if report.len() < 12 || report[0] != ID {
            return out;
        }
        let now = u32::from_le_bytes([report[3], report[4], report[5], 0]);
        let changed = now ^ std::mem::replace(&mut self.buttons, now);
        for (i, b) in BITS.iter().enumerate().filter(|(i, _)| changed & (1 << i) != 0) {
            let control = b.map_or_else(|name| Control::Other(name.into()), Control::from);
            out.push(Change::Button(control, now & (1 << i) != 0));
        }
        for (i, right) in [false, true].into_iter().enumerate() {
            let [x, y] = self.calibration.0[i].place(pair(&report[6 + 3 * i..]));
            self.sticks.set_raw(2 * i, x);
            self.sticks.set_raw(2 * i + 1, -y);
            if let Some((x, y)) = self.sticks.changed(right) {
                out.push(Change::Stick { right, x, y });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(x: u16, y: u16) -> [u8; 3] {
        [x as u8, (x >> 8) as u8 | (y << 4) as u8, (y >> 4) as u8]
    }

    /// A report as the pad sends it at rest.
    const REST: [u8; 12] = [9, 0x69, 0x1B, 0, 0, 0, 0xAB, 0xC7, 0x88, 0xA3, 0x38, 0x83];

    fn calibrated() -> Calibration {
        let mut factory = vec![0xFF; 0x50];
        let middle = [packed(0x7AB, 0x88C), packed(1400, 1500), packed(1600, 1500)].concat();
        factory[0x38..0x41].copy_from_slice(&middle);
        let mut own = vec![0xFF; 0x50];
        own[0x10..0x12].copy_from_slice(&[0xB2, 0xA1]);
        own[0x12..0x1B].copy_from_slice(&[packed(0x8A3, 0x833), packed(1500, 1500), packed(1500, 1500)].concat());
        Calibration::of(&[factory.clone(), factory, vec![0xFF; 0x50], own])
    }

    #[test]
    fn the_extra_buttons_have_names() {
        let names: Vec<_> = extra_buttons().map(|c| c.key().to_owned()).collect();
        assert_eq!(names, ["Capture", "GR", "GL", "C"]);
    }

    #[test]
    fn rest_is_the_middle_and_the_end_is_full() {
        let mut t = Tracker::new(calibrated());
        assert!(t.update(&REST).is_empty());
        let mut full = REST;
        full[6..9].copy_from_slice(&packed(0x7AB + 1400, 0x88C + 1500));
        assert_eq!(t.update(&full), [Change::Stick { right: false, x: 1.0, y: -1.0 }], "up is negative on the PS5");
    }

    #[test]
    fn buttons_are_by_place_and_extra_ones_by_name() {
        let mut t = Tracker::new(calibrated());
        let mut r = REST;
        r[3..6].copy_from_slice(&[0x01, 0x20, 0x08]);
        let down = [Change::Button(Button::Cross.into(), true), Change::Button(Button::L2.into(), true)];
        let c = t.update(&r);
        assert_eq!(c[..2], down);
        assert_eq!(c[2], Change::Button(Control::Other("GL".into()), true));
        assert!(t.update(&r).is_empty());
        assert_eq!(t.update(&REST).len(), 3);
        assert!(t.update(&[5; 64]).is_empty(), "another kind of report");
    }

    #[test]
    fn memory_without_a_calibration_is_not_taken_for_one() {
        assert_eq!(Calibration::of(&[vec![0xFF; 0x50], vec![0; 0x50], vec![]]), Calibration::default());
    }
}

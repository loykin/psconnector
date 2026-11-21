//! Controller input: turns button events and stick state into PS5 feedback data.
//!
//! Only the stream task sends (`stream.rs`). This module only builds the data.

use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Up,
    Down,
    Left,
    Right,
    L1,
    R1,
    L2,
    R2,
    Cross,
    Circle,
    Square,
    Triangle,
    Options,
    Share,
    Ps,
    L3,
    R3,
    Touchpad,
}

impl Button {
    pub const ALL: [Button; 18] = [
        Button::Up,
        Button::Down,
        Button::Left,
        Button::Right,
        Button::L1,
        Button::R1,
        Button::L2,
        Button::R2,
        Button::Cross,
        Button::Circle,
        Button::Square,
        Button::Triangle,
        Button::Options,
        Button::Share,
        Button::Ps,
        Button::L3,
        Button::R3,
        Button::Touchpad,
    ];

    fn id(self) -> u8 {
        0x80 + self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Button::Up => "up",
            Button::Down => "down",
            Button::Left => "left",
            Button::Right => "right",
            Button::L1 => "l1",
            Button::R1 => "r1",
            Button::L2 => "l2",
            Button::R2 => "r2",
            Button::Cross => "cross",
            Button::Circle => "circle",
            Button::Square => "square",
            Button::Triangle => "triangle",
            Button::Options => "options",
            Button::Share => "share",
            Button::Ps => "ps",
            Button::L3 => "l3",
            Button::R3 => "r3",
            Button::Touchpad => "touchpad",
        }
    }

    pub fn parse(s: &str) -> Option<Button> {
        let s = s.to_ascii_lowercase();
        Button::ALL.into_iter().find(|b| b.name() == s)
    }

    /// 3-byte event: `0x80, button id, state`. From options onward the id is 0x20 higher when pressed.
    fn event(self, pressed: bool) -> [u8; 3] {
        let mut id = self.id();
        if id >= 0x8C && pressed {
            id += 0x20;
        }
        [0x80, id, if pressed { 0xFF } else { 0x00 }]
    }
}

/// Analog trigger event: `0x80, 0x86 (L2) / 0x87 (R2), how far it is pulled (0-255)`.
pub fn trigger_event(right: bool, value: u8) -> [u8; 3] {
    [0x80, if right { Button::R2 } else { Button::L2 }.id(), value]
}

/// What the console sends for the controller (with a DualSense connected).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PadFeedback {
    /// motor strengths, 0-255: left is the heavy (low-frequency) one
    Rumble { left: u8, right: u8 },
    /// adaptive trigger effects: a mode and 10 bytes of parameters per trigger, as the DualSense takes them
    TriggerEffects { left_mode: u8, right_mode: u8, left: [u8; 10], right: [u8; 10] },
    /// light bar colour, player number and related settings
    PadInfo { player: u8, light_bar: [u8; 3], motion_reset: bool, haptic_intensity: u8, trigger_intensity: u8 },
}

impl PadFeedback {
    /// Parses a non-protobuf DATA chunk (layouts as chiaki-ng reads them).
    pub(crate) fn parse(data_type: u8, b: &[u8]) -> Option<Self> {
        use crate::net::takion::data_type::*;
        match data_type {
            RUMBLE if b.len() >= 3 => Some(Self::Rumble { left: b[1], right: b[2] }),
            TRIGGER_EFFECTS if b.len() >= 25 => Some(Self::TriggerEffects {
                left_mode: b[1],
                right_mode: b[2],
                left: b[5..15].try_into().ok()?,
                right: b[15..25].try_into().ok()?,
            }),
            PAD_INFO if b.len() == 0x19 => Some(Self::PadInfo {
                player: b[8],
                light_bar: [b[9], b[10], b[11]],
                motion_reset: b[12] != 0,
                haptic_intensity: b[20],
                trigger_intensity: b[21],
            }),
            PAD_INFO if b.len() == 0x11 => Some(Self::PadInfo {
                player: b[0],
                light_bar: [b[1], b[2], b[3]],
                motion_reset: b[4] != 0,
                haptic_intensity: b[12],
                trigger_intensity: b[13],
            }),
            _ => None,
        }
    }
}

/// Width and height of the touchpad in the coordinates touch events use (the DualSense's own).
pub const TOUCHPAD_SIZE: (u16, u16) = (1920, 1080);

/// 5-byte touch event: `0xD0` (finger down or moved) / `0xC0` (lifted), the finger's id (7 bits), then x and
/// y as 12 bits each. The same layout chiaki uses.
pub fn touch_event(id: u8, down: bool, x: u16, y: u16) -> [u8; 5] {
    let (x, y) = (x.min(0xFFF), y.min(0xFFF));
    [if down { 0xD0 } else { 0xC0 }, id & 0x7F, (x >> 4) as u8, (((x & 0xF) << 4) as u8) | (y >> 8) as u8, y as u8]
}

/// Sends the last few events together, so a lost packet's event is still in the next one.
pub struct EventHistory {
    events: VecDeque<Vec<u8>>,
    pub sequence: u16,
}

impl EventHistory {
    const MAX: usize = 5;

    pub fn new() -> Self {
        Self { events: VecDeque::new(), sequence: 0 }
    }

    /// Puts a new event first and returns the data to send (newest → oldest).
    pub fn push(&mut self, button: Button, pressed: bool) -> Vec<u8> {
        self.push_raw(button.event(pressed).to_vec())
    }

    /// Puts any encoded event first (touch events are 5 bytes) and returns the data to send.
    pub fn push_raw(&mut self, event: Vec<u8>) -> Vec<u8> {
        self.events.push_front(event);
        self.events.truncate(Self::MAX);
        self.data()
    }

    pub fn data(&self) -> Vec<u8> {
        self.events.iter().flatten().copied().collect()
    }
}

impl Default for EventHistory {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sticks {
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub motion: Motion,
}

/// The pad's motion sensors, in the axes the DualSense reports them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// angular velocity, rad/s
    pub gyro: [f32; 3],
    /// acceleration, in g (gravity included)
    pub accel: [f32; 3],
    /// orientation quaternion x, y, z, w
    pub orient: [f32; 4],
}

impl Default for Motion {
    /// A pad lying still: no rotation, gravity along y.
    fn default() -> Self {
        Self { gyro: [0.0; 3], accel: [0.0, 1.0, 0.0], orient: [0.0, 0.0, 0.0, 1.0] }
    }
}

impl Motion {
    /// 17 bytes as the console takes them (chiaki's layout): 0xA0, gyro and accel as u16 little-endian
    /// over -30..30 rad/s and -5..5 g, then the orientation packed into 32 bits.
    fn bytes(&self) -> [u8; 17] {
        let scale = |v: f32, max: f32| (65535.0 * ((v.clamp(-max, max) + max) / (2.0 * max))) as u16;
        let mut b = [0u8; 17];
        b[0] = 0xA0;
        for i in 0..3 {
            b[1 + i * 2..3 + i * 2].copy_from_slice(&scale(self.gyro[i], 30.0).to_le_bytes());
            b[7 + i * 2..9 + i * 2].copy_from_slice(&scale(self.accel[i], 5.0).to_le_bytes());
        }
        b[13..17].copy_from_slice(&compress_quat(self.orient).to_le_bytes());
        b
    }
}

/// The largest component's index and sign, then the other three as 9 bits each (they lie within ±1/√2).
fn compress_quat(q: [f32; 4]) -> u32 {
    let largest = (1..4).fold(0, |l, i| if q[i].abs() > q[l].abs() { i } else { l });
    let mut r = u32::from(q[largest] < 0.0) | ((largest as u32) << 1);
    let h = std::f32::consts::FRAC_1_SQRT_2;
    for (i, qi) in (0..4).filter(|&i| i != largest).enumerate() {
        let v = (q[qi].clamp(-h, h) + h) * (0x1FF as f32 / (2.0 * h));
        r |= (v as u32) << (3 + i * 9);
    }
    r
}

fn axis(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 0x7FFF as f32) as i16
}

impl Sticks {
    /// 28-byte PS5 state: 17 motion + 4 sticks (i16, big-endian) + 0 0 + 1 (report as DS4).
    pub fn state_data(&self) -> Vec<u8> {
        let mut buf = self.motion.bytes().to_vec();
        for v in [self.left.0, self.left.1, self.right.0, self.right.1] {
            buf.extend_from_slice(&axis(v).to_be_bytes());
        }
        buf.extend_from_slice(&[0, 0, 1]);
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_pad_gives_the_idle_motion_bytes() {
        // what was sent before motion was read (as pyremoteplay sends it)
        let idle =
            [0xA0, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0x99, 0x99, 0xFF, 0x7F, 0xFE, 0xF7, 0xEF, 0x1F];
        assert_eq!(Motion::default().bytes(), idle);
    }

    #[test]
    fn motion_is_scaled_and_clamped() {
        let m = Motion { gyro: [30.0, -30.0, 99.0], accel: [5.0, -5.0, 0.0], orient: [0.0, 0.0, 0.0, -1.0] };
        let b = m.bytes();
        assert_eq!((&b[1..3], &b[3..5], &b[5..7]), (&[0xFF, 0xFF][..], &[0, 0][..], &[0xFF, 0xFF][..]));
        assert_eq!((&b[7..9], &b[9..11]), (&[0xFF, 0xFF][..], &[0, 0][..]));
        assert_eq!(u32::from_le_bytes(b[13..17].try_into().unwrap()) & 7, 0b111, "w largest and negative");
    }

    #[test]
    fn analog_triggers_carry_how_far_they_are_pulled() {
        assert_eq!(trigger_event(false, 0x40), [0x80, 0x86, 0x40]);
        assert_eq!(trigger_event(true, 0xFF), [0x80, 0x87, 0xFF]);
    }

    #[test]
    fn console_feedback_is_parsed_by_kind() {
        assert_eq!(PadFeedback::parse(7, &[0, 200, 30]), Some(PadFeedback::Rumble { left: 200, right: 30 }));
        let mut t = vec![0u8; 25];
        (t[1], t[2], t[5], t[14], t[15], t[24]) = (0x21, 0x26, 1, 2, 3, 4);
        let Some(PadFeedback::TriggerEffects { left_mode, right_mode, left, right }) = PadFeedback::parse(11, &t)
        else {
            panic!("trigger effects")
        };
        assert_eq!((left_mode, right_mode, left[0], left[9], right[0], right[9]), (0x21, 0x26, 1, 2, 3, 4));
        let mut info = vec![0u8; 0x19];
        (info[8], info[9], info[10], info[11], info[12]) = (1, 0, 0, 255, 1);
        assert_eq!(
            PadFeedback::parse(9, &info),
            Some(PadFeedback::PadInfo {
                player: 1,
                light_bar: [0, 0, 255],
                motion_reset: true,
                haptic_intensity: 0,
                trigger_intensity: 0
            })
        );
        assert_eq!(PadFeedback::parse(9, &[0; 5]), None, "unknown sizes are ignored");
        assert_eq!(PadFeedback::parse(7, &[0, 1]), None, "short");
    }

    #[test]
    fn touch_events_pack_x_and_y_into_twelve_bits() {
        assert_eq!(touch_event(3, true, 0x123, 0x456), [0xD0, 3, 0x12, 0x34, 0x56]);
        assert_eq!(touch_event(0x85, false, 1919, 1079), [0xC0, 0x05, 0x77, 0xF4, 0x37]);
        let mut h = EventHistory::new();
        h.push(Button::Cross, true);
        let data = h.push_raw(touch_event(1, true, 0, 0).to_vec());
        assert_eq!(data.len(), 8, "newest (touch) first, then the button");
        assert_eq!(data[0], 0xD0);
    }
}

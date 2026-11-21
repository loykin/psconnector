//! What the console sends for the controller (adaptive trigger effects, light bar, player LEDs, rumble),
//! written to a local DualSense as its output report. The touchpad thread owns the open pad and writes the
//! report between input reads; the session only updates [`PAD_OUT`].
//!
//! Report layout as the Linux driver (hid-playstation) writes it: USB report 0x02 is the 47-byte common
//! part after the id; Bluetooth report 0x31 is a sequence/tag pair, the same common part, 24 reserved bytes
//! and a CRC-32 over 0xA2 followed by everything before it.

use std::sync::Mutex;

use psconnector::PadFeedback;

/// The DualSense's trigger mode for "no effect", which the console also sends for it.
const TRIGGER_OFF: u8 = 0x05;
/// Player LED patterns for players 1-5 (as the Linux driver lights them).
const PLAYER_LEDS: [u8; 5] = [0x04, 0x0A, 0x15, 0x1B, 0x1F];

/// What to show on the pad. `None` leaves that part to whoever set it last (the OS, or nothing).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Output {
    /// mode then 10 parameter bytes, left and right
    pub(crate) triggers: Option<[[u8; 11]; 2]>,
    pub(crate) light_bar: Option<[u8; 3]>,
    pub(crate) player: Option<u8>,
    /// heavy (left) and light (right) motor, 0-255
    pub(crate) rumble: Option<(u8, u8)>,
}

/// The pad's output and whether it changed since the touchpad thread last wrote it.
pub(crate) struct PadOut {
    state: Mutex<(Output, bool)>,
}

pub(crate) static PAD_OUT: PadOut =
    PadOut { state: Mutex::new((Output { triggers: None, light_bar: None, player: None, rumble: None }, false)) };

impl PadOut {
    /// Takes in one message from the console; returns whether it changed what the pad shows.
    pub(crate) fn apply(&self, f: &PadFeedback) -> bool {
        let mut st = self.state.lock().unwrap();
        let before = st.0.clone();
        let o = &mut st.0;
        match f {
            PadFeedback::TriggerEffects { left_mode, right_mode, left, right } => {
                let mut l = [0u8; 11];
                let mut r = [0u8; 11];
                (l[0], r[0]) = (*left_mode, *right_mode);
                l[1..].copy_from_slice(left);
                r[1..].copy_from_slice(right);
                o.triggers = Some([l, r]);
            }
            PadFeedback::PadInfo { player, light_bar, .. } => {
                o.light_bar = Some(*light_bar);
                o.player = Some(*player);
            }
            PadFeedback::Rumble { left, right } => o.rumble = Some((*left, *right)),
        }
        let changed = st.0 != before;
        st.1 |= changed;
        changed
    }

    /// The session ended: triggers and motors off, LEDs back to the pad.
    pub(crate) fn reset(&self) {
        let mut st = self.state.lock().unwrap();
        let off = [TRIGGER_OFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        st.0 = Output { triggers: Some([off, off]), light_bar: None, player: None, rumble: Some((0, 0)) };
        st.1 = true;
    }

    /// The output to write, if it changed.
    pub(crate) fn take(&self) -> Option<Output> {
        let mut st = self.state.lock().unwrap();
        std::mem::take(&mut st.1).then(|| st.0.clone())
    }
}

/// The 47 bytes USB and Bluetooth output reports share.
fn common(o: &Output) -> [u8; 47] {
    let mut c = [0u8; 47];
    if let Some((left, right)) = o.rumble {
        // compatible vibration (0x01) and haptics select (0x02): the motors as a DualShock 4's
        c[0] |= 0x03;
        (c[2], c[3]) = (right, left);
    }
    if let Some([left, right]) = o.triggers {
        c[0] |= 0x04 | 0x08;
        c[10..21].copy_from_slice(&right);
        c[21..32].copy_from_slice(&left);
    }
    if let Some(rgb) = o.light_bar {
        c[1] |= 0x04;
        c[44..47].copy_from_slice(&rgb);
    }
    if let Some(p) = o.player {
        c[1] |= 0x10;
        c[43] = PLAYER_LEDS.get(usize::from(p)).copied().unwrap_or(0);
    }
    c
}

/// The output report for a pad on USB or (`bluetooth`) Bluetooth; `seq` counts Bluetooth reports.
pub(crate) fn report(bluetooth: bool, seq: u8, o: &Output) -> Vec<u8> {
    wrap(bluetooth, seq, common(o))
}

/// Takes the light bar over from the pad's own connection animation (fades it out); without this the pad
/// can keep its default glow and ignore colours. The Linux driver sends it once when it opens a pad.
pub(crate) fn init_report(bluetooth: bool, seq: u8) -> Vec<u8> {
    let mut c = [0u8; 47];
    c[38] = 0x02; // light bar setup control
    c[41] = 0x02; // light out
    wrap(bluetooth, seq, c)
}

fn wrap(bluetooth: bool, seq: u8, c: [u8; 47]) -> Vec<u8> {
    if !bluetooth {
        let mut r = vec![0x02];
        r.extend_from_slice(&c);
        return r;
    }
    let mut r = vec![0x31, (seq & 0x0F) << 4, 0x10];
    r.extend_from_slice(&c);
    r.extend_from_slice(&[0; 24]);
    let mut crc_input = vec![0xA2];
    crc_input.extend_from_slice(&r);
    r.extend_from_slice(&crc32(&crc_input).to_le_bytes());
    r
}

/// CRC-32 (IEEE 802.3), as the DualSense checks Bluetooth reports.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_is_the_standard_crc32() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn usb_and_bluetooth_reports_carry_triggers_and_light_bar() {
        let mut t = [0u8; 11];
        t[0] = 0x21;
        t[10] = 9;
        let o = Output { triggers: Some([t, [5; 11]]), light_bar: Some([1, 2, 3]), player: Some(0), rumble: None };
        let usb = report(false, 0, &o);
        assert_eq!(usb.len(), 48);
        assert_eq!((usb[0], usb[1], usb[2]), (0x02, 0x0C, 0x14), "report id, trigger flags, LED flags");
        assert_eq!((usb[11], usb[22], usb[32]), (5, 0x21, 9), "right trigger first, then left");
        assert_eq!((usb[44], &usb[45..48]), (0x04, &[1, 2, 3][..]));
        let bt = report(true, 3, &o);
        assert_eq!(bt.len(), 78);
        assert_eq!((bt[0], bt[1], bt[2]), (0x31, 0x30, 0x10));
        assert_eq!(&bt[3..50], &usb[1..]);
        let mut seeded = vec![0xA2];
        seeded.extend_from_slice(&bt[..74]);
        assert_eq!(bt[74..], crc32(&seeded).to_le_bytes());
    }

    #[test]
    fn only_changes_are_written() {
        let out = PadOut { state: Mutex::new((Output::default(), false)) };
        let info = PadFeedback::PadInfo {
            player: 0,
            light_bar: [0, 0, 255],
            motion_reset: true,
            haptic_intensity: 1,
            trigger_intensity: 1,
        };
        assert!(out.apply(&info));
        assert!(out.take().is_some());
        assert!(!out.apply(&info), "the same again");
        assert!(out.take().is_none());
    }
}

//! The DualSense output report: adaptive trigger effects, light bar, player LEDs and rumble.
//!
//! Report layout as the Linux driver (hid-playstation) writes it: USB report 0x02 is the 47-byte common
//! part after the id; Bluetooth report 0x31 is a sequence/tag pair, the same common part, 24 reserved bytes
//! and a CRC-32 over 0xA2 followed by everything before it.

/// The DualSense's trigger mode for "no effect", which the console also sends for it.
pub(super) const TRIGGER_OFF: u8 = 0x05;
/// Player LED patterns for players 1-5 (as the Linux driver lights them).
const PLAYER_LEDS: [u8; 5] = [0x04, 0x0A, 0x15, 0x1B, 0x1F];

/// What to show on the pad. `None` leaves that part to whoever set it last (the OS, or nothing).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Output {
    /// mode then 10 parameter bytes, left and right
    pub(super) triggers: Option<[[u8; 11]; 2]>,
    pub(super) light_bar: Option<[u8; 3]>,
    pub(super) player: Option<u8>,
    /// Heavy (left) and light (right) motor, 0-255, for a pad whose actuators play the part of motors. While
    /// they do, every report must say so: one without gives the actuators back to the haptics waveform (as
    /// SDL does it).
    pub(super) rumble: Option<(u8, u8)>,
    /// how much the pad weakens its triggers (high nibble) and vibration (low nibble): see [`power_level`]
    pub(super) power: Option<u8>,
}

/// The console's vibration and trigger strength settings (0 off, 1 strong, 2 medium, 3 weak) as the pad's
/// power reduction byte (values as chiaki-ng uses them).
pub(super) fn power_level(haptics: u8, triggers: u8) -> u8 {
    let vibration = match haptics {
        0 => 0x0F,
        2 => 0x02,
        3 => 0x03,
        _ => 0x00,
    };
    let trigger = match triggers {
        0 => 0xF0,
        2 => 0x60,
        3 => 0x90,
        _ => 0x00,
    };
    vibration | trigger
}

/// How to write to the pad that is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Wire {
    pub(super) bluetooth: bool,
    /// The newer way to ask for motors (firmware 2.21 on, and the Edge; see [`has_vibration_v2`])
    pub(super) vibration_v2: bool,
}

/// Whether an input report came over USB: 0x01 of exactly 64 bytes. Bluetooth sends 0x31, and until the calibration
/// is read a short 0x01 of 10 bytes, which Windows hands over filled up with zeros to the 78 of the longest report.
pub(super) fn is_usb_input(report: &[u8]) -> bool {
    report.first() == Some(&0x01) && report.len() == 64
}

/// The part of an input report that USB and Bluetooth share; `None` for the short Bluetooth report.
pub(super) fn common_input(report: &[u8]) -> Option<&[u8]> {
    match report.first()? {
        0x01 if is_usb_input(report) => Some(&report[1..]),
        0x31 if report.len() >= 78 => Some(&report[2..]),
        _ => None,
    }
}

/// Feature report with the pad's firmware versions, and its length.
pub(super) const FIRMWARE_REPORT: (u8, usize) = (0x20, 64);

/// The firmware's update version from the pad's firmware report (major.minor in the high and low byte).
pub(super) fn firmware_version(feature: &[u8]) -> Option<u16> {
    let v = feature.get(44..46)?;
    Some(u16::from_le_bytes([v[0], v[1]])).filter(|&v| v != 0)
}

/// Whether the pad takes motors the newer way (as hid-playstation decides it). A pad that did not tell its
/// version is taken to be up to date (as SDL does).
pub(super) fn has_vibration_v2(edge: bool, firmware: Option<u16>) -> bool {
    edge || firmware.is_none_or(|v| v >= 0x0215)
}

/// The 47 bytes USB and Bluetooth output reports share.
fn common(vibration_v2: bool, o: &Output) -> [u8; 47] {
    let mut c = [0u8; 47];
    if let Some((left, right)) = o.rumble {
        // haptics select (the actuators as motors, not the waveform), and which kind of motors
        c[0] |= 0x02;
        if vibration_v2 {
            c[38] |= 0x04;
        } else {
            c[0] |= 0x01;
        }
        (c[2], c[3]) = (right, left);
    }
    if let Some([left, right]) = o.triggers {
        c[0] |= 0x04 | 0x08;
        c[10..21].copy_from_slice(&right);
        c[21..32].copy_from_slice(&left);
    }
    if let Some(p) = o.power {
        c[1] |= 0x40;
        c[36] = p;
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

/// The output report for the pad; `seq` counts Bluetooth reports.
pub(super) fn report(wire: Wire, seq: u8, o: &Output) -> Vec<u8> {
    wrap(wire.bluetooth, seq, common(wire.vibration_v2, o))
}

/// Takes the light bar over from the pad's own connection animation (fades it out); without this the pad
/// can keep its default glow and ignore colours. The Linux driver sends it once when it opens a pad.
pub(super) fn init_report(bluetooth: bool, seq: u8) -> Vec<u8> {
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

/// Stereo haptic frames (8-bit, at 3000 Hz) in one Bluetooth haptics report: 10.67 ms.
pub(super) const HAPTIC_FRAMES: usize = 32;

/// Bluetooth haptics report 0x32: the actuators' waveform, which over USB goes through the pad's audio
/// device. Layout as chiaki-ng (PR 858) and other community code write it: a sequence nibble, an audio
/// control packet (0x11: flags, the pad's buffer length, a counter), a PCM packet (0x12) with 32 stereo
/// frames of signed 8-bit samples, and the Bluetooth CRC.
pub(super) fn bt_haptics_report(seq: u8, counter: u8, frames: &[i8; HAPTIC_FRAMES * 2]) -> Vec<u8> {
    let mut r = vec![0u8; 142];
    r[0] = 0x32;
    r[1] = (seq & 0x0F) << 4;
    // 0x11 audio control: flags 0x66 (apply the buffer length), buffer length 48 twice, counter
    r[2..8].copy_from_slice(&[0x91, 0x04, 0x66, 0x30, 0x30, counter]);
    // 0x12 PCM: one 64-byte block
    r[8..10].copy_from_slice(&[0x92, 0x40]);
    for (slot, &s) in r[10..10 + frames.len()].iter_mut().zip(frames) {
        *slot = s as u8;
    }
    let mut crc_input = vec![0xA2];
    crc_input.extend_from_slice(&r[..138]);
    r[138..].copy_from_slice(&crc32(&crc_input).to_le_bytes());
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

    const USB: Wire = Wire { bluetooth: false, vibration_v2: true };

    #[test]
    fn the_short_bluetooth_report_is_not_usb_at_either_length() {
        let mut short = vec![0x01, 128, 128, 128, 128, 8, 0, 0, 0, 0];
        for len in [10, 78] {
            short.resize(len, 0);
            assert!(!is_usb_input(&short), "{len} bytes");
            assert_eq!(common_input(&short), None, "{len} bytes");
        }
        short.resize(64, 0);
        assert!(is_usb_input(&short));
        assert_eq!(common_input(&short).map(<[u8]>::len), Some(63));
        short[0] = 0x31;
        short.resize(78, 0);
        assert!(!is_usb_input(&short));
        assert_eq!(common_input(&short).map(<[u8]>::len), Some(76));
    }

    #[test]
    fn motors_are_asked_for_the_way_the_firmware_takes_it() {
        let o = Output { rumble: Some((9, 4)), ..Output::default() };
        let new = report(USB, 0, &o);
        assert_eq!((new[1], new[3], new[4], new[39]), (0x02, 4, 9, 0x04));
        let old = report(Wire { vibration_v2: false, ..USB }, 0, &o);
        assert_eq!((old[1], old[3], old[4], old[39]), (0x03, 4, 9, 0x00));
        let still = report(USB, 0, &Output { rumble: Some((0, 0)), ..Output::default() });
        assert_eq!((still[1], still[39]), (0x02, 0x04), "still motors, at rest");
        let none = report(USB, 0, &Output::default());
        assert_eq!((none[1], none[39]), (0, 0), "the waveform has the actuators");

        let mut feature = [0u8; 64];
        assert_eq!(firmware_version(&feature), None);
        (feature[44], feature[45]) = (0x15, 0x02);
        assert_eq!(firmware_version(&feature), Some(0x0215));
        assert!(has_vibration_v2(false, Some(0x0215)) && has_vibration_v2(true, Some(0)));
        assert!(has_vibration_v2(false, None) && !has_vibration_v2(false, Some(0x0214)));
    }

    #[test]
    fn bluetooth_haptics_report_layout() {
        let mut frames = [0i8; HAPTIC_FRAMES * 2];
        (frames[0], frames[1], frames[63]) = (-1, 127, 5);
        let r = bt_haptics_report(3, 7, &frames);
        assert_eq!(r.len(), 142);
        assert_eq!(&r[..10], &[0x32, 0x30, 0x91, 0x04, 0x66, 0x30, 0x30, 7, 0x92, 0x40]);
        assert_eq!((r[10], r[11], r[73], r[74]), (0xFF, 127, 5, 0));
        let mut seeded = vec![0xA2];
        seeded.extend_from_slice(&r[..138]);
        assert_eq!(r[138..], crc32(&seeded).to_le_bytes());
    }

    #[test]
    fn strength_settings_become_the_power_reduction_byte() {
        assert_eq!(power_level(1, 1), 0x00, "strong: nothing taken off");
        assert_eq!(power_level(3, 2), 0x63);
        assert_eq!(power_level(0, 0), 0xFF);
        let usb = report(USB, 0, &Output { power: Some(0x63), ..Output::default() });
        assert_eq!((usb[2], usb[37]), (0x40, 0x63));
    }

    #[test]
    fn crc_is_the_standard_crc32() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn usb_and_bluetooth_reports_carry_triggers_and_light_bar() {
        let mut t = [0u8; 11];
        t[0] = 0x21;
        t[10] = 9;
        let o = Output {
            triggers: Some([t, [5; 11]]),
            light_bar: Some([1, 2, 3]),
            player: Some(0),
            rumble: None,
            power: None,
        };
        let usb = report(USB, 0, &o);
        assert_eq!(usb.len(), 48);
        assert_eq!((usb[0], usb[1], usb[2]), (0x02, 0x0C, 0x14), "report id, trigger flags, LED flags");
        assert_eq!((usb[11], usb[22], usb[32]), (5, 0x21, 9), "right trigger first, then left");
        assert_eq!((usb[44], &usb[45..48]), (0x04, &[1, 2, 3][..]));
        let bt = report(Wire { bluetooth: true, ..USB }, 3, &o);
        assert_eq!(bt.len(), 78);
        assert_eq!((bt[0], bt[1], bt[2]), (0x31, 0x30, 0x10));
        assert_eq!(&bt[3..50], &usb[1..]);
        let mut seeded = vec![0xA2];
        seeded.extend_from_slice(&bt[..74]);
        assert_eq!(bt[74..], crc32(&seeded).to_le_bytes());
    }
}

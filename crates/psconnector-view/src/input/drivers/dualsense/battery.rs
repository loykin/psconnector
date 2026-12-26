//! The battery level in the DualSense's input report. Layout as the Linux driver (hid-playstation) reads it:
//! byte 52 of the part USB and Bluetooth share has the level (0-10) in its low half and the charging state in
//! its high half.

use crate::input::Battery;

/// The battery in one input report; `None` for a report without it (the short Bluetooth one) or while the pad
/// reports a charging fault.
pub(super) fn parse(report: &[u8]) -> Option<Battery> {
    let base = match report.first()? {
        0x01 if report.len() >= 64 => 1,
        0x31 if report.len() >= 78 => 2,
        _ => return None,
    };
    let status = report[base + 52];
    let percent = (status & 0x0F).min(10) * 10;
    match status >> 4 {
        0 => Some(Battery { percent, charging: false }),
        1 => Some(Battery { percent, charging: true }),
        // full, still on the charger
        2 => Some(Battery { percent: 100, charging: true }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bluetooth(status: u8) -> [u8; 78] {
        let mut r = [0; 78];
        (r[0], r[54]) = (0x31, status);
        r
    }

    #[test]
    fn level_and_charging_from_both_connections() {
        let some = |percent, charging| Some(Battery { percent, charging });
        // as a DualSense Edge sent it over Bluetooth
        assert_eq!(parse(&bluetooth(0x09)), some(90, false));
        assert_eq!(parse(&bluetooth(0x14)), some(40, true));
        assert_eq!(parse(&bluetooth(0x2A)), some(100, true));
        assert_eq!(parse(&bluetooth(0xF0)), None, "a charging fault");
        let mut usb = [0; 64];
        (usb[0], usb[53]) = (0x01, 0x1A);
        assert_eq!(parse(&usb), some(100, true));
        assert_eq!(parse(&[0x01; 10]), None, "the short Bluetooth report");
    }
}

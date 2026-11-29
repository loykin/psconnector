//! The DualSense's motion sensors, read from the same HID input reports as the touchpad.
//!
//! Raw gyro and accelerometer values are corrected with the pad's calibration (feature report 0x05, read
//! the way the Linux driver hid-playstation reads it), then an orientation is kept from them with
//! Madgwick's filter, as chiaki does: the console takes rates, acceleration and orientation together.

use std::f32::consts::PI;

use psconnector::Motion;

/// Units the calibration yields: 1/1024 degree per second and 1/8192 g.
const GYRO_PER_DEG_S: f32 = 1024.0;
const ACCEL_PER_G: f32 = 8192.0;
/// Madgwick filter gain: how fast the accelerometer pulls the orientation back (chiaki uses the same).
const BETA: f32 = 0.1;

/// Bias and scale for one axis: value = (raw - bias) * numer / denom.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Axis {
    bias: i32,
    numer: i32,
    denom: i32,
}

impl Axis {
    fn apply(self, raw: i16) -> f32 {
        if self.denom == 0 {
            return 0.0;
        }
        (i32::from(raw) - self.bias) as f32 * self.numer as f32 / self.denom as f32
    }
}

/// The pad's own calibration of its six sensor axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Calibration {
    gyro: [Axis; 3],
    accel: [Axis; 3],
}

impl Default for Calibration {
    /// Nominal values, for a pad whose calibration could not be read.
    fn default() -> Self {
        let gyro = Axis { bias: 0, numer: 2000 * 1024, denom: 32767 };
        let accel = Axis { bias: 0, numer: 1, denom: 1 };
        Self { gyro: [gyro; 3], accel: [accel; 3] }
    }
}

impl Calibration {
    /// From feature report 0x05 (41 bytes, report id first).
    pub(super) fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 35 || b[0] != 0x05 {
            return None;
        }
        let at = |i: usize| i32::from(i16::from_le_bytes([b[i], b[i + 1]]));
        let bias = [at(1), at(3), at(5)];
        // plus and minus readings of pitch, yaw and roll (USB order)
        let (plus, minus) = ([at(7), at(11), at(15)], [at(9), at(13), at(17)]);
        let speed = at(19) + at(21);
        let mut gyro = [Axis { bias: 0, numer: 0, denom: 0 }; 3];
        for i in 0..3 {
            gyro[i] = Axis { bias: bias[i], numer: speed * GYRO_PER_DEG_S as i32, denom: plus[i] - minus[i] };
        }
        let mut accel = [Axis { bias: 0, numer: 0, denom: 0 }; 3];
        for (i, at_plus) in [23, 27, 31].into_iter().enumerate() {
            let (p, m) = (at(at_plus), at(at_plus + 2));
            let range = p - m;
            accel[i] = Axis { bias: p - range / 2, numer: 2 * ACCEL_PER_G as i32, denom: range };
        }
        // a pad that answers with zeros has no usable calibration
        (gyro.iter().chain(&accel).all(|a| a.denom != 0)).then_some(Self { gyro, accel })
    }

    /// Gyro (rad/s) and acceleration (g) from an input report's raw values.
    fn apply(&self, raw: Raw) -> ([f32; 3], [f32; 3]) {
        let mut gyro = [0.0; 3];
        let mut accel = [0.0; 3];
        for i in 0..3 {
            gyro[i] = self.gyro[i].apply(raw.gyro[i]) / GYRO_PER_DEG_S * PI / 180.0;
            accel[i] = self.accel[i].apply(raw.accel[i]) / ACCEL_PER_G;
        }
        (gyro, accel)
    }
}

/// Raw sensor values in one input report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Raw {
    gyro: [i16; 3],
    accel: [i16; 3],
}

/// The sensor values in an input report (USB 0x01 or Bluetooth 0x31; the short Bluetooth report has none).
pub(super) fn parse(report: &[u8]) -> Option<Raw> {
    let base = match report.first()? {
        0x01 if report.len() >= 64 => 1,
        0x31 if report.len() >= 78 => 2,
        _ => return None,
    };
    let at = |i: usize| i16::from_le_bytes([report[base + i], report[base + i + 1]]);
    Some(Raw { gyro: [at(15), at(17), at(19)], accel: [at(21), at(23), at(25)] })
}

/// Keeps the pad's orientation from its sensors.
pub(super) struct Tracker {
    calibration: Calibration,
    q: [f32; 4],
    last: Option<std::time::Instant>,
}

impl Tracker {
    pub(super) fn new(calibration: Calibration) -> Self {
        Self { calibration, q: [0.0, 0.0, 0.0, 1.0], last: None }
    }

    /// Takes one report's values; returns the motion to send.
    pub(super) fn update(&mut self, raw: Raw, at: std::time::Instant) -> Motion {
        let (gyro, accel) = self.calibration.apply(raw);
        // the first report, or one after a long pause, only sets the time
        let dt = self.last.map(|l| at.duration_since(l).as_secs_f32()).filter(|&dt| dt > 0.0 && dt < 0.1);
        self.last = Some(at);
        if let Some(dt) = dt {
            self.q = madgwick(self.q, gyro, accel, dt);
        }
        Motion { gyro, accel, orient: self.q }
    }
}

/// One step of Madgwick's IMU filter: integrates the rates, corrected towards the measured gravity.
/// Quaternion as x, y, z, w.
fn madgwick(q: [f32; 4], g: [f32; 3], a: [f32; 3], dt: f32) -> [f32; 4] {
    let [q1, q2, q3, q0] = q;
    let [gx, gy, gz] = g;
    // rate of change from the gyro
    let mut d0 = 0.5 * (-q1 * gx - q2 * gy - q3 * gz);
    let mut d1 = 0.5 * (q0 * gx + q2 * gz - q3 * gy);
    let mut d2 = 0.5 * (q0 * gy - q1 * gz + q3 * gx);
    let mut d3 = 0.5 * (q0 * gz + q1 * gy - q2 * gx);
    let norm = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if norm > 0.0 {
        let (ax, ay, az) = (a[0] / norm, a[1] / norm, a[2] / norm);
        // gradient descent step towards the gravity direction
        let (_2q0, _2q1, _2q2, _2q3) = (2.0 * q0, 2.0 * q1, 2.0 * q2, 2.0 * q3);
        let (_4q0, _4q1, _4q2) = (4.0 * q0, 4.0 * q1, 4.0 * q2);
        let (_8q1, _8q2) = (8.0 * q1, 8.0 * q2);
        let (q0q0, q1q1, q2q2, q3q3) = (q0 * q0, q1 * q1, q2 * q2, q3 * q3);
        let s0 = _4q0 * q2q2 + _2q2 * ax + _4q0 * q1q1 - _2q1 * ay;
        let s1 = _4q1 * q3q3 - _2q3 * ax + 4.0 * q0q0 * q1 - _2q0 * ay - _4q1 + _8q1 * q1q1 + _8q1 * q2q2 + _4q1 * az;
        let s2 = 4.0 * q0q0 * q2 + _2q0 * ax + _4q2 * q3q3 - _2q3 * ay - _4q2 + _8q2 * q1q1 + _8q2 * q2q2 + _4q2 * az;
        let s3 = 4.0 * q1q1 * q3 - _2q1 * ax + 4.0 * q2q2 * q3 - _2q2 * ay;
        let sn = (s0 * s0 + s1 * s1 + s2 * s2 + s3 * s3).sqrt();
        if sn > 0.0 {
            d0 -= BETA * s0 / sn;
            d1 -= BETA * s1 / sn;
            d2 -= BETA * s2 / sn;
            d3 -= BETA * s3 / sn;
        }
    }
    let (n0, n1, n2, n3) = (q0 + d0 * dt, q1 + d1 * dt, q2 + d2 * dt, q3 + d3 * dt);
    let n = (n0 * n0 + n1 * n1 + n2 * n2 + n3 * n3).sqrt();
    [n1 / n, n2 / n, n3 / n, n0 / n]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(bias: i16, plus: i16, minus: i16, speed: i16, acc_plus: i16, acc_minus: i16) -> Vec<u8> {
        let mut b = vec![0u8; 41];
        b[0] = 0x05;
        let mut put = |i: usize, v: i16| b[i..i + 2].copy_from_slice(&v.to_le_bytes());
        for i in [1, 3, 5] {
            put(i, bias);
        }
        for i in [7, 11, 15] {
            put(i, plus);
        }
        for i in [9, 13, 17] {
            put(i, minus);
        }
        put(19, speed);
        put(21, speed);
        for i in [23, 27, 31] {
            put(i, acc_plus);
            put(i + 2, acc_minus);
        }
        b
    }

    #[test]
    fn calibration_turns_raw_values_into_rad_per_s_and_g() {
        // ±540 deg/s read as ±8640: 16 per deg/s; accelerometer ±1 g read as ±8000 around 100
        let cal = Calibration::parse(&feature(10, 8640 + 10, -8640 + 10, 540, 8100, -7900)).unwrap();
        let (g, a) = cal.apply(Raw { gyro: [16 * 90 + 10, 10, 10], accel: [8100, 100, -7900] });
        assert!((g[0] - PI / 2.0).abs() < 1e-3, "90 deg/s is pi/2 rad/s: {}", g[0]);
        assert!(g[1].abs() < 1e-6);
        assert!((a[0] - 1.0).abs() < 1e-3 && a[1].abs() < 1e-3 && (a[2] + 1.0).abs() < 1e-3, "{a:?}");
    }

    #[test]
    fn a_pad_without_calibration_is_not_trusted() {
        assert_eq!(Calibration::parse(&[0x05; 10]), None);
        assert_eq!(
            Calibration::parse(&{
                let mut b = vec![0u8; 41];
                b[0] = 0x05;
                b
            }),
            None
        );
    }

    #[test]
    fn sensors_are_read_from_usb_and_bluetooth_reports() {
        let mut usb = vec![0u8; 64];
        usb[0] = 0x01;
        usb[16..18].copy_from_slice(&(-5i16).to_le_bytes());
        usb[26..28].copy_from_slice(&(8192i16).to_le_bytes());
        let raw = parse(&usb).unwrap();
        assert_eq!((raw.gyro[0], raw.accel[2]), (-5, 8192));
        let mut bt = vec![0x31, 0];
        bt.extend_from_slice(&usb[1..]);
        bt.resize(78, 0);
        assert_eq!(parse(&bt), Some(raw));
        assert_eq!(parse(&[0x01; 10]), None, "short Bluetooth report");
    }

    #[test]
    fn orientation_follows_a_steady_turn() {
        // 90 deg/s about z for one second (no gravity correction: accelerometer reads nothing)
        let mut q = [0.0, 0.0, 0.0, 1.0];
        for _ in 0..1000 {
            q = madgwick(q, [0.0, 0.0, PI / 2.0], [0.0; 3], 0.001);
        }
        let half = (PI / 4.0).sin();
        assert!((q[2] - half).abs() < 0.01 && (q[3] - half).abs() < 0.01, "{q:?}");
    }
}

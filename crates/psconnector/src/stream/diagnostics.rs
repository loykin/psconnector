//! Switches for testing loss recovery against a real console: dropping video units on purpose, damaging
//! whole frames, and dumping units to a file. All are off unless their environment variable is set.

use log::warn;

use crate::video;

/// Share of video units to drop on purpose (`PSCONNECTOR_DROP_VIDEO`), for testing loss recovery.
pub(super) fn drop_rate() -> Option<f64> {
    static RATE: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *RATE.get_or_init(|| {
        let r = std::env::var("PSCONNECTOR_DROP_VIDEO").ok()?.parse::<f64>().ok().filter(|r| *r > 0.0)?;
        warn!("dropping {:.1} % of video units on purpose (PSCONNECTOR_DROP_VIDEO)", r * 100.0);
        Some(r)
    })
}

/// Share of assembled video frames to damage on purpose (`PSCONNECTOR_DAMAGE_VIDEO`), for testing what the
/// decoder does with a frame it cannot decode.
pub(super) fn damage_rate() -> Option<f64> {
    static RATE: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *RATE.get_or_init(|| {
        let r = std::env::var("PSCONNECTOR_DAMAGE_VIDEO").ok()?.parse::<f64>().ok().filter(|r| *r > 0.0)?;
        warn!("damaging {:.1} % of video frames on purpose (PSCONNECTOR_DAMAGE_VIDEO)", r * 100.0);
        Some(r)
    })
}

/// `PSCONNECTOR_SKEW_KEYSTREAM=secs`: that long after the first video packet, once per process, the console's
/// packets are decrypted 4 GiB off: the state of a keystream position we no longer follow. Video and audio turn
/// to noise until the session is restarted, for testing the recovery above the decoder.
pub(super) fn skew_keystream_now() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static AT: std::sync::OnceLock<Option<std::time::Instant>> = std::sync::OnceLock::new();
    static DONE: AtomicBool = AtomicBool::new(false);
    let Some(at) = *AT.get_or_init(|| {
        let s = std::env::var("PSCONNECTOR_SKEW_KEYSTREAM").ok()?.parse::<f64>().ok().filter(|s| *s > 0.0)?;
        warn!("decrypting 4 GiB off after {s} s on purpose (PSCONNECTOR_SKEW_KEYSTREAM)");
        Some(std::time::Instant::now() + std::time::Duration::from_secs_f64(s))
    }) else {
        return false;
    };
    std::time::Instant::now() >= at && !DONE.swap(true, Ordering::SeqCst)
}

/// Inverts 256 bytes in the middle of a frame: the slice data, past the headers at its start.
pub(super) fn damage(frame: &mut [u8]) {
    let start = frame.len() / 2;
    let end = (start + 256).min(frame.len());
    frame[start..end].iter_mut().for_each(|b| *b = !*b);
}

/// Diagnostics: PSCONNECTOR_DUMP_VIDEO=file writes the first 4000 decrypted video units (all of them,
/// FEC units included) as lines "frame unit src total hex", to check loss recovery against real data.
pub(super) fn dump_unit(p: &video::VideoPacket, data: &[u8]) {
    use std::io::Write;
    static DUMP: std::sync::OnceLock<Option<std::sync::Mutex<(std::fs::File, u32)>>> = std::sync::OnceLock::new();
    let Some(dump) = DUMP.get_or_init(|| {
        let path = std::env::var("PSCONNECTOR_DUMP_VIDEO").ok()?;
        std::fs::File::create(path).ok().map(|f| std::sync::Mutex::new((f, 0)))
    }) else {
        return;
    };
    let mut d = dump.lock().unwrap();
    if d.1 >= 4000 {
        return;
    }
    d.1 += 1;
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
    let _ = writeln!(d.0, "{} {} {} {} {hex}", p.frame, p.unit, p.src_units(), p.total);
}

/// Small deterministic generator for the drop test.
pub(super) struct XorShift(pub(super) u64);

impl XorShift {
    pub(super) fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

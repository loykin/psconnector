//! AI upscaling of decoded frames, where the system has it (`hw::Upscaler`: VideoToolbox super resolution
//! on macOS 26). Turned on and off while streaming (a picture setting of the window); frames it cannot take
//! (full range, sizes it has no factor for) are shown as decoded.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use log::{info, warn};

use super::hw::{self, Picture as _, SuperResolution as _};

static ON: AtomicBool = AtomicBool::new(false);

/// Whether this system can upscale decoded frames with AI.
pub fn super_resolution_available() -> bool {
    hw::Upscaler::available()
}

/// Whether frames of this size can be upscaled with AI here (asked once per size).
pub(crate) fn takes(width: usize, height: usize) -> bool {
    static ASKED: Mutex<Vec<((usize, usize), bool)>> = Mutex::new(Vec::new());
    let mut asked = ASKED.lock().unwrap();
    if let Some(&(_, t)) = asked.iter().find(|(size, _)| *size == (width, height)) {
        return t;
    }
    let t = hw::Upscaler::takes(width, height);
    asked.push(((width, height), t));
    t
}

/// Turns AI upscaling of decoded frames on or off (from the next frame).
pub fn set_super_resolution(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// One decoder's upscaler, made for the size it sees.
#[derive(Default)]
pub(crate) struct SuperRes {
    scaler: Option<hw::Upscaler>,
    /// a size the scaler could not be made for (not tried again)
    refused: Option<(usize, usize)>,
    failures: u32,
}

impl SuperRes {
    /// `buf` upscaled when that is on and possible, otherwise `buf` itself.
    pub(crate) fn apply(&mut self, buf: hw::NativeBuf, full_range: bool) -> hw::NativeBuf {
        let size = (buf.width(), buf.height());
        if !ON.load(Ordering::Relaxed) || full_range || !takes(size.0, size.1) {
            self.scaler = None;
            return buf;
        }
        if self.scaler.as_ref().is_some_and(|s| s.input() != size) {
            self.scaler = None;
        }
        if self.scaler.is_none() {
            if self.refused == Some(size) {
                return buf;
            }
            match hw::Upscaler::new(size.0, size.1) {
                Ok(s) => {
                    info!("AI upscaling {}x{} 1.5x", size.0, size.1);
                    self.scaler = Some(s);
                }
                Err(e) => {
                    warn!("AI upscaling unavailable for {}x{}: {e}", size.0, size.1);
                    self.refused = Some(size);
                    return buf;
                }
            }
        }
        let scaler = self.scaler.as_mut().expect("made above");
        match scaler.scale(&buf) {
            Ok(out) => out,
            Err(e) => {
                self.failures += 1;
                if self.failures.is_power_of_two() {
                    warn!("AI upscaling failed ({} times): {e}", self.failures);
                }
                buf
            }
        }
    }
}

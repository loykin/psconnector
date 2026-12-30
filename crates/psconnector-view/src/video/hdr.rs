//! HDR output: whether the window shows HDR video brighter than SDR white, and how much brighter the
//! display allows right now (its headroom).
//!
//! Decided once at start (the window's surface format depends on it): on when a display can show
//! extended dynamic range (HDR turned on for it in the system's settings), or as PSCONNECTOR_HDR=0/1 says.
//! With it on, the window's surface is 16-bit float (extended sRGB on macOS, linear on Windows), and H.265 HDR streams come as HDR10
//! (see `psconnector::Options::hdr_passthrough`); SDR pictures look the same either way.

use std::sync::OnceLock;

static ENABLED: OnceLock<bool> = OnceLock::new();

/// Decides HDR output for this run (call once, before the window is made).
pub(crate) fn decide() -> bool {
    *ENABLED.get_or_init(|| {
        let on = match std::env::var("PSCONNECTOR_HDR").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => crate::platform::display::potential_headroom() > 1.0,
        };
        log::info!("HDR output: {}", if on { "on" } else { "off (no display with HDR turned on)" });
        on
    })
}

/// Whether HDR output is on for this run.
pub(crate) fn enabled() -> bool {
    *ENABLED.get().unwrap_or(&false)
}

/// How many times SDR white the display can show right now (1.0: none above it). Main thread only.
pub(crate) fn headroom() -> f32 {
    crate::platform::display::current_headroom()
}

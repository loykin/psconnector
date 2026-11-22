//! HDR output: whether the window shows HDR video brighter than SDR white, and how much brighter the
//! display allows right now (its headroom).
//!
//! Decided once at start (the window's surface format depends on it): on when a display can show
//! extended dynamic range (macOS: HDR turned on for it in System Settings), or as PSCONNECTOR_HDR=0/1 says.
//! With it on, the window's surface is 16-bit float in extended sRGB, and H.265 HDR streams come as HDR10
//! (see `psconnector::Options::hdr_passthrough`); SDR pictures look the same either way.

use std::sync::OnceLock;

static ENABLED: OnceLock<bool> = OnceLock::new();

/// Decides HDR output for this run (call once, before the window is made).
pub(crate) fn decide() -> bool {
    *ENABLED.get_or_init(|| {
        let on = match std::env::var("PSCONNECTOR_HDR").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => imp::potential_headroom() > 1.0,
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
    imp::current_headroom()
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};

    fn screens(mut each: impl FnMut(*mut AnyObject)) {
        let Some(class) = AnyClass::get(c"NSScreen") else { return };
        // SAFETY: plain AppKit class and property reads
        unsafe {
            let screens: *mut AnyObject = msg_send![class, screens];
            if screens.is_null() {
                return;
            }
            let count: usize = msg_send![screens, count];
            for i in 0..count {
                let screen: *mut AnyObject = msg_send![screens, objectAtIndex: i];
                if !screen.is_null() {
                    each(screen);
                }
            }
        }
    }

    /// The most any display could show above SDR white (its HDR turned on).
    pub(super) fn potential_headroom() -> f32 {
        let mut best = 1.0_f64;
        screens(|s| {
            // SAFETY: a CGFloat property of NSScreen
            let v: f64 = unsafe { msg_send![s, maximumPotentialExtendedDynamicRangeColorComponentValue] };
            best = best.max(v);
        });
        best as f32
    }

    /// The headroom of the screen with the key window, as it is now (it follows the brightness setting and
    /// rises only while something asks for extended range).
    pub(super) fn current_headroom() -> f32 {
        let Some(class) = AnyClass::get(c"NSScreen") else { return 1.0 };
        // SAFETY: plain AppKit class and property reads
        unsafe {
            let screen: *mut AnyObject = msg_send![class, mainScreen];
            if screen.is_null() {
                return 1.0;
            }
            let v: f64 = msg_send![screen, maximumExtendedDynamicRangeColorComponentValue];
            (v as f32).max(1.0)
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub(super) fn potential_headroom() -> f32 {
        1.0
    }

    pub(super) fn current_headroom() -> f32 {
        1.0
    }
}

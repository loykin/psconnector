//! The display on macOS: how far above SDR white it can show (EDR headroom), and the pointer on it.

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
pub(crate) fn potential_headroom() -> f32 {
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
pub(crate) fn current_headroom() -> f32 {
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

/// Hides the pointer until it moves.
pub(crate) fn hide_pointer_until_moved() {
    let Some(class) = AnyClass::get(c"NSCursor") else { return };
    // SAFETY: a plain AppKit class method
    unsafe { msg_send![class, setHiddenUntilMouseMoves: true] }
}

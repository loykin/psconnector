//! The display on macOS: how far above SDR white it can show (EDR headroom), and the pointer on it.

use std::ffi::c_void;
use std::sync::Mutex;

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::NSString;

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

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDisplayCopyAllDisplayModes(display: u32, options: *const c_void) -> *const c_void;
    fn CGDisplayModeGetIOFlags(mode: *const c_void) -> u32;
    fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: *const c_void) -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFRelease(object: *const c_void);
}

/// Width and height
type Pixels = (u32, u32);

/// The pixels the screen with the key window has. The window can have more: macOS draws a scaled resolution larger and
/// shrinks the result to the screen.
pub(crate) fn panel_pixels() -> Option<Pixels> {
    /// The screen asked for last, since listing its modes takes a while
    static LAST: Mutex<Option<(u32, Option<Pixels>)>> = Mutex::new(None);
    let class = AnyClass::get(c"NSScreen")?;
    // SAFETY: plain AppKit class and property reads; the screen's number is an NSNumber
    let id: u32 = unsafe {
        let screen: *mut AnyObject = msg_send![class, mainScreen];
        if screen.is_null() {
            return None;
        }
        let about: *mut AnyObject = msg_send![screen, deviceDescription];
        let number: *mut AnyObject = msg_send![about, objectForKey: &*NSString::from_str("NSScreenNumber")];
        if number.is_null() {
            return None;
        }
        msg_send![number, unsignedIntValue]
    };
    let mut last = LAST.lock().unwrap();
    match *last {
        Some((of, pixels)) if of == id => pixels,
        _ => last.insert((id, own_mode(id))).1,
    }
}

/// The size of the display's own mode, if it says which that is.
fn own_mode(display: u32) -> Option<Pixels> {
    const NATIVE: u32 = 0x0200_0000; // kDisplayModeNativeFlag
    // SAFETY: plain CoreGraphics calls; the modes are read while their array is held, which is released here
    unsafe {
        let modes = CGDisplayCopyAllDisplayModes(display, std::ptr::null());
        if modes.is_null() {
            return None;
        }
        let largest = (0..CFArrayGetCount(modes))
            .map(|i| CFArrayGetValueAtIndex(modes, i))
            .filter(|m| CGDisplayModeGetIOFlags(*m) & NATIVE != 0)
            .map(|m| (CGDisplayModeGetPixelWidth(m) as u32, CGDisplayModeGetPixelHeight(m) as u32))
            .max();
        CFRelease(modes);
        largest
    }
}

/// Hides the pointer until it moves.
pub(crate) fn hide_pointer_until_moved() {
    let Some(class) = AnyClass::get(c"NSCursor") else { return };
    // SAFETY: a plain AppKit class method
    unsafe { msg_send![class, setHiddenUntilMouseMoves: true] }
}

#[cfg(test)]
mod tests {
    /// cargo test -p psconnector-view this_screens_pixels -- --ignored --nocapture
    #[test]
    #[ignore = "needs a screen"]
    fn this_screens_pixels() {
        let pixels = super::panel_pixels();
        println!("panel: {pixels:?}");
        assert!(pixels.is_some_and(|(w, h)| w > 0 && h > 0));
    }
}

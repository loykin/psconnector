//! How many drawables the window's Metal layer keeps (macOS): one more in full screen.
//!
//! wgpu sets `maximumDrawableCount` to the frame latency + 1 each time it configures the surface (at start
//! and on every resize). Windowed, 2 is the fastest. In full screen the display keeps a drawable on screen
//! longer, and with 2 the window waited about 15 ms for each one: measured with PSCONNECTOR_MEASURE_PRESENT
//! on a 240 Hz display, 1080p60 HDR, decoded to on screen p50 37-41 ms with frames dropped and uneven, and
//! with 3 p50 21-23 ms, p95 24 ms, every frame shown 16.7 ms apart. Windowed, 3 was slower (42 ms against
//! 31-32 ms), so the count follows full screen.
//!
//! `-[CAMetalLayer setMaximumDrawableCount:]` is wrapped so wgpu's value gets one added while the window is in
//! full screen. Going in or out of full screen resizes the window, so wgpu sets the count again then.

use std::sync::atomic::{AtomicBool, Ordering};

static FULLSCREEN: AtomicBool = AtomicBool::new(false);

/// Tells whether the window is in full screen; the layer's next configuration uses it.
pub(crate) fn set_fullscreen(on: bool) {
    if FULLSCREEN.swap(on, Ordering::Relaxed) != on {
        log::info!("drawables: full screen {}", if on { "on, one more drawable" } else { "off" });
    }
}

#[cfg(target_os = "macos")]
pub(crate) use imp::install;

#[cfg(not(target_os = "macos"))]
pub(crate) fn install() {}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::sel;

    use super::FULLSCREEN;

    static ORIGINAL: OnceLock<Imp> = OnceLock::new();
    static LAST: AtomicUsize = AtomicUsize::new(0);

    type SetCount = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, usize);

    unsafe extern "C-unwind" fn set_count(layer: *mut AnyObject, cmd: Sel, count: usize) {
        let original: SetCount = unsafe { std::mem::transmute(*ORIGINAL.get().expect("installed")) };
        // Metal takes 2 or 3
        let count = if FULLSCREEN.load(Ordering::Relaxed) { (count + 1).min(3) } else { count };
        if LAST.swap(count, Ordering::Relaxed) != count {
            log::info!("drawables: {count}");
        }
        unsafe { original(layer, cmd, count) }
    }

    /// Wraps `-[CAMetalLayer setMaximumDrawableCount:]` (once).
    pub(crate) fn install() {
        if ORIGINAL.get().is_some() {
            return;
        }
        let Some(class) = AnyClass::get(c"CAMetalLayer") else {
            log::warn!("drawables: no CAMetalLayer");
            return;
        };
        let Some(method) = class.instance_method(sel!(setMaximumDrawableCount:)) else {
            log::warn!("drawables: no setMaximumDrawableCount:");
            return;
        };
        // the original first: the replacement may run as soon as it is in place
        let _ = ORIGINAL.set(method.implementation());
        let hook: SetCount = set_count;
        // SAFETY: the replacement has the method's signature and calls the original
        unsafe { method.set_implementation(std::mem::transmute::<SetCount, Imp>(hook)) };
    }
}

//! Measures when video frames actually reach the screen (macOS): from the decoder finishing a frame to the
//! display showing it, which includes the swap chain queue and the window server.
//!
//! wgpu takes each drawable from `-[CAMetalLayer nextDrawable]`; that method is wrapped (once, only with
//! PSCONNECTOR_MEASURE_PRESENT=1) so every drawable gets a presented handler, and the drawable is tagged with
//! the video frame the window drew into it. Metal then reports the time it was shown (`presentedTime`, on
//! the same clock as `CACurrentMediaTime`).

use std::sync::Mutex;

/// Decoded-to-shown times in ms since the last report.
static SHOWN: Mutex<Vec<f32>> = Mutex::new(Vec::new());

/// Whether the measurement is on.
pub(crate) fn enabled() -> bool {
    std::env::var("PSCONNECTOR_MEASURE_PRESENT").as_deref() == Ok("1")
}

/// The window drew video frame `seq`, decoded `age` ago.
pub(crate) fn frame_drawn(seq: u64, age: std::time::Duration) {
    #[cfg(target_os = "macos")]
    {
        let decoded = imp::media_time() - age.as_secs_f64();
        *imp::DRAWN.lock().unwrap() = Some((seq, decoded));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (seq, age);
}

/// Decoded-to-shown times (ms) since the last call.
pub(crate) fn take() -> Vec<f32> {
    std::mem::take(&mut *SHOWN.lock().unwrap())
}

#[cfg(target_os = "macos")]
pub(crate) use imp::install;

#[cfg(not(target_os = "macos"))]
pub(crate) fn install() {}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{msg_send, sel};

    use std::sync::Mutex;

    use super::SHOWN;

    /// The newest video frame the window drew: (sequence number, when it was decoded on the media clock).
    pub(super) static DRAWN: Mutex<Option<(u64, f64)>> = Mutex::new(None);

    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {
        fn CACurrentMediaTime() -> f64;
    }

    pub(super) fn media_time() -> f64 {
        // SAFETY: a plain clock read
        unsafe { CACurrentMediaTime() }
    }

    static ORIGINAL: OnceLock<Imp> = OnceLock::new();
    /// The frame tagged on the previous drawable (a drawable showing the same frame again is not counted).
    static LAST_TAGGED: AtomicU64 = AtomicU64::new(u64::MAX);

    type NextDrawable = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;

    unsafe extern "C-unwind" fn next_drawable(layer: *mut AnyObject, cmd: Sel) -> *mut AnyObject {
        let original: NextDrawable = unsafe { std::mem::transmute(*ORIGINAL.get().expect("installed")) };
        let drawable = unsafe { original(layer, cmd) };
        if drawable.is_null() {
            return drawable;
        }
        let Some((seq, decoded)) = *DRAWN.lock().unwrap() else { return drawable };
        if LAST_TAGGED.swap(seq, Ordering::Relaxed) == seq {
            return drawable;
        }
        let handler = block2::RcBlock::new(move |d: *mut AnyObject| {
            // SAFETY: Metal passes the presented drawable; presentedTime is a plain property (0 if dropped)
            let shown: f64 = unsafe { msg_send![d, presentedTime] };
            if shown > 0.0 {
                SHOWN.lock().unwrap().push(((shown - decoded) * 1000.0) as f32);
            }
        });
        // SAFETY: `drawable` is the CAMetalDrawable the layer just returned
        let _: () = unsafe { msg_send![drawable, addPresentedHandler: &*handler] };
        drawable
    }

    /// Wraps `-[CAMetalLayer nextDrawable]` (once).
    pub(crate) fn install() {
        if ORIGINAL.get().is_some() {
            return;
        }
        let Some(class) = AnyClass::get(c"CAMetalLayer") else {
            log::warn!("present times: no CAMetalLayer");
            return;
        };
        let Some(method) = class.instance_method(sel!(nextDrawable)) else {
            log::warn!("present times: no nextDrawable");
            return;
        };
        // the original first: the replacement may run as soon as it is in place
        let _ = ORIGINAL.set(method.implementation());
        let hook: NextDrawable = next_drawable;
        // SAFETY: the replacement has the method's signature and calls the original
        unsafe { method.set_implementation(std::mem::transmute::<NextDrawable, Imp>(hook)) };
        log::info!("present times: measuring when frames reach the screen");
    }
}

//! Measures when video frames actually reach the screen (macOS): from the decoder finishing a frame to the
//! display showing it, which includes the swap chain queue and the window server.
//!
//! wgpu takes each drawable from `-[CAMetalLayer nextDrawable]`; that method is wrapped (once, only with
//! PSCONNECTOR_MEASURE_PRESENT=1) so every drawable gets a presented handler, and the drawable is tagged with
//! the video frame the window drew into it. Metal then reports the time it was shown (`presentedTime`, on
//! the same clock as `CACurrentMediaTime`).

use std::sync::Mutex;

use crate::platform::display::FrameWaits;

/// What the frames shown since the last report waited for.
static SHOWN: Mutex<Vec<FrameWaits>> = Mutex::new(Vec::new());

/// The window drew video frame `seq`, decoded `age` ago.
pub(crate) fn frame_drawn(seq: u64, age: std::time::Duration) {
    let decoded = imp::media_time() - age.as_secs_f64();
    *imp::DRAWN.lock().unwrap() = Some((seq, decoded));
}

/// Since the last call.
pub(crate) fn take() -> Vec<FrameWaits> {
    std::mem::take(&mut *SHOWN.lock().unwrap())
}

pub(crate) use imp::install;

mod imp {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{msg_send, sel};

    use std::sync::{Arc, Mutex};

    use super::{FrameWaits, SHOWN};

    /// When a frame got how far, in seconds on the media clock.
    #[derive(Clone, Copy, Default)]
    struct Marks {
        decoded: f64,
        asked: f64,
        given: f64,
        sent: f64,
        gpu_done: f64,
    }

    /// The drawable being drawn into, until its commands are sent.
    static DRAWING: Mutex<Option<(usize, Arc<Mutex<Marks>>)>> = Mutex::new(None);
    static ORIGINAL_PRESENT: OnceLock<Imp> = OnceLock::new();

    type PresentDrawable = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);

    unsafe extern "C-unwind" fn present_drawable(commands: *mut AnyObject, cmd: Sel, drawable: *mut AnyObject) {
        let original: PresentDrawable = unsafe { std::mem::transmute(*ORIGINAL_PRESENT.get().expect("installed")) };
        if let Some((_, marks)) = DRAWING.lock().unwrap().take_if(|(d, _)| *d == drawable as usize) {
            marks.lock().unwrap().sent = media_time();
            let done = block2::RcBlock::new(move |c: *mut AnyObject| {
                // SAFETY: Metal passes the finished command buffer; GPUEndTime is a plain property on the media clock
                marks.lock().unwrap().gpu_done = unsafe { msg_send![c, GPUEndTime] };
            });
            // SAFETY: the buffer is not committed yet: wgpu presents right before it commits
            let _: () = unsafe { msg_send![commands, addCompletedHandler: &*done] };
        }
        unsafe { original(commands, cmd, drawable) }
    }

    /// Wraps `-presentDrawable:` of the class this device's command buffers have (once).
    fn install_present(layer: *mut AnyObject) {
        if ORIGINAL_PRESENT.get().is_some() {
            return;
        }
        // SAFETY: plain Metal calls on the layer's own device; the queue is released when dropped
        let class = unsafe {
            let device: *mut AnyObject = msg_send![layer, device];
            let queue: Option<Retained<AnyObject>> = msg_send![device, newCommandQueue];
            let Some(queue) = queue else { return };
            let buffer: Option<Retained<AnyObject>> = msg_send![&*queue, commandBuffer];
            let Some(buffer) = buffer else { return };
            buffer.class()
        };
        let Some(method) = class.instance_method(sel!(presentDrawable:)) else { return };
        // the original first: the replacement may run as soon as it is in place
        if ORIGINAL_PRESENT.set(method.implementation()).is_ok() {
            let hook: PresentDrawable = present_drawable;
            // SAFETY: the replacement has the method's signature and calls the original
            unsafe { method.set_implementation(std::mem::transmute::<PresentDrawable, Imp>(hook)) };
        }
    }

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
        install_present(layer);
        let asked = media_time();
        let drawable = unsafe { original(layer, cmd) };
        if drawable.is_null() {
            return drawable;
        }
        let Some((seq, decoded)) = *DRAWN.lock().unwrap() else { return drawable };
        if LAST_TAGGED.swap(seq, Ordering::Relaxed) == seq {
            return drawable;
        }
        let marks = Arc::new(Mutex::new(Marks { decoded, asked, given: media_time(), ..Marks::default() }));
        *DRAWING.lock().unwrap() = Some((drawable as usize, marks.clone()));
        let handler = block2::RcBlock::new(move |d: *mut AnyObject| {
            // SAFETY: Metal passes the presented drawable; presentedTime is a plain property (0 if dropped)
            let shown: f64 = unsafe { msg_send![d, presentedTime] };
            let m = *marks.lock().unwrap();
            if shown > 0.0 && m.gpu_done > 0.0 {
                let ms = |from: f64, to: f64| ((to - from) * 1000.0) as f32;
                SHOWN.lock().unwrap().push(FrameWaits {
                    window: ms(m.decoded, m.asked),
                    drawable: ms(m.asked, m.given),
                    commands: ms(m.given, m.sent),
                    gpu: ms(m.sent, m.gpu_done),
                    display: ms(m.gpu_done, shown),
                });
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

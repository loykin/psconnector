//! AI super resolution: VideoToolbox's low-latency super resolution scaler (macOS 26), a machine-learning
//! model made for live video. It scales 8-bit 4:2:0 video-range frames 1.5x (720p to 1080p) into buffers
//! the window draws like the decoder's own. Measured on an M2 Pro: about 2.6 ms a 720p frame.
//!
//! VideoToolbox has no Rust binding for it, so the Objective-C classes are looked up and messaged here.

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use cidre::{arc, cf, cv};
use objc2::encode::{Encode, Encoding};
use objc2::msg_send;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool};

use super::vt::PixelBuf;

/// The only factor the scaler offers for 720p.
const SCALE: f32 = 1.5;

/// CMTime, passed by value.
#[repr(C)]
#[derive(Clone, Copy)]
struct CmTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: the layout and encoding of CoreMedia's CMTime (an unnamed struct).
unsafe impl Encode for CmTime {
    const ENCODING: Encoding = Encoding::Struct("?", &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING]);
}

/// A CVPixelBufferRef, as Objective-C methods take it.
#[repr(transparent)]
#[derive(Clone, Copy)]
struct CvBuf(*mut c_void);

// SAFETY: a pointer to the opaque __CVBuffer struct.
unsafe impl Encode for CvBuf {
    const ENCODING: Encoding = Encoding::Pointer(&Encoding::Struct("__CVBuffer", &[]));
}

fn class(name: &std::ffi::CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name)
}

pub(crate) struct SuperResolution {
    processor: Retained<AnyObject>,
    /// where the scaled frames go; a buffer comes back once no frame holds it
    pool: arc::R<cv::PixelBufPool>,
    input: (usize, usize),
    frames: i64,
}

impl SuperResolution {
    /// Whether this Mac has the scaler (macOS 26 or later on Apple silicon).
    pub(crate) fn available() -> bool {
        let Some(c) = class(c"VTLowLatencySuperResolutionScalerConfiguration") else { return false };
        // SAFETY: a class property returning BOOL.
        let supported: Bool = unsafe { msg_send![c, isSupported] };
        supported.as_bool()
    }

    /// Whether frames of this size can be scaled (720p can, 1080p cannot).
    pub(crate) fn takes(width: usize, height: usize) -> bool {
        Self::available()
            && class(c"VTLowLatencySuperResolutionScalerConfiguration").is_some_and(|c| offers(c, width, height))
    }

    /// A scaler for frames of this size, or why there is none.
    pub(crate) fn new(width: usize, height: usize) -> Result<Self, String> {
        let c = class(c"VTLowLatencySuperResolutionScalerConfiguration").ok_or("needs macOS 26 or later")?;
        if !Self::available() {
            return Err("not supported on this Mac".into());
        }
        let offered = offers(c, width, height);
        if !offered {
            return Err(format!("{width}x{height} cannot be scaled {SCALE}x"));
        }
        // SAFETY: alloc + the documented initializer.
        let config: Retained<AnyObject> = unsafe {
            let a: Allocated<AnyObject> = msg_send![c, alloc];
            msg_send![a, initWithFrameWidth: width as isize, frameHeight: height as isize, scaleFactor: SCALE]
        };
        let processor_class = class(c"VTFrameProcessor").ok_or("no VTFrameProcessor")?;
        // SAFETY: alloc + init; then startSessionWithConfiguration:error: with an NSError out pointer.
        let processor: Retained<AnyObject> = unsafe {
            let a: Allocated<AnyObject> = msg_send![processor_class, alloc];
            msg_send![a, init]
        };
        let mut error: *mut AnyObject = std::ptr::null_mut();
        let started: Bool =
            unsafe { msg_send![&*processor, startSessionWithConfiguration: &*config, error: &mut error] };
        if !started.as_bool() {
            return Err(format!("cannot start: {}", describe(error)));
        }
        // SAFETY: an NSDictionary, toll-free bridged to CFDictionary; the configuration keeps it alive while
        // the pool is made (the pool copies what it needs).
        let pool = unsafe {
            let attrs: *mut AnyObject = msg_send![&*config, destinationPixelBufferAttributes];
            cv::PixelBufPool::new(None, Some(&*(attrs as *const cf::Dictionary)))
        }
        .map_err(|e| format!("output buffers: {e:?}"))?;
        Ok(Self { processor, pool, input: (width, height), frames: 0 })
    }

    /// The size of frames this scaler takes.
    pub(crate) fn input(&self) -> (usize, usize) {
        self.input
    }

    /// Scales one frame; returns when the result is written.
    pub(crate) fn scale(&mut self, src: &PixelBuf) -> Result<PixelBuf, String> {
        let dst = self.pool.pixel_buf().map_err(|e| format!("no output buffer: {e:?}"))?;
        let time = CmTime { value: self.frames, timescale: 60, flags: 1, epoch: 0 };
        self.frames += 1;
        let frame_class = class(c"VTFrameProcessorFrame").ok_or("no VTFrameProcessorFrame")?;
        let params_class =
            class(c"VTLowLatencySuperResolutionScalerParameters").ok_or("no super resolution parameters")?;
        let buf = |pb: &cv::PixelBuf| CvBuf(pb as *const cv::PixelBuf as *mut c_void);
        // SAFETY: documented initializers; both buffers outlive the processing, which is waited for below.
        let params: Retained<AnyObject> = unsafe {
            let a: Allocated<AnyObject> = msg_send![frame_class, alloc];
            let source: Option<Retained<AnyObject>> =
                msg_send![a, initWithBuffer: buf(src), presentationTimeStamp: time];
            let a: Allocated<AnyObject> = msg_send![frame_class, alloc];
            let dest: Option<Retained<AnyObject>> =
                msg_send![a, initWithBuffer: buf(&dst), presentationTimeStamp: time];
            let (Some(source), Some(dest)) = (source, dest) else { return Err("cannot wrap the frames".into()) };
            let a: Allocated<AnyObject> = msg_send![params_class, alloc];
            msg_send![a, initWithSourceFrame: &*source, destinationFrame: &*dest]
        };
        let (tx, rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let done = RcBlock::new(move |_params: *mut AnyObject, error: *mut AnyObject| {
            let _ = tx.try_send(if error.is_null() { Ok(()) } else { Err(describe(error)) });
        });
        // SAFETY: processWithParameters:completionHandler:, the block called once when the frame is done.
        unsafe {
            let _: () = msg_send![&*self.processor, processWithParameters: &*params, completionHandler: &*done];
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok(())) => Ok(dst),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("timed out".into()),
        }
    }
}

impl Drop for SuperResolution {
    fn drop(&mut self) {
        // SAFETY: ends the session started in new().
        unsafe {
            let _: () = msg_send![&*self.processor, endSession];
        }
    }
}

/// Whether the scaler offers `SCALE` for frames of this size.
fn offers(config_class: &AnyClass, width: usize, height: usize) -> bool {
    // SAFETY: documented class method; returns an NSArray of NSNumber, read with its accessors.
    unsafe {
        let factors: Option<Retained<AnyObject>> = msg_send![
            config_class,
            supportedScaleFactorsForFrameWidth: width as isize,
            frameHeight: height as isize
        ];
        let Some(factors) = factors else { return false };
        let count: usize = msg_send![&*factors, count];
        (0..count).any(|i| {
            let n: *mut AnyObject = msg_send![&*factors, objectAtIndex: i];
            let f: f32 = msg_send![n, floatValue];
            f == SCALE
        })
    }
}

/// An NSError's description (or "unknown error").
fn describe(error: *mut AnyObject) -> String {
    if error.is_null() {
        return "unknown error".into();
    }
    // SAFETY: an NSError; localizedDescription is an NSString, UTF8String a C string it owns.
    unsafe {
        let s: *mut AnyObject = msg_send![error, localizedDescription];
        if s.is_null() {
            return "unknown error".into();
        }
        let c: *const std::ffi::c_char = msg_send![s, UTF8String];
        if c.is_null() { "unknown error".into() } else { std::ffi::CStr::from_ptr(c).to_string_lossy().into_owned() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 720p frame like the decoder's: video-range 4:2:0, IOSurface-backed.
    fn frame() -> PixelBuf {
        let surface = cf::Dictionary::new();
        let attrs = cf::DictionaryOf::<cf::String, cf::Type>::with_keys_values(
            &[cv::pixel_buffer_keys::io_surf_props(), cv::pixel_buffer_keys::metal_compatibility()],
            &[surface.as_type_ref(), cf::Boolean::value_true().as_type_ref()],
        );
        cv::PixelBuf::new(1280, 720, cv::PixelFormat::_420V, Some(&attrs)).expect("a 720p buffer")
    }

    #[test]
    fn scales_720p_to_1080p_where_the_mac_has_it() {
        // CI's virtual Macs have the API but offer no factor
        if !SuperResolution::available() || !SuperResolution::takes(1280, 720) {
            eprintln!("super resolution not available here for 720p; skipped");
            return;
        }
        let mut sr = SuperResolution::new(1280, 720).expect("720p is offered 1.5x");
        assert!(SuperResolution::new(1920, 1080).is_err(), "1080p has no factor");
        assert!(SuperResolution::takes(1280, 720) && !SuperResolution::takes(1920, 1080));
        let src = frame();
        let mut times = Vec::new();
        for _ in 0..30 {
            let t0 = std::time::Instant::now();
            let out = sr.scale(&src).expect("scaled");
            times.push(t0.elapsed());
            assert_eq!((out.width(), out.height()), (1920, 1080));
            assert_eq!(out.pixel_format(), cv::PixelFormat::_420V);
        }
        times.sort();
        eprintln!("720p → 1080p: median {:?}, slowest {:?}", times[15], times[29]);
    }
}

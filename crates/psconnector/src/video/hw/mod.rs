//! What the system adds to decoding, registered here so the rest of `video` has no platform code.
//!
//! A platform module (picked at the end of this file) provides:
//!
//! | Item | What it is |
//! |---|---|
//! | `DECODERS` | its decoders (`decode::DecoderEntry`), tried before the software ones |
//! | `STAGES` | its stages after decoding (`stage::StageEntry`), such as AI upscaling |
//! | `decode_thread_started()` | called once by the runtime on the decode thread, to set its priority |
//! | `NativeBuf` ([`Picture`]) | a decoded picture in the decoder's own memory, which the window draws without a copy |
//!
//! macOS: VideoToolbox (`macos/`): H.264 and H.265 (SDR and HDR10), super resolution, pictures in
//! IOSurface-backed buffers, the decode thread at QoS class user-interactive. Windows: Media Foundation
//! (`windows/`): H.264 and H.265 (SDR and HDR10) on the GPU, pictures in shared textures. Other systems
//! register nothing yet (`none.rs`): H.264 is decoded in software and H.265 is not offered. A new system is a
//! module of its own here; the decode thread, the settings and the window then use what it registers
//! without change.

#[allow(unused_imports)]
use super::*;
use super::{Frame, PixelFormat};

/// A decoded picture in the decoder's own memory. It lives as long as the frame holding it.
pub(crate) trait Picture: Clone + Send + Sync + Sized {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    /// The system's handle for the window's GPU import (macOS: the CVPixelBufferRef; Windows: the texture's
    /// shared handle, for an NV12 or P010 picture).
    fn handle(&self) -> *mut std::ffi::c_void;
    /// 8-bit SDR RGB, 3 bytes per pixel, for macros, text recognition and screenshots.
    fn to_rgb(&self, format: PixelFormat, out: &mut [u8]);
}

// Only a system with native pictures makes these frames.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
impl Frame {
    /// A frame that keeps the decoder's picture instead of a copy.
    pub(crate) fn native(buf: NativeBuf, format: PixelFormat, index: u16) -> Self {
        let mut frame = Frame::new(buf.width(), buf.height(), format, Vec::new(), index);
        frame.native = Some(buf);
        frame
    }
}

// the one place that picks what this system registers
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{DECODERS, NativeBuf, STAGES, decode_thread_started};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod none;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(crate) use none::{DECODERS, NativeBuf, STAGES, decode_thread_started};
#[cfg(target_os = "windows")]
pub(crate) use windows::{DECODERS, NativeBuf, STAGES, decode_thread_started};

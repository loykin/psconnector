//! The platform's hardware video decoding, behind one interface so the rest of `video` has no platform code.
//!
//! The interface is the traits below. A platform module (picked at the end of this file) provides one type
//! for each, under the names the rest of `video` uses:
//!
//! | Type | Trait | What it is |
//! |---|---|---|
//! | `NativeBuf` | [`Picture`] | a decoded picture in the decoder's own memory, drawn by the window without a copy |
//! | `HwH264` | [`H264`] | hardware H.264; the software decoder (openh264) takes over when it is missing or fails |
//! | `HwHevc` | [`H265`] | hardware H.265, giving the output `decode_path` chose; H.265 is not offered without it |
//! | `Upscaler` | [`SuperResolution`] | AI upscaling of decoded 8-bit 4:2:0 pictures |
//!
//! macOS: VideoToolbox (`macos/`). Decoded pictures stay in the decoder's IOSurface-backed buffers. Other
//! systems have no hardware path yet (`none.rs`): its types have no values, so the callers take the software
//! path without having to know why. A new platform is a module of its own here that implements the traits.

#[allow(unused_imports)]
use super::*;
use super::{Decoded, PixelFormat};

/// How the hardware H.264 decoder stored a picture.
// Only a platform with a hardware decoder makes these.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coded {
    Bgra,
    /// 8-bit 4:2:0; `full_range` as the stream coded it
    Nv12 {
        full_range: bool,
    },
}

/// Why an H.265 access unit gave no picture.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) enum HevcError {
    /// No key frame yet (or resyncing after a failure): ask the console for one
    MissingKeyframe,
    /// This frame failed; the decoder is reset and waits for a key frame
    Frame(String),
}

/// A decoded picture in the decoder's own memory. It lives as long as the frame holding it.
pub(crate) trait Picture: Clone + Send + Sync + Sized {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    /// The system's handle for the window's GPU import (macOS: the CVPixelBufferRef).
    fn handle(&self) -> *mut std::ffi::c_void;
    /// 8-bit SDR RGB, 3 bytes per pixel, for macros, text recognition and screenshots.
    fn to_rgb(&self, format: PixelFormat, out: &mut [u8]);
}

/// Hardware H.264 decoding.
pub(crate) trait H264: Sized {
    /// Shown in the log while it decodes.
    const NAME: &'static str;
    /// None when this system has none (the software decoder is used).
    fn new() -> Option<Self>;
    /// Drops the decoder's state (after a damaged frame left it stuck).
    fn reset(&mut self);
    /// Decodes one Annex-B access unit; `None` when it gave no picture.
    fn decode(&mut self, annex_b: &[u8]) -> Result<Option<(NativeBuf, Coded)>, String>;
}

/// Hardware H.265 decoding (SDR and HDR).
pub(crate) trait H265: Sized {
    /// Whether H.265 can be asked of the console at all.
    const AVAILABLE: bool;
    /// Shown in the log while it decodes.
    const NAME: &'static str;
    /// A decoder giving `out` (from [`super::decode_path`]): 8-bit video-range 4:2:0, BGRA with HDR mapped
    /// to SDR, or 10-bit video-range 4:2:0 as sent.
    fn new(out: Decoded) -> Option<Self>;
    fn reset(&mut self);
    /// Decodes one Annex-B access unit.
    fn decode(&mut self, annex_b: &[u8]) -> Result<NativeBuf, HevcError>;
}

/// AI upscaling of decoded pictures (8-bit video-range 4:2:0).
pub(crate) trait SuperResolution: Sized {
    fn available() -> bool;
    /// Whether pictures of this size can be scaled (the system's own limits).
    fn takes(width: usize, height: usize) -> bool;
    fn new(width: usize, height: usize) -> Result<Self, String>;
    /// The picture size this upscaler was made for.
    fn input(&self) -> (usize, usize);
    fn scale(&mut self, buf: &NativeBuf) -> Result<NativeBuf, String>;
}

// the one place that picks the decoder for the system it is built for
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{HwH264, HwHevc, NativeBuf, Upscaler};
#[cfg(not(target_os = "macos"))]
mod none;
#[cfg(not(target_os = "macos"))]
pub(crate) use none::{HwH264, HwHevc, NativeBuf, Upscaler};

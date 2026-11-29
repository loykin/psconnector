//! The platform's hardware video decoding, behind one interface so the rest of `video` has no platform code.
//!
//! macOS: VideoToolbox (`macos/`). Decoded pictures stay in the decoder's IOSurface-backed buffers, which the
//! window draws without a copy. Other systems have no hardware path yet: [`HwH264::new`] returns `None`,
//! a [`NativeBuf`] cannot exist and H.265 is not offered, so callers take the software path without
//! having to know why. A new platform implements the same items in a module of its own here.

#[allow(unused_imports)]
use super::*;

/// How the hardware decoder stored a picture.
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

// the one place that picks the decoder for the system it is built for
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;
#[cfg(not(target_os = "macos"))]
mod none;
#[cfg(not(target_os = "macos"))]
pub(crate) use none::*;

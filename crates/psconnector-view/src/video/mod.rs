//! Showing the video: drawing frames on the GPU, the picture adjustment and its saved presets, and the
//! upscaling to the window.

pub(crate) mod gpu;
pub(crate) mod hdr;
#[cfg(target_os = "macos")]
pub(crate) mod metal;
pub(crate) mod native;
pub(crate) mod picture;
pub(crate) mod presets;
pub(crate) mod upscale;

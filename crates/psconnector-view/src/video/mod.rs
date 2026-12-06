//! Showing the video: drawing frames on the GPU, the picture adjustment and its saved presets, and the
//! upscaling to the window. `plan` says which stages a stream goes through; `light` is the frame texture
//! the stages after the picture pass share.

pub(crate) mod commands;
pub(crate) mod gpu;
pub(crate) mod hdr;
pub(crate) mod light;
pub(crate) mod native;
pub(crate) mod picture;
pub(crate) mod plan;
pub(crate) mod presets;
pub(crate) mod upscale;

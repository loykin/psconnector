//! Drawing the decoder's own buffers without copying them. Which way a system does it (macOS: Metal
//! textures over the IOSurface-backed buffers) is in `platform`; systems without one upload frames from
//! memory ([`NativeFrames::new`] returns `None`).

pub(crate) use crate::platform::video_surface::{KIND, NativeFrames};

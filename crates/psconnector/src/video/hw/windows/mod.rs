//! What Windows registers for decoding: Media Foundation's H.264 and H.265 decoders on the GPU (`transform`,
//! `decoders`). Their pictures stay on the GPU in textures the window can open (`picture`). No stages after
//! decoding.

mod decoders;
mod gpu;
mod mf;
mod picture;
mod transform;

use super::super::decode::DecoderEntry;
use super::super::stage::StageEntry;

pub(crate) const DECODERS: &[DecoderEntry] = &[decoders::H264, decoders::H265, decoders::H265_HDR];
pub(crate) const STAGES: &[StageEntry] = &[];
pub(crate) use picture::NativeBuf;

/// Nothing to set: the decode thread keeps the system's default priority.
pub(crate) fn decode_thread_started() {}

//! Nothing registered on this system: H.264 is decoded in software and H.265 is not offered. `NativeBuf`
//! has no values, so a frame never holds one.

use super::super::decode::DecoderEntry;
use super::super::stage::StageEntry;
use super::*;

pub(crate) const DECODERS: &[DecoderEntry] = &[];
pub(crate) const STAGES: &[StageEntry] = &[];

/// Nothing to set: the decode thread keeps the system's default priority.
pub(crate) fn decode_thread_started() {}

#[derive(Clone)]
pub(crate) enum NativeBuf {}

impl Picture for NativeBuf {
    fn width(&self) -> usize {
        match *self {}
    }

    fn height(&self) -> usize {
        match *self {}
    }

    fn handle(&self) -> *mut std::ffi::c_void {
        match *self {}
    }

    fn to_rgb(&self, _format: PixelFormat, _out: &mut [u8]) {
        match *self {}
    }
}

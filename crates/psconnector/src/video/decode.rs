//! The decoding stages' contracts and the decoders there are.
//!
//! A decoder is a [`Decoder`] registered as a [`DecoderEntry`]: the system's hardware decoders
//! (`hw::DECODERS`) first, then the software ones here. The decode thread (`runtime`) takes the first entry
//! that decodes the stream's codec into the output `decode_path` chose, and the next one when it proves
//! unusable. A decoder knows nothing of threads, channels or the console: it gets one access unit at a time
//! and gives an [`Output`] or a [`DecodeError`]; the runtime asks for key frames, resets it and counts.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Instant;

use super::{Decoded, Frame};
use crate::VideoCodec;

/// One coded picture from the console (Annex-B), in the order it must be decoded.
pub(crate) struct AccessUnit {
    /// The console's frame index
    pub(crate) index: u16,
    /// When the stream task finished assembling it
    pub(crate) queued: Instant,
    pub(crate) data: Vec<u8>,
}

/// The edge from the stream task to the decode thread: every unit, in order (H.264 and H.265 refer to
/// earlier pictures, so none may be skipped).
pub(crate) type UnitTx = std::sync::mpsc::Sender<AccessUnit>;
pub(crate) type UnitRx = std::sync::mpsc::Receiver<AccessUnit>;

/// The edge back from the decode thread to the stream task: ask the console for a key frame.
#[derive(Clone, Default)]
pub(crate) struct KeyRequest(Arc<AtomicBool>);

impl KeyRequest {
    /// The decoder needs a key frame to recover.
    pub(crate) fn ask(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether one was asked for since the last call (the stream task sends the request).
    pub(crate) fn take(&self) -> bool {
        self.0.swap(false, Ordering::SeqCst)
    }
}

/// What every decoder is made with.
pub(crate) struct Setup {
    /// The output `decode_path` chose
    // read by the system's decoders (`hw`), which not every system has
    #[allow(dead_code)]
    pub(crate) decoded: Decoded,
    /// The YUV range picked in the window (`VideoRange` as an atomic), read for every frame
    pub(crate) range: Arc<AtomicU8>,
}

/// Why an access unit gave no picture.
// made by the system's decoders (`hw`), which not every system has
#[allow(dead_code)]
pub(crate) enum DecodeError {
    /// No key frame yet: ask the console for one
    NeedKey,
    /// This unit failed; the decoder may recover by itself (logged sparingly)
    Failed(String),
    /// The decoder's state is broken: reset it now and wait for a key frame
    Broken(String),
}

/// What a decoder made of one access unit.
pub(crate) enum Output {
    Picture(Frame),
    /// Decoded, but not made into a picture because it was not wanted
    Skipped,
    /// No picture (yet) from this unit
    Nothing,
}

/// One decoder. Made and run on the decode thread, so it need not be `Send`.
pub(crate) trait Decoder {
    /// Decodes `unit`. `wanted` is false when a later unit is already waiting: the unit must still be
    /// decoded (later ones refer to it), but its picture will not be shown, so making it can be skipped.
    fn decode(&mut self, unit: &AccessUnit, wanted: bool) -> Result<Output, DecodeError>;

    /// Drops the decoder's state (after a damaged frame left it stuck).
    fn reset(&mut self);

    /// A frame this decoder made that nothing holds any more, to reuse its memory.
    fn recycle(&mut self, _frame: Frame) {}
}

/// A registered decoder.
pub(crate) struct DecoderEntry {
    /// Shown in the log while it decodes
    pub(crate) name: &'static str,
    /// Hardware decoders are skipped with PSCONNECTOR_H264=software
    pub(crate) hardware: bool,
    /// Whether it decodes `codec` into `decoded`
    pub(crate) takes: fn(VideoCodec, Decoded) -> bool,
    /// None when it cannot start here after all
    pub(crate) make: fn(&Setup) -> Option<Box<dyn Decoder>>,
}

/// Software decoders, after the system's own.
const SOFTWARE: &[DecoderEntry] = &[super::software::OPENH264];

/// Every decoder, in the order they are tried.
pub(crate) fn decoders() -> impl Iterator<Item = &'static DecoderEntry> {
    super::hw::DECODERS.iter().chain(SOFTWARE)
}

/// The decoders for `codec` giving `decoded`, in the order they are tried.
pub(crate) fn decoders_for(codec: VideoCodec, decoded: Decoded) -> Vec<&'static DecoderEntry> {
    let software_only = std::env::var("PSCONNECTOR_H264").as_deref() == Ok("software");
    // the switch is for H.264, which has a software decoder to fall back on
    let skip_hardware = software_only && codec == VideoCodec::H264;
    decoders().filter(|d| (d.takes)(codec, decoded) && !(skip_hardware && d.hardware)).collect()
}

/// Whether this system can decode the H.265 stream (else only H.264 is requested).
pub(crate) fn hevc_available() -> bool {
    decoders().any(|d| (d.takes)(VideoCodec::H265, Decoded::Yuv8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn h264_always_has_a_decoder_and_software_comes_last() {
        let all = decoders_for(VideoCodec::H264, Decoded::Yuv8);
        assert_eq!(all.last().map(|d| d.name), Some(super::super::software::OPENH264.name));
        assert!(all.iter().rev().skip(1).all(|d| d.hardware), "hardware decoders are tried first");
    }

    #[test]
    fn hevc_is_offered_only_with_a_decoder() {
        assert_eq!(hevc_available(), !decoders_for(VideoCodec::H265, Decoded::Yuv8).is_empty());
    }
}

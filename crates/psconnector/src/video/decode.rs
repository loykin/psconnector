//! The decoding stages' contracts and the decoders there are.
//!
//! A decoder is a [`Decoder`] registered as a [`DecoderEntry`]: the system's hardware decoders
//! (`hw::DECODERS`) first, then the software ones here. The decode thread (`runtime`) takes the first entry
//! that decodes the stream's codec into the output `decode_path` chose, and the next one when it proves
//! unusable. A decoder knows nothing of threads, channels or the console: it gets one access unit at a time
//! and gives an [`Output`] or a [`DecodeError`]; the runtime asks for key frames, resets it and counts.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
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

/// The edge back from the decode thread to the stream task: tell the console the picture is damaged from
/// a frame on, so it codes the next frames from pictures before it (and the decoder recovers), or ask for a
/// key frame when no frame is known; and ask for a key frame outright when the decoder has nothing to
/// decode from (a fresh decoder after a reset).
#[derive(Clone)]
pub(crate) struct KeyRequest(Arc<AtomicU32>, Arc<AtomicBool>);

/// Nothing asked
const NOT_ASKED: u32 = u32::MAX;
/// Asked, with no damaged frame known
const NO_FRAME: u32 = 1 << 16;

impl Default for KeyRequest {
    fn default() -> Self {
        Self(Arc::new(AtomicU32::new(NOT_ASKED)), Arc::new(AtomicBool::new(false)))
    }
}

impl KeyRequest {
    /// The decoder needs help to recover: the picture is damaged from frame `from` on (`None`: no picture
    /// yet, or the frame is not known). A frame already asked for and not yet sent is kept.
    pub(crate) fn ask(&self, from: Option<u16>) {
        let value = from.map_or(NO_FRAME, u32::from);
        let _ = self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, |old| match old {
            NOT_ASKED | NO_FRAME => Some(value),
            _ => None,
        });
    }

    /// What was asked for since the last call (the stream task sends the request): `Some(Some(frame))`
    /// the first damaged frame, `Some(None)` no frame known.
    pub(crate) fn take(&self) -> Option<Option<u16>> {
        match self.0.swap(NOT_ASKED, Ordering::SeqCst) {
            NOT_ASKED => None,
            NO_FRAME => Some(None),
            frame => Some(Some(frame as u16)),
        }
    }

    /// The decoder holds no pictures to code from: only a key frame helps. A corrupt-frame report does
    /// not bring one (the console codes from older pictures instead), an IDR request does.
    pub(crate) fn ask_key_frame(&self) {
        self.1.store(true, Ordering::SeqCst);
    }

    /// Whether a key frame was asked for since the last call.
    pub(crate) fn take_key_frame(&self) -> bool {
        self.1.swap(false, Ordering::SeqCst)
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
    /// This unit failed; the decoder keeps its state and goes on with the next unit. The runtime tells the
    /// console the picture is damaged (logged sparingly)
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

/// Whether this system can decode `codec`, HDR shown in at least one way.
pub(crate) fn available(codec: VideoCodec) -> bool {
    [Decoded::Yuv8, Decoded::SdrFromHdr, Decoded::Hdr10]
        .into_iter()
        .any(|decoded| makes(codec, decoded) && decoders().any(|d| (d.takes)(codec, decoded)))
}

/// Whether `decode_path` ever asks for `decoded` from a `codec` stream.
fn makes(codec: VideoCodec, decoded: Decoded) -> bool {
    [false, true].into_iter().any(|hdr| super::decode_path(codec, 0, 0, hdr).decoded == decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_frame_request_is_taken_once() {
        let key = KeyRequest::default();
        assert!(!key.take_key_frame());
        key.ask_key_frame();
        key.ask_key_frame();
        assert!(key.take_key_frame());
        assert!(!key.take_key_frame());
        // separate from the damaged-frame report
        assert_eq!(key.take(), None);
    }

    #[test]
    fn key_request_keeps_the_first_damaged_frame_until_sent() {
        let key = KeyRequest::default();
        assert_eq!(key.take(), None);
        key.ask(None);
        key.ask(Some(7));
        key.ask(Some(9));
        key.ask(None);
        assert_eq!(key.take(), Some(Some(7)), "a frame replaces 'no frame', and the first frame stays");
        assert_eq!(key.take(), None);
        key.ask(None);
        assert_eq!(key.take(), Some(None));
        key.ask(Some(u16::MAX));
        assert_eq!(key.take(), Some(Some(u16::MAX)));
    }

    #[test]
    fn h264_always_has_a_decoder_and_software_comes_last() {
        let all = decoders_for(VideoCodec::H264, Decoded::Yuv8);
        assert_eq!(all.last().map(|d| d.name), Some(super::super::software::OPENH264.name));
        assert!(all.iter().rev().skip(1).all(|d| d.hardware), "hardware decoders are tried first");
    }

    #[test]
    fn a_codec_is_offered_only_with_a_decoder() {
        assert!(available(VideoCodec::H264));
        assert_eq!(available(VideoCodec::H265), !decoders_for(VideoCodec::H265, Decoded::Yuv8).is_empty());
        assert_eq!(available(VideoCodec::H265Hdr), !decoders_for(VideoCodec::H265Hdr, Decoded::SdrFromHdr).is_empty());
    }
}

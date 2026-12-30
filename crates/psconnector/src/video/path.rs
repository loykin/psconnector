//! Which way a stream goes through decoding, known before connecting. The decoders take their output from
//! here and the settings offer only what the chosen stream can use, so the two cannot disagree.
//!
//! ```text
//! H.264 / H.265 SDR ─→ 8-bit 4:2:0 ─→ [AI upscaling: sizes the scaler takes] ─→ window (adjusted, upscaled)
//! H.265 HDR ─┬─ HDR window ─→ 10-bit HDR10 ───────────────────────────────────→ window (as sent)
//!            └─ SDR window ─→ BGRA, HDR mapped to SDR ────────────────────────→ window (adjusted, upscaled)
//! ```
//!
//! The software H.264 decoder (when the hardware one fails) gives RGB instead, which AI upscaling skips.

use crate::VideoCodec;

/// What the decoder hands over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded {
    /// 8-bit video-range 4:2:0: SDR streams
    Yuv8,
    /// HDR streams on an SDR window: BGRA mapped to SDR by the system, or 10-bit pictures the window maps
    SdrFromHdr,
    /// 10-bit HDR10 as sent: HDR streams on an HDR window
    Hdr10,
}

/// The way a stream goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodePath {
    pub decoded: Decoded,
    /// AI upscaling can take these frames (when it is turned on)
    pub ai_upscale: bool,
}

impl DecodePath {
    /// The frames are SDR values, which the picture adjustment and the window's upscalers work on.
    pub fn sdr(self) -> bool {
        self.decoded != Decoded::Hdr10
    }
}

/// The way a `codec` stream of `width`x`height` goes; `hdr_passthrough` as in `Options`.
pub fn decode_path(codec: VideoCodec, width: u32, height: u32, hdr_passthrough: bool) -> DecodePath {
    let decoded = match codec {
        VideoCodec::H264 | VideoCodec::H265 => Decoded::Yuv8,
        VideoCodec::H265Hdr if hdr_passthrough => Decoded::Hdr10,
        VideoCodec::H265Hdr => Decoded::SdrFromHdr,
    };
    let ai_upscale = super::stage::takes(super::stage::Kind::SuperResolution, decoded, width as usize, height as usize);
    DecodePath { decoded, ai_upscale }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_takes_its_own_way_and_never_the_ai_upscaler() {
        for passthrough in [false, true] {
            let p = decode_path(VideoCodec::H265Hdr, 1280, 720, passthrough);
            assert!(!p.ai_upscale);
            assert_eq!(p.sdr(), !passthrough);
        }
        for codec in [VideoCodec::H264, VideoCodec::H265] {
            assert_eq!(decode_path(codec, 1920, 1080, true).decoded, Decoded::Yuv8);
            assert!(!decode_path(codec, 1920, 1080, true).ai_upscale, "1080p has no AI factor");
            assert_eq!(
                decode_path(codec, 1280, 720, false).ai_upscale,
                super::super::stage::takes(super::super::stage::Kind::SuperResolution, Decoded::Yuv8, 1280, 720),
                "720p SDR is upscaled where the system takes it (not on every Mac: CI's has the model but no factor)"
            );
        }
    }
}

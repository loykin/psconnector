//! VideoToolbox's H.264 and H.265 decoders as registered decoders. The pictures stay in the decoder's
//! IOSurface-backed buffers, which the window draws without a copy.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use super::super::super::decode::{AccessUnit, DecodeError, Decoder, DecoderEntry, Output};
use super::super::super::{Decoded, Frame, H264Color, Matrix, PixelFormat, VideoRange};
use super::NativeBuf;
use super::vt::{self, HevcError, HevcOut};
use crate::VideoCodec;

pub(super) const H264: DecoderEntry = DecoderEntry {
    name: "VideoToolbox H.264 (hardware)",
    hardware: true,
    takes: |codec, decoded| codec == VideoCodec::H264 && decoded == Decoded::Yuv8,
    make: |setup| {
        Some(Box::new(VtH264 { vt: vt::VtH264::new(), color: H264Color::default(), range: setup.range.clone() }))
    },
};

pub(super) const H265: DecoderEntry = DecoderEntry {
    name: "VideoToolbox H.265 (hardware)",
    hardware: true,
    takes: |codec, _| matches!(codec, VideoCodec::H265 | VideoCodec::H265Hdr),
    make: |setup| {
        let (out, format) = match setup.decoded {
            Decoded::Yuv8 => (HevcOut::Yuv8, PixelFormat::Nv12 { full_range: false, bt709: true }),
            Decoded::SdrFromHdr => (HevcOut::Bgra, PixelFormat::BgraHdr8),
            Decoded::Hdr10 => (HevcOut::Yuv10, PixelFormat::Hdr10),
        };
        Some(Box::new(VtHevc { vt: vt::VtHevc::new(out), format }))
    },
};

struct VtH264 {
    vt: vt::VtH264,
    color: H264Color,
    range: Arc<AtomicU8>,
}

impl Decoder for VtH264 {
    fn decode(&mut self, unit: &AccessUnit, _wanted: bool) -> Result<Output, DecodeError> {
        self.color.follow(&unit.data);
        let Some(pb) = self.vt.decode(&unit.data).map_err(DecodeError::Failed)? else { return Ok(Output::Nothing) };
        let format = match pb.pixel_format() {
            cidre::cv::PixelFormat::_32_BGRA => PixelFormat::Bgra8,
            f => {
                // the samples are as coded; a range picked by hand only changes how the window reads them
                let coded_full = f == cidre::cv::PixelFormat::_420F;
                let full_range = match VideoRange::from_atomic(self.range.load(Ordering::Relaxed)) {
                    VideoRange::Auto => coded_full,
                    VideoRange::Limited => false,
                    VideoRange::Full => true,
                };
                let bt709 = self.color.spec(&self.range).matrix == Matrix::Bt709;
                PixelFormat::Nv12 { full_range, bt709 }
            }
        };
        Ok(Output::Picture(Frame::native(NativeBuf(pb), format, unit.index)))
    }

    fn reset(&mut self) {
        self.vt.reset();
    }
}

struct VtHevc {
    vt: vt::VtHevc,
    format: PixelFormat,
}

impl Decoder for VtHevc {
    fn decode(&mut self, unit: &AccessUnit, _wanted: bool) -> Result<Output, DecodeError> {
        match self.vt.decode(&unit.data) {
            Ok(pb) => Ok(Output::Picture(Frame::native(NativeBuf(pb), self.format, unit.index))),
            Err(HevcError::MissingKeyframe) => Err(DecodeError::NeedKey),
            Err(HevcError::Frame(e)) => Err(DecodeError::Failed(format!("HEVC decode failed: {e}"))),
            Err(HevcError::Setup(e)) => Err(DecodeError::Broken(e)),
        }
    }

    fn reset(&mut self) {
        self.vt.reset();
    }
}

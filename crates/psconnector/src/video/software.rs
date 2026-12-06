//! H.264 in software (openh264): every system has it, after the system's own decoders. It gives packed RGB
//! (converted here, in parallel), which AI upscaling skips.

use std::sync::Arc;
use std::sync::atomic::AtomicU8;

use openh264::formats::YUVSource;

use super::decode::{AccessUnit, DecodeError, Decoder, DecoderEntry, Output};
use super::{Decoded, Frame, H264Color, PixelFormat, YuvLevels, write_rgb8};
use crate::VideoCodec;

pub(crate) const OPENH264: DecoderEntry = DecoderEntry {
    name: "openh264 (software)",
    hardware: false,
    takes: |codec, decoded| codec == VideoCodec::H264 && decoded == Decoded::Yuv8,
    make: |setup| match OpenH264::new(setup.range.clone()) {
        Ok(d) => Some(Box::new(d)),
        Err(e) => {
            log::warn!("cannot create the H.264 decoder: {e}");
            None
        }
    },
};

struct OpenH264 {
    dec: openh264::decoder::Decoder,
    color: H264Color,
    range: Arc<AtomicU8>,
    /// the pixels of the next frame
    rgb: Vec<u8>,
    /// frames given back (`recycle`), whose pixel memory the next frames reuse: a 1080p frame is 6 MB
    reusable: Vec<Frame>,
    levels_logged: bool,
}

impl OpenH264 {
    fn new(range: Arc<AtomicU8>) -> Result<Self, openh264::Error> {
        Ok(Self {
            dec: openh264::decoder::Decoder::new()?,
            color: H264Color::default(),
            range,
            rgb: Vec::new(),
            reusable: Vec::new(),
            levels_logged: false,
        })
    }
}

impl Decoder for OpenH264 {
    fn decode(&mut self, unit: &AccessUnit, wanted: bool) -> Result<Output, DecodeError> {
        self.color.follow(&unit.data);
        let yuv = match self.dec.decode(&unit.data) {
            Ok(Some(yuv)) => yuv,
            Ok(None) => return Ok(Output::Nothing),
            Err(e) => {
                log::debug!("failed to decode frame {}: {e}", unit.index);
                return Ok(Output::Nothing);
            }
        };
        // a picture nobody will see is not turned into RGB
        if !wanted {
            return Ok(Output::Skipped);
        }
        if !self.levels_logged {
            let levels = YuvLevels::from_frame(&yuv);
            log::info!(
                "video levels before RGB: Y={}..{} ({:.2}% outside 16..235, zero={}, 255={}), U={}..{} ({:.2}% outside 16..240), V={}..{} ({:.2}% outside 16..240)",
                levels.y.min,
                levels.y.max,
                levels.y.outside_percent(),
                levels.y.at_zero,
                levels.y.at_full,
                levels.u.min,
                levels.u.max,
                levels.u.outside_percent(),
                levels.v.min,
                levels.v.max,
                levels.v.outside_percent(),
            );
            self.levels_logged = true;
        }
        let (w, h) = yuv.dimensions();
        if self.rgb.capacity() < w * h * 3
            && let Some(frame) = self.reusable.pop()
        {
            self.rgb = frame.into_data();
        }
        self.rgb.resize(w * h * 3, 0);
        write_rgb8(&yuv, self.color.spec(&self.range), &mut self.rgb);
        Ok(Output::Picture(Frame::new(w, h, PixelFormat::Rgb8, std::mem::take(&mut self.rgb), unit.index)))
    }

    fn reset(&mut self) {
        match openh264::decoder::Decoder::new() {
            Ok(d) => self.dec = d,
            Err(e) => log::warn!("cannot restart the H.264 decoder: {e}"),
        }
    }

    fn recycle(&mut self, frame: Frame) {
        if frame.format == PixelFormat::Rgb8 {
            self.reusable.push(frame);
            if self.reusable.len() > 8 {
                self.reusable.remove(0);
            }
        }
    }
}

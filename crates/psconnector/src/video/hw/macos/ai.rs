//! AI upscaling as a stage after decoding: decoded 8-bit 4:2:0 video-range frames of a size the scaler
//! takes go through VideoToolbox super resolution (`super_resolution`) while it is switched on; every other
//! frame (full range, RGB from the software decoder, sizes without a factor, HDR) is shown as decoded.

use log::{info, warn};

use super::super::super::stage::{self, FrameStage, Kind, StageEntry, VideoControls};
use super::super::super::{Decoded, Frame, PixelFormat};
use super::super::Picture as _;
use super::NativeBuf;
use super::super_resolution::SuperResolution;

pub(super) const SUPER_RESOLUTION: StageEntry = StageEntry {
    kind: Kind::SuperResolution,
    available: SuperResolution::available,
    takes: |decoded, width, height| decoded == Decoded::Yuv8 && SuperResolution::takes(width, height),
    make: |setup| (setup.decoded == Decoded::Yuv8).then(|| Box::new(Ai::default()) as Box<dyn FrameStage>),
};

/// One decode thread's upscaler, made for the size it sees.
#[derive(Default)]
struct Ai {
    scaler: Option<SuperResolution>,
    /// a size the scaler could not be made for (not tried again)
    refused: Option<(usize, usize)>,
    failures: u32,
}

impl FrameStage for Ai {
    fn run(&mut self, frame: Frame, controls: &VideoControls) -> Frame {
        let (Some(buf), PixelFormat::Nv12 { full_range: false, bt709 }) = (&frame.native, frame.format) else {
            return frame;
        };
        let size = (buf.width(), buf.height());
        if !controls.super_resolution() || !stage::takes(Kind::SuperResolution, Decoded::Yuv8, size.0, size.1) {
            self.scaler = None;
            return frame;
        }
        if self.scaler.as_ref().is_some_and(|s| s.input() != size) {
            self.scaler = None;
        }
        if self.scaler.is_none() {
            if self.refused == Some(size) {
                return frame;
            }
            match SuperResolution::new(size.0, size.1) {
                Ok(s) => {
                    info!("AI upscaling {}x{} 1.5x", size.0, size.1);
                    self.scaler = Some(s);
                }
                Err(e) => {
                    warn!("AI upscaling unavailable for {}x{}: {e}", size.0, size.1);
                    self.refused = Some(size);
                    return frame;
                }
            }
        }
        let scaler = self.scaler.as_mut().expect("made above");
        match scaler.scale(&buf.0) {
            Ok(out) => Frame::native(NativeBuf(out), PixelFormat::Nv12 { full_range: false, bt709 }, frame.index),
            Err(e) => {
                self.failures += 1;
                if self.failures.is_power_of_two() {
                    warn!("AI upscaling failed ({} times): {e}", self.failures);
                }
                frame
            }
        }
    }
}

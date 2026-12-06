//! Which of the window's stages a stream goes through, known before connecting: the decoding path
//! (`psconnector::decode_path`) and what follows it here. The settings offer only what this plan uses; the
//! renderer takes the same branches from each frame's format (HDR10 frames skip the adjustment's SDR steps
//! and the upscalers), so a plan and what is drawn agree.
//!
//! ```text
//!              ┌─ SDR (8-bit, or HDR mapped to SDR) ─→ AI upscale? ─→ supply ─→ picture: adjust ─→ upscale ───────┐
//! stream ─ decode                                                                                                 ├→ present
//!              └─ HDR10 (HDR window) ─────────────────────────────→ supply ─→ picture: as sent ─→ upscale (HDR) ─┘
//!
//! Upscaling HDR10 takes a mode that scales linear light (`Mode::takes`: MetalFX).
//! ```

use psconnector::{DecodePath, VideoCodec};

use crate::quality::Quality;
use crate::video::light::Light;
use crate::video::upscale::Mode;

/// The stages a stream goes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) decode: DecodePath,
    /// The picture adjustment (brightness, colours, presets) applies
    pub(crate) adjust: bool,
}

impl Plan {
    /// Whether the window's upscaler `mode` scales this stream (when the window is larger than it): every
    /// mode for SDR frames, only the modes that take HDR frames for HDR10.
    pub(crate) fn upscales_with(self, mode: Mode) -> bool {
        mode.takes(self.light())
    }

    /// The frame texture's light after the picture pass.
    pub(crate) fn light(self) -> Light {
        if self.decode.sdr() { Light::Sdr } else { Light::Hdr }
    }
}

/// The plan for this stream on this window.
pub(crate) fn plan(quality: Quality, codec: VideoCodec) -> Plan {
    let s = quality.stream(None);
    let decode = psconnector::decode_path(codec, s.width, s.height, crate::video::hdr::enabled());
    Plan { decode, adjust: decode.sdr() }
}

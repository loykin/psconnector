//! Stages after the decoder, on the decode thread: each takes the decoded frame and gives the frame to show
//! (the same one when it has nothing to do). They are registered as [`StageEntry`]s by the system
//! (`hw::STAGES`: AI upscaling on macOS 26) and run in that order, right after the decoder, with no
//! channel between them. What they do is switched while streaming through [`VideoControls`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::decode::Setup;
use super::{Decoded, Frame};

/// Switches for the stages after decoding, shared by the app and every connection it makes (so a setting
/// outlives a reconnect). Cloning gives another handle to the same switches.
#[derive(Clone, Debug, Default)]
pub struct VideoControls(Arc<Controls>);

#[derive(Debug, Default)]
struct Controls {
    super_resolution: AtomicBool,
}

impl VideoControls {
    /// Turns AI upscaling of decoded frames on or off (from the next frame), where the system has it
    /// ([`super_resolution_available`]) and the stream can take it ([`crate::DecodePath::ai_upscale`]).
    pub fn set_super_resolution(&self, on: bool) {
        self.0.super_resolution.store(on, Ordering::Relaxed);
    }

    pub fn super_resolution(&self) -> bool {
        self.0.super_resolution.load(Ordering::Relaxed)
    }
}

/// What a stage can do, for the settings and `decode_path`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Upscales decoded 8-bit 4:2:0 frames with a model ([`VideoControls::set_super_resolution`])
    SuperResolution,
}

/// One stage after the decoder. Made and run on the decode thread, so it need not be `Send`.
pub(crate) trait FrameStage {
    /// The frame to show for `frame`.
    fn run(&mut self, frame: Frame, controls: &VideoControls) -> Frame;
}

/// A registered stage.
pub(crate) struct StageEntry {
    pub(crate) kind: Kind,
    /// Whether this system can run it at all
    pub(crate) available: fn() -> bool,
    /// Whether it works on frames of this output and size (asked once per size; may be slow)
    pub(crate) takes: fn(Decoded, usize, usize) -> bool,
    /// None when it has nothing to do for this stream
    pub(crate) make: fn(&Setup) -> Option<Box<dyn FrameStage>>,
}

/// Every stage, in the order they run.
pub(crate) fn stages() -> impl Iterator<Item = &'static StageEntry> {
    super::hw::STAGES.iter()
}

/// Whether a stage of `kind` works on frames of this output and size here.
pub(crate) fn takes(kind: Kind, decoded: Decoded, width: usize, height: usize) -> bool {
    type Asked = Vec<((Kind, Decoded, usize, usize), bool)>;
    static ASKED: Mutex<Asked> = Mutex::new(Vec::new());
    let key = (kind, decoded, width, height);
    if let Some(&(_, t)) = ASKED.lock().unwrap().iter().find(|(k, _)| *k == key) {
        return t;
    }
    let t = stages().any(|s| s.kind == kind && (s.available)() && (s.takes)(decoded, width, height));
    ASKED.lock().unwrap().push((key, t));
    t
}

/// Whether this system can upscale decoded frames with AI.
pub fn super_resolution_available() -> bool {
    stages().any(|s| s.kind == Kind::SuperResolution && (s.available)())
}

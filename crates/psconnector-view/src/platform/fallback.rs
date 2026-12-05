//! What a system without a feature does instead, shared by the systems that lack it (Windows and others for
//! now). Each answers "not available" in the way its interface expects.

use std::time::Duration;

pub(super) fn potential_headroom() -> f32 {
    1.0
}

pub(super) fn current_headroom() -> f32 {
    1.0
}

pub(super) fn install_drawables() {}

pub(super) fn set_fullscreen(_on: bool) {}

pub(super) fn install_present_times() {}

pub(super) fn frame_drawn(_seq: u64, _age: Duration) {}

pub(super) fn take_present_times() -> Vec<f32> {
    Vec::new()
}

pub(super) fn read_text(_png: &[u8]) -> Result<Vec<String>, String> {
    Err("OCR is only supported on macOS for now".into())
}

pub(super) const NATIVE_FRAMES: &str = "copied (no native frames on this platform)";

use std::sync::Arc;

use eframe::wgpu;
use psconnector::Frame;

/// No GPU upscaler of the system's own here.
pub(crate) fn spatial_available(_device: &wgpu::Device) -> bool {
    false
}

/// No values: `SpatialScaler::new` never gives one.
pub(crate) enum SpatialScaler {}

impl SpatialScaler {
    pub(crate) fn new(_device: &wgpu::Device, _frame: &wgpu::Texture, _result: &wgpu::Texture) -> Option<Self> {
        None
    }

    pub(crate) fn encode(&self, _encoder: &mut wgpu::CommandEncoder) {
        match *self {}
    }
}

/// No native frames: this type has no values, so `Option<NativeFrames>` is always `None`.
pub(crate) enum NativeFrames {}

impl NativeFrames {
    pub(crate) fn new(_device: &wgpu::Device) -> Option<Self> {
        None
    }

    pub(crate) fn textures(&mut self, _device: &wgpu::Device, _frame: &Arc<Frame>) -> Option<Vec<wgpu::Texture>> {
        match *self {}
    }
}

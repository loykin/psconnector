//! The system's own spatial upscaler (`platform::gpu_upscale`: MetalFX on macOS), edge-aware like FSR's
//! EASU but tuned by Apple for its GPUs. It has no sharpness setting.

use eframe::wgpu;

use super::{Method, Size, Upscale};
use crate::platform::gpu_upscale::SpatialScaler;
use crate::video::commands::Commands;

#[derive(Default)]
pub(super) struct MetalFx {
    scaler: Option<SpatialScaler>,
    /// the result until wgpu has written it once: wgpu clears a texture it has not written before its first
    /// use, which would wipe what the scaler wrote behind its back
    unwritten: Option<wgpu::TextureView>,
}

impl Method for MetalFx {
    /// The scaler only enlarges: a window not larger than the stream shows the frame as it is.
    fn wanted(&self, input: Size, window: Size) -> bool {
        window.0 > input.0 && window.1 > input.1
    }

    fn result_size(&self, _input: Size, window: Size) -> Size {
        window
    }

    fn bind(&mut self, device: &wgpu::Device, frame: &wgpu::TextureView, input: Size, result: &wgpu::TextureView) {
        let result = result.texture();
        self.unwritten = Some(result.create_view(&Default::default()));
        self.scaler = SpatialScaler::new(device, frame.texture(), result);
        if self.scaler.is_none() {
            log::warn!("MetalFX: no scaler for {input:?} to {}x{}", result.width(), result.height());
        }
    }

    fn draw(&mut self, _queue: &wgpu::Queue, commands: &mut Commands, _settings: &Upscale) {
        let Some(s) = &self.scaler else { return };
        if let Some(view) = self.unwritten.take() {
            super::clear(commands.wgpu(), &view);
        }
        commands.separate(|e| s.encode(e));
    }
}

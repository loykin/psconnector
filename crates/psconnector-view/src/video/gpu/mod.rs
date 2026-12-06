//! The video renderer, in stages: frame supply (`supply`: the decoded frame onto the GPU, without a copy
//! where the system allows) → picture pass (`picture`: any format to the frame texture, picture adjustment,
//! HDR10 kept as linear light; the frame texture is a `video::light::Light`) → upscaling (`video::upscale`)
//! → present (`present`: into the
//! window, HDR fitted under the display's headroom). This module only connects them.

mod picture;
mod present;
mod supply;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui;
use eframe::egui_wgpu::{CallbackResources, CallbackTrait, RenderState, ScreenDescriptor};
use eframe::wgpu;
use psconnector::Frame;

use crate::video::commands::Commands;
use crate::video::picture::Lut;
use crate::video::upscale::{Upscale, Upscaler};

use picture::PicturePass;
use present::{Present, PresentParams};
use supply::FrameSupply;

pub(super) struct Pending {
    pub(super) frame: Arc<Frame>,
    pub(super) table: [[i32; 4]; 256],
    pub(super) multipliers: [i32; 2],
    pub(super) picture_version: u64,
}

struct Shared {
    pending: Mutex<Option<Pending>>,
    upscale: Mutex<Upscale>,
    /// the display's headroom above SDR white (f32 bits), for HDR frames
    headroom: AtomicU32,
    target_is_srgb: bool,
    /// the system has its own spatial upscaler (`Mode::MetalFx`)
    system_upscaler: bool,
    prepare_count: AtomicU32,
    prepare_nanos: AtomicU64,
}

#[derive(Clone)]
pub(crate) struct GpuVideo {
    shared: Arc<Shared>,
}

impl GpuVideo {
    pub(crate) fn new(render_state: &RenderState) -> Self {
        let resources = Resources::new(&render_state.device, render_state.target_format);
        render_state.renderer.write().callback_resources.insert(resources);
        log::info!("video renderer: GPU picture shader ({:?})", render_state.target_format);
        let system_upscaler = crate::platform::gpu_upscale::available(&render_state.device);
        let mut upscale = Upscale::saved();
        if upscale.mode == crate::video::upscale::Mode::MetalFx && !system_upscaler {
            upscale.mode = crate::video::upscale::Mode::Off;
        }
        psconnector::set_super_resolution(upscale.ai);
        Self {
            shared: Arc::new(Shared {
                pending: Mutex::new(None),
                upscale: Mutex::new(upscale),
                headroom: AtomicU32::new(1.0_f32.to_bits()),
                target_is_srgb: render_state.target_format.is_srgb(),
                system_upscaler,
                prepare_count: AtomicU32::new(0),
                prepare_nanos: AtomicU64::new(0),
            }),
        }
    }

    pub(crate) fn submit(&self, frame: Arc<Frame>, lut: &Lut, picture_version: u64) {
        let (table, multipliers) = lut.gpu_table();
        *self.shared.pending.lock().unwrap() = Some(Pending { frame, table, multipliers, picture_version });
    }

    pub(crate) fn paint_callback(&self, rect: egui::Rect) -> egui::PaintCallback {
        eframe::egui_wgpu::Callback::new_paint_callback(rect, VideoCallback { shared: self.shared.clone(), rect })
    }

    /// How many times SDR white the display can show now (HDR frames are fitted under it).
    pub(crate) fn set_headroom(&self, headroom: f32) {
        self.shared.headroom.store(headroom.max(1.0).to_bits(), Ordering::Relaxed);
    }

    /// Whether `Mode::MetalFx` can be used here.
    pub(crate) fn system_upscaler(&self) -> bool {
        self.shared.system_upscaler
    }

    pub(crate) fn upscale(&self) -> Upscale {
        *self.shared.upscale.lock().unwrap()
    }

    /// Changes the upscaling; `save` keeps it for the next run too.
    pub(crate) fn set_upscale(&self, u: Upscale, save: bool) {
        *self.shared.upscale.lock().unwrap() = u;
        psconnector::set_super_resolution(u.ai);
        if save {
            u.save();
        }
    }

    pub(crate) fn take_prepare_stats(&self) -> (u32, f64) {
        let count = self.shared.prepare_count.swap(0, Ordering::Relaxed);
        let nanos = self.shared.prepare_nanos.swap(0, Ordering::Relaxed);
        let ms = if count == 0 { 0.0 } else { nanos as f64 / 1_000_000.0 / f64::from(count) };
        (count, ms)
    }
}

struct VideoCallback {
    shared: Arc<Shared>,
    /// where the video goes, in points
    rect: egui::Rect,
}

impl CallbackTrait for VideoCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let r = callback_resources.get_mut::<Resources>().expect("GPU video resources");
        // the video work in command buffers of its own, submitted before the window's encoder (unused here): a
        // system upscaler encodes raw commands, which may not share an encoder with wgpu's
        let mut commands = Commands::new(device);
        let pending = self.shared.pending.lock().unwrap().take();
        let new_frame = pending.is_some();
        if let Some(pending) = pending {
            let started = Instant::now();
            let format = r.supply.supply(device, queue, &pending.frame);
            r.picture.run(
                device,
                queue,
                commands.wgpu(),
                &r.supply,
                &pending,
                format,
                self.shared.target_is_srgb,
                &r.present,
            );
            self.shared.prepare_count.fetch_add(1, Ordering::Relaxed);
            self.shared.prepare_nanos.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
        let Some(corrected) = r.picture.corrected() else { return commands.finish() };
        r.present.write(
            queue,
            PresentParams {
                target_is_srgb: u32::from(self.shared.target_is_srgb),
                hdr: u32::from(corrected.light == crate::video::light::Light::Hdr),
                headroom: f32::from_bits(self.shared.headroom.load(Ordering::Relaxed)),
                _pad: 0,
            },
        );
        // HDR frames are upscaled only by modes that take them (`Mode::takes`, as `video::plan` says)
        let size = self.rect.size() * screen_descriptor.pixels_per_point;
        let out_size = (size.x.round() as u32, size.y.round() as u32);
        let upscale = *self.shared.upscale.lock().unwrap();
        let present = r.present.for_upscaler();
        r.show_upscaled = r
            .upscaler
            .run(device, queue, &mut commands, &corrected.texture, corrected.id, new_frame, out_size, upscale, &present)
            .is_some();
        commands.finish()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let r = callback_resources.get::<Resources>().expect("GPU video resources");
        let Some(corrected) = r.picture.corrected() else { return };
        let upscaled = r.show_upscaled.then(|| r.upscaler.present()).flatten();
        r.present.draw(render_pass, upscaled.unwrap_or(&corrected.bind_group));
    }
}

/// The stages' GPU state, kept by egui between frames.
struct Resources {
    supply: FrameSupply,
    picture: PicturePass,
    upscaler: Upscaler,
    present: Present,
    /// whether the present pass reads the upscaler's result this frame
    show_upscaled: bool,
}

impl Resources {
    fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let supply = FrameSupply::new(device);
        let picture = PicturePass::new(device, &supply);
        Self {
            supply,
            picture,
            upscaler: Upscaler::default(),
            present: Present::new(device, target_format),
            show_upscaled: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::wgpu::naga;

    #[test]
    fn shaders_parse_and_validate() {
        for (name, source) in [("picture", include_str!("picture.wgsl")), ("present", include_str!("present.wgsl"))] {
            let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{name}: {e}"));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }

    #[test]
    fn params_layout_matches_the_shader() {
        // WGSL uniform: 12 x 4-byte fields, padded to 16 bytes
        assert_eq!(std::mem::size_of::<super::picture::Params>(), 48);
    }
}

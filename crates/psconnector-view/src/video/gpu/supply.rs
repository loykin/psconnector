//! Frame supply: puts a decoded frame where the picture pass reads it. The decoder's own buffers are bound
//! as textures without a copy where the system has a way (`platform::video_surface`); otherwise the pixels
//! go up into a storage buffer.

use std::sync::Arc;

use eframe::wgpu;
use psconnector::{Frame, PixelFormat};

use crate::video::commands::Commands;
use crate::video::native::NativeFrames;

/// The shader's format codes (picture.wgsl). From the buffer: 0 packed RGB, 1 BGRA, 2 BGRA from an HDR
/// stream (SDR curve applied there). From textures: 3 NV12, 4 BGRA, 5 BGRA from an HDR stream, 6 HDR10,
/// 7 HDR10 for an SDR window (mapped to SDR there).
pub(super) const HDR10: u32 = 6;
const HDR10_TO_SDR: u32 = 7;

/// What the supply hands the picture pass: where the frame is (`FrameSupply::inputs`) and in which format.
#[derive(Clone, Copy)]
pub(super) struct Supplied {
    /// picture.wgsl's format code
    pub(super) format: u32,
}

pub(super) struct FrameSupply {
    rgb: wgpu::Buffer,
    rgb_capacity: u64,
    /// bound when the frame comes from the buffer
    unused_planes: [wgpu::TextureView; 2],
    /// the frame's own planes, when it is bound without a copy
    planes: Option<[wgpu::TextureView; 2]>,
    native: Option<NativeFrames>,
    /// bumped whenever what the picture pass binds changes (it rebuilds its bind group then)
    generation: u64,
}

impl FrameSupply {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let rgb_capacity = 4;
        let native = NativeFrames::new(device);
        if native.is_some() {
            log::info!("video frames: {}", crate::video::native::KIND);
        }
        Self {
            rgb: rgb_buffer(device, rgb_capacity),
            rgb_capacity,
            unused_planes: [
                tiny_texture(device, wgpu::TextureFormat::R8Unorm),
                tiny_texture(device, wgpu::TextureFormat::Rg8Unorm),
            ],
            planes: None,
            native,
            generation: 0,
        }
    }

    /// What the picture pass binds: the pixel buffer and two planes (unused ones for a buffer frame).
    pub(super) fn inputs(&self) -> (&wgpu::Buffer, [&wgpu::TextureView; 2]) {
        let planes = match &self.planes {
            Some([a, b]) => [a, b],
            None => [&self.unused_planes[0], &self.unused_planes[1]],
        };
        (&self.rgb, planes)
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// Supplies `frame`.
    pub(super) fn supply(&mut self, gpu: &Commands, frame: &Arc<Frame>) -> Supplied {
        let (device, queue) = (gpu.device(), gpu.queue());
        let native = self.bind_native(gpu, frame);
        let format = match frame.format {
            PixelFormat::Rgb8 => 0,
            PixelFormat::Bgra8 => 1,
            PixelFormat::BgraHdr8 => 2,
            PixelFormat::Nv12 { .. } => 3,
            PixelFormat::Hdr10 => HDR10,
            PixelFormat::Hdr10ToSdr => HDR10_TO_SDR,
        };
        if native {
            let format = match format {
                1 => 4,
                2 => 5,
                f => f,
            };
            return Supplied { format };
        }
        if self.planes.take().is_some() {
            self.generation += 1;
        }
        // the decoder's own pixels go up unchanged (RGB from software decoding, BGRA from a decoder that
        // copied them out); a native frame that could not be wrapped goes up as RGB
        let (pixels, format): (&[u8], u32) =
            if frame.data.is_empty() { (frame.rgb(), 0) } else { (&frame.data, format) };
        self.write_pixels(device, queue, pixels);
        Supplied { format }
    }

    /// Binds a native frame's planes directly. False when the frame has none or they cannot be wrapped.
    fn bind_native(&mut self, gpu: &Commands, frame: &Arc<Frame>) -> bool {
        let Some(textures) = self.native.as_mut().and_then(|m| m.textures(gpu.device(), gpu.queue(), frame)) else {
            return false;
        };
        let views: Vec<wgpu::TextureView> = textures.iter().map(|t| t.create_view(&Default::default())).collect();
        let second = views.get(1).unwrap_or(&self.unused_planes[1]).clone();
        self.planes = Some([views[0].clone(), second]);
        self.generation += 1;
        true
    }

    fn write_pixels(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pixels: &[u8]) {
        let required = pixels.len() as u64;
        if required > self.rgb_capacity {
            self.rgb_capacity = required.next_power_of_two();
            self.rgb = rgb_buffer(device, self.rgb_capacity);
            self.generation += 1;
        }
        if pixels.len().is_multiple_of(4) {
            queue.write_buffer(&self.rgb, 0, pixels);
        } else {
            // WGPU writes are four-byte aligned. Stream widths are normally aligned;
            // this only handles unusual decoder sizes.
            let mut padded = pixels.to_vec();
            padded.resize(padded.len().next_multiple_of(4), 0);
            queue.write_buffer(&self.rgb, 0, &padded);
        }
    }
}

fn rgb_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("psconnector packed RGB frame"),
        size: size.max(4).next_multiple_of(4),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn tiny_texture(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("psconnector unused plane"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

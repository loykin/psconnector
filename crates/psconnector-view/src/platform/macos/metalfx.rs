//! MetalFX spatial upscaling: Apple's edge-aware scaler for a finished picture (no depth or motion needed),
//! encoded into a Metal command buffer of its own between wgpu's (wgpu does not allow raw commands in an
//! encoder it records into). SDR frames go in its perceptual mode, HDR frames (linear 16-bit float) in its
//! HDR mode. Measured on an M2 Pro (SDR): 0.4 ms of GPU time for 720p to 1080p, 1.5 ms for 1080p to 4K.
//!
//! Registered as one of the window's upscalers (`UPSCALERS`). It has no sharpness setting.

use eframe::wgpu;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject};
use objc2::{Message, msg_send};
use objc2_metal::{MTLCommandBuffer, MTLDevice, MTLPixelFormat, MTLTexture};

use crate::video::commands::Commands;
use crate::video::upscale::{Entry, Method, Size, Upscale};

pub(crate) const UPSCALERS: &[Entry] = &[Entry {
    // the id kept in the settings file
    id: "metalfx",
    label: "MetalFX",
    hint: "Apple's edge-aware scaler (MetalFX), when the window is larger than the stream.",
    sharpens: false,
    scales_hdr: true,
    available: spatial_available,
    make: |_| Box::<MetalFx>::default(),
}];

#[derive(Default)]
struct MetalFx {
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

    fn draw(&mut self, gpu: &mut Commands, _settings: &Upscale) {
        let Some(s) = &self.scaler else { return };
        if let Some(view) = self.unwritten.take() {
            clear(gpu.wgpu(), &view);
        }
        gpu.separate(|e| s.encode(e));
    }
}

#[link(name = "MetalFX", kind = "framework")]
unsafe extern "C" {}

/// MTLFXSpatialScalerColorProcessingModePerceptual: the values are sRGB-encoded.
const PERCEPTUAL: isize = 0;
/// MTLFXSpatialScalerColorProcessingModeHDR: linear light that may go above 1.0.
const HDR: isize = 2;

/// Clears `target` to black (a render pass with nothing drawn).
fn clear(encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("psconnector upscale clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

fn raw_device(device: &wgpu::Device) -> Option<Retained<ProtocolObject<dyn MTLDevice>>> {
    // SAFETY: the raw device is only retained and messaged.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }?;
    Some(hal.raw_device().clone())
}

fn raw_texture(texture: &wgpu::Texture) -> Option<Retained<ProtocolObject<dyn MTLTexture>>> {
    // SAFETY: as above.
    let hal = unsafe { texture.as_hal::<wgpu::hal::api::Metal>() }?;
    Some(hal.raw_handle().retain())
}

/// Whether this GPU has the MetalFX spatial scaler.
fn spatial_available(device: &wgpu::Device) -> bool {
    let (Some(class), Some(device)) = (AnyClass::get(c"MTLFXSpatialScalerDescriptor"), raw_device(device)) else {
        return false;
    };
    // SAFETY: documented class method taking an MTLDevice.
    let supported: Bool = unsafe { msg_send![class, supportsDevice: &*device] };
    supported.as_bool()
}

struct SpatialScaler {
    scaler: Retained<AnyObject>,
}

// SAFETY: used only from the render callbacks, one at a time (egui-wgpu holds the resources lock).
unsafe impl Send for SpatialScaler {}
unsafe impl Sync for SpatialScaler {}

impl SpatialScaler {
    /// A scaler from `frame` into `result`, or None if MetalFX cannot make one. SDR: `frame` is an 8-bit sRGB
    /// texture that can be viewed as plain RGBA8, `result` RGBA8. HDR: both are RGBA16Float in linear light.
    fn new(device: &wgpu::Device, frame: &wgpu::Texture, result: &wgpu::Texture) -> Option<Self> {
        let class = AnyClass::get(c"MTLFXSpatialScalerDescriptor")?;
        let metal = raw_device(device)?;
        let hdr = crate::video::light::Light::of(frame) == crate::video::light::Light::Hdr;
        let (color, format, mode) = if hdr {
            (raw_texture(frame)?, MTLPixelFormat::RGBA16Float.0, HDR)
        } else {
            // the sRGB-encoded values as they are: MetalFX's perceptual mode expects them so
            let view = raw_texture(frame)?.newTextureViewWithPixelFormat(MTLPixelFormat::RGBA8Unorm)?;
            (view, MTLPixelFormat::RGBA8Unorm.0, PERCEPTUAL)
        };
        let output = raw_texture(result)?;
        // SAFETY: the documented descriptor properties and factory; the textures are retained by the scaler.
        let scaler: Option<Retained<AnyObject>> = unsafe {
            let a: Allocated<AnyObject> = msg_send![class, alloc];
            let d: Retained<AnyObject> = msg_send![a, init];
            let _: () = msg_send![&*d, setInputWidth: frame.width() as usize];
            let _: () = msg_send![&*d, setInputHeight: frame.height() as usize];
            let _: () = msg_send![&*d, setOutputWidth: result.width() as usize];
            let _: () = msg_send![&*d, setOutputHeight: result.height() as usize];
            let _: () = msg_send![&*d, setColorTextureFormat: format];
            let _: () = msg_send![&*d, setOutputTextureFormat: format];
            let _: () = msg_send![&*d, setColorProcessingMode: mode];
            msg_send![&*d, newSpatialScalerWithDevice: &*metal]
        };
        let scaler = scaler?;
        // SAFETY: the scaler's documented properties.
        unsafe {
            let _: () = msg_send![&*scaler, setColorTexture: &*color];
            let _: () = msg_send![&*scaler, setOutputTexture: &*output];
            let _: () = msg_send![&*scaler, setInputContentWidth: frame.width() as usize];
            let _: () = msg_send![&*scaler, setInputContentHeight: frame.height() as usize];
        }
        Some(Self { scaler })
    }

    /// Encodes the scaling into `encoder`, which must be a fresh one used for nothing else.
    fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        // SAFETY: the encoder is used only for this raw command; wgpu ends the command buffer at finish.
        unsafe {
            encoder.as_hal_mut::<wgpu::hal::api::Metal, _, _>(|e| {
                let Some(cb) = e.and_then(|e| e.raw_command_buffer()) else {
                    log::warn!("MetalFX: no Metal command buffer");
                    return;
                };
                let cb: &ProtocolObject<dyn MTLCommandBuffer> = cb;
                let _: () = msg_send![&*self.scaler, encodeToCommandBuffer: cb];
            });
        }
    }
}

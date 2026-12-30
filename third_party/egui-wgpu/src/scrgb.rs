//! `PsConnector` patch: an HDR window where the system takes only linear values (Windows' scRGB, 1.0 = 80 nits).
//!
//! egui blends sRGB-encoded values, so it draws into a texture of its own as it would into macOS's extended sRGB
//! surface, and a last pass writes that to the surface as light, with SDR white as bright as the display shows it.

use core::sync::atomic::{AtomicU32, Ordering};
use web_time::{Duration, Instant};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// How long the display's brightness is taken as unchanged (its setting can be moved at any time)
const ASK_AGAIN: Duration = Duration::from_secs(1);

/// scRGB's 1.0
const UNIT_NITS: f32 = 80.0;

/// The headroom of the main window's display (f32 bits; 0: not known)
static HEADROOM: AtomicU32 = AtomicU32::new(0);

/// How many times SDR white the main window's display shows now. `None` where the window is not drawn this way.
pub fn display_headroom() -> Option<f32> {
    match HEADROOM.load(Ordering::Relaxed) {
        0 => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// SDR white in scRGB, and how many times brighter the display gets.
fn levels(info: &wgpu::DisplayHdrInfo) -> (f32, f32) {
    let on = info.coarse.and_then(|c| c.high_dynamic_range) == Some(true);
    let Some(light) = info.luminance.filter(|_| on) else {
        // the system shows 1.0 as SDR white and nothing above it
        return (1.0, 1.0);
    };
    let white = light.sdr_white_nits.filter(|w| *w > 0.0).unwrap_or(UNIT_NITS);
    (white / UNIT_NITS, (light.max_nits.unwrap_or(0.0) / white).max(1.0))
}

pub(crate) struct ScRgb {
    pipeline: wgpu::RenderPipeline,
    white: wgpu::Buffer,
    drawn: Option<wgpu::Texture>,
    asked: Option<Instant>,
}

impl ScRgb {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("scrgb.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scrgb"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(FORMAT.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let white = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scrgb white"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            white,
            drawn: None,
            asked: None,
        }
    }

    /// Follows the display the window is on and its brightness setting. `main`: it is the main window.
    pub(crate) fn follow_display(
        &mut self,
        surface: &wgpu::Surface<'_>,
        adapter: &wgpu::Adapter,
        queue: &wgpu::Queue,
        main: bool,
    ) {
        if self.asked.is_some_and(|at| at.elapsed() < ASK_AGAIN) {
            return;
        }
        self.asked = Some(Instant::now());
        let (white, headroom) = levels(&surface.display_hdr_info(adapter));
        self.set_white(queue, white);
        if main {
            HEADROOM.store(headroom.to_bits(), Ordering::Relaxed);
        }
    }

    fn set_white(&self, queue: &wgpu::Queue, white: f32) {
        queue.write_buffer(&self.white, 0, bytemuck::cast_slice(&[white, 0.0, 0.0, 0.0]));
    }

    /// The texture to draw a window of this size into.
    pub(crate) fn target(&mut self, device: &wgpu::Device, size: wgpu::Extent3d) -> wgpu::Texture {
        let old = self.drawn.take().filter(|t| t.size() == size);
        let texture = old.unwrap_or_else(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("scrgb drawn"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        });
        self.drawn = Some(texture.clone());
        texture
    }

    /// Writes what was drawn to the surface.
    pub(crate) fn present(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        drawn: &wgpu::Texture,
        surface: &wgpu::Texture,
    ) {
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scrgb"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &drawn.create_view(&Default::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.white.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scrgb"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &surface.create_view(&Default::default()),
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(on: bool, max: f32, white: Option<f32>) -> wgpu::DisplayHdrInfo {
        wgpu::DisplayHdrInfo {
            luminance: Some(wgpu::DisplayLuminance {
                max_nits: Some(max),
                sdr_white_nits: white,
                ..Default::default()
            }),
            coarse: Some(wgpu::DisplayCoarseRange {
                high_dynamic_range: Some(on),
                gamut: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn white_follows_the_brightness_setting_only_with_hdr_on() {
        assert_eq!(levels(&display(true, 600.0, Some(200.0))), (2.5, 3.0));
        assert_eq!(levels(&display(true, 600.0, None)), (1.0, 7.5));
        // SDR white set brighter than the display says it gets
        assert_eq!(levels(&display(true, 300.0, Some(400.0))), (5.0, 1.0));
        assert_eq!(levels(&display(false, 600.0, Some(200.0))), (1.0, 1.0));
        assert_eq!(levels(&wgpu::DisplayHdrInfo::default()), (1.0, 1.0));
    }
}

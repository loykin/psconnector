//! The picture pass: turns the supplied frame (any format) into the frame texture at the stream's size,
//! with the picture adjustment applied: 8-bit sRGB for SDR, linear 16-bit float for HDR10 (picture.wgsl).

use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;

use super::Pending;
use super::present::Present;
use super::supply::{self, FrameSupply};

/// Adjusted frame: 8-bit sRGB so the window's scaling filter blends in linear light. The upscalers read
/// it through a plain view, as sRGB-encoded values.
const CORRECTED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// HDR frames: linear light, 1.0 = SDR white, above it for highlights.
const CORRECTED_HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Params {
    width: u32,
    height: u32,
    target_is_srgb: u32,
    /// From the buffer: 0 = packed RGB, 1 = BGRA, 2 = BGRA from an HDR stream (SDR curve applied here).
    /// From textures (zero-copy): 3 = NV12, 4 = BGRA, 5 = BGRA from an HDR stream.
    format: u32,
    red: i32,
    blue: i32,
    /// NV12 only: sample range and matrix for YUV→RGB
    full_range: u32,
    bt709: u32,
    /// 1 = smooth compression blocks in dark areas before the adjustment (it lifts them into view)
    deband: u32,
    _pad: [u32; 3],
}

/// The frame texture the picture pass made, and how to present it.
pub(super) struct Corrected {
    pub(super) hdr: bool,
    pub(super) texture: wgpu::Texture,
    /// counts frame textures made, so the upscaler knows a new one
    pub(super) id: u64,
    view: wgpu::TextureView,
    pub(super) bind_group: wgpu::BindGroup,
    size: (u32, u32),
}

pub(super) struct PicturePass {
    pipeline: wgpu::RenderPipeline,
    /// the same pass writing an HDR frame texture
    pipeline_hdr: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    lut: wgpu::Buffer,
    params: wgpu::Buffer,
    hdr_curve: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// the supply's generation the bind group was made for
    bound: u64,
    picture_version: Option<u64>,
    corrected: Option<Corrected>,
    corrected_made: u64,
}

impl PicturePass {
    pub(super) fn new(device: &wgpu::Device, supply: &FrameSupply) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("psconnector video picture shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("picture.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("psconnector video bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                plane_entry(4),
                plane_entry(5),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("psconnector video pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make_pipeline = |format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("psconnector video pipeline"),
                layout: Some(&pipeline_layout),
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
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let (pipeline, pipeline_hdr) = (make_pipeline(CORRECTED_FORMAT), make_pipeline(CORRECTED_HDR_FORMAT));
        let lut = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("psconnector video LUT"),
            size: (256 * std::mem::size_of::<[i32; 4]>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("psconnector video params"),
            contents: bytemuck::bytes_of(&Params::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let curve: Vec<u32> = psconnector::hdr_sdr_curve().iter().map(|&v| u32::from(v)).collect();
        let hdr_curve = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("psconnector HDR to SDR curve"),
            contents: bytemuck::cast_slice(&curve),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let bind_group = bind_group(device, &layout, supply, &lut, &params, &hdr_curve);
        Self {
            pipeline,
            pipeline_hdr,
            layout,
            lut,
            params,
            hdr_curve,
            bind_group,
            bound: supply.generation(),
            picture_version: None,
            corrected: None,
            corrected_made: 0,
        }
    }

    pub(super) fn corrected(&self) -> Option<&Corrected> {
        self.corrected.as_ref()
    }

    /// Runs the pass for a newly supplied frame (`format`: its code from the supply).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        supply: &FrameSupply,
        pending: &Pending,
        format: u32,
        target_is_srgb: bool,
        present: &Present,
    ) {
        if self.bound != supply.generation() {
            self.bind_group = bind_group(device, &self.layout, supply, &self.lut, &self.params, &self.hdr_curve);
            self.bound = supply.generation();
        }
        if self.picture_version != Some(pending.picture_version) {
            queue.write_buffer(&self.lut, 0, bytemuck::cast_slice(&pending.table));
            self.picture_version = Some(pending.picture_version);
        }
        let frame = &pending.frame;
        let (full_range, bt709) = match frame.format {
            psconnector::PixelFormat::Nv12 { full_range, bt709 } => (full_range, bt709),
            _ => (false, false),
        };
        let params = Params {
            width: frame.width as u32,
            height: frame.height as u32,
            target_is_srgb: u32::from(target_is_srgb),
            format,
            red: pending.multipliers[0],
            blue: pending.multipliers[1],
            full_range: u32::from(full_range),
            bt709: u32::from(bt709),
            deband: u32::from(lifts_shadows(&pending.table)),
            _pad: [0; 3],
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        self.correct(device, encoder, frame.width as u32, frame.height as u32, format == supply::HDR10, present);
    }

    /// Runs the first pass into the frame texture (made or resized to the stream's size).
    fn correct(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        width: u32,
        height: u32,
        hdr: bool,
        present: &Present,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        if self.corrected.as_ref().is_none_or(|c| c.size != (width, height) || c.hdr != hdr) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("psconnector corrected frame"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: if hdr { CORRECTED_HDR_FORMAT } else { CORRECTED_FORMAT },
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                // the upscalers read SDR frames as sRGB-encoded values
                view_formats: if hdr { &[] } else { &[wgpu::TextureFormat::Rgba8Unorm] },
            });
            let view = texture.create_view(&Default::default());
            let bind_group = present.bind_group(device, &view);
            self.corrected_made += 1;
            self.corrected =
                Some(Corrected { hdr, texture, id: self.corrected_made, view, bind_group, size: (width, height) });
        }
        let corrected = self.corrected.as_ref().expect("frame texture");
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("psconnector picture pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &corrected.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(if hdr { &self.pipeline_hdr } else { &self.pipeline });
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    supply: &FrameSupply,
    lut: &wgpu::Buffer,
    params: &wgpu::Buffer,
    hdr_curve: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let (rgb, planes) = supply.inputs();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("psconnector video bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: rgb.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: lut.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: params.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: hdr_curve.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(planes[0]) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(planes[1]) },
        ],
    })
}

/// Whether the adjustment brightens dark tones noticeably (then compression blocks there become visible).
fn lifts_shadows(table: &[[i32; 4]; 256]) -> bool {
    // [2] is the target luminance for each input luminance
    table[24][2] * 4 >= 24 * 5
}

/// A decoded plane read by the shader with textureLoad (zero-copy frames).
fn plane_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

//! Scaling the corrected frame to the window with more than the bilinear filter of the present pass.
//!
//! [`Upscaler`] is what the renderer uses: it owns the result texture and the present pass's bind group
//! for it, and decides when to draw (a new frame, a new window or frame size, other settings). The ways of
//! scaling are registered [`Entry`]s: FSR here, and what the system has (`platform::gpu_upscale`: MetalFX
//! on macOS). A new way is a [`Method`] and an `Entry` in one of those lists; the settings panel, the
//! saved setting and `video::plan` take it from there. Like the picture adjustment, this changes only what
//! is shown.

mod fsr;

use eframe::wgpu;
use serde_json::Value;

use psconnector_protocol::settings;

use crate::video::commands::Commands;
use crate::video::light::Light;

/// A registered way of scaling to the window.
pub(crate) struct Entry {
    /// Kept in the settings file
    pub(crate) id: &'static str,
    /// In the settings panel
    pub(crate) label: &'static str,
    /// What it does, under the choice
    pub(crate) hint: &'static str,
    /// Whether it has a sharpness setting
    pub(crate) sharpens: bool,
    /// Whether it scales HDR frames (linear light) too; every way takes SDR
    pub(crate) scales_hdr: bool,
    /// Whether it can run on this GPU
    pub(crate) available: fn(&wgpu::Device) -> bool,
    pub(crate) make: fn(&wgpu::Device) -> Box<dyn Method>,
}

/// The ways every system has; the system's own come after them.
const COMMON: &[Entry] = &[fsr::ENTRY];

fn entries() -> impl Iterator<Item = &'static Entry> {
    COMMON.iter().chain(crate::platform::gpu_upscale::UPSCALERS)
}

/// A way to scale, or `OFF`: the present pass's bilinear filter.
#[derive(Clone, Copy, Default)]
pub(crate) struct Mode(Option<&'static Entry>);

impl PartialEq for Mode {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for Mode {}

impl std::fmt::Debug for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

impl Mode {
    pub(crate) const OFF: Self = Self(None);

    /// Every registered way, whether this GPU has it or not.
    pub(crate) fn registered() -> impl Iterator<Item = Self> {
        entries().map(|e| Self(Some(e)))
    }

    /// `OFF` and the ways this GPU can run, in the settings panel's order.
    pub(crate) fn available(device: &wgpu::Device) -> Vec<Self> {
        std::iter::once(Self::OFF)
            .chain(Self::registered().filter(|m| m.0.is_some_and(|e| (e.available)(device))))
            .collect()
    }

    pub(crate) fn id(self) -> &'static str {
        self.0.map_or("off", |e| e.id)
    }

    pub(crate) fn label(self) -> &'static str {
        self.0.map_or("Bilinear", |e| e.label)
    }

    pub(crate) fn hint(self) -> &'static str {
        self.0.map_or("Plain scaling to the window.", |e| e.hint)
    }

    pub(crate) fn sharpens(self) -> bool {
        self.0.is_some_and(|e| e.sharpens)
    }

    pub(crate) fn parse(id: &str) -> Option<Self> {
        std::iter::once(Self::OFF).chain(Self::registered()).find(|m| m.id() == id)
    }

    /// Whether this mode scales frames of this light. All take SDR; HDR10 (linear light) only the modes
    /// that keep it, the others leave it to the present pass. `video::plan` asks this for the renderer.
    pub(crate) fn takes(self, light: Light) -> bool {
        match (self.0, light) {
            (None, _) | (_, Light::Sdr) => true,
            (Some(e), Light::Hdr) => e.scales_hdr,
        }
    }

    /// The method that makes this mode's result (none for `OFF`).
    fn method(self, device: &wgpu::Device) -> Option<Box<dyn Method>> {
        self.0.map(|e| (e.make)(device))
    }
}

/// What the window uses; one setting for every game, kept between runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Upscale {
    pub mode: Mode,
    /// Sharpening, 0 (none) to 1 (strongest), for methods that sharpen
    pub sharpness: f32,
    /// AI upscaling of the decoded frame before everything else (720p to 1080p where the system has it:
    /// `psconnector::set_super_resolution`); the method above then scales that to the window
    pub ai: bool,
}

impl Default for Upscale {
    fn default() -> Self {
        Self { mode: Mode::OFF, sharpness: 0.8, ai: false }
    }
}

const KEY: &str = "upscale";

impl Upscale {
    pub(crate) fn saved() -> Self {
        let Some(v) = settings::get(KEY) else { return Self::default() };
        let d = Self::default();
        Self {
            mode: v.get("mode").and_then(Value::as_str).and_then(Mode::parse).unwrap_or(d.mode),
            sharpness: v.get("sharpness").and_then(Value::as_f64).map_or(d.sharpness, |s| s.clamp(0.0, 1.0) as f32),
            ai: v.get("ai").and_then(Value::as_bool).unwrap_or(d.ai),
        }
    }

    pub(crate) fn save(self) {
        settings::set(KEY, serde_json::json!({ "mode": self.mode.id(), "sharpness": self.sharpness, "ai": self.ai }));
    }
}

pub(crate) type Size = (u32, u32);

/// One way of making the upscaled picture.
pub(crate) trait Method: Send + Sync {
    /// Whether this method has anything to do for a stream of `input` pixels in a `window` (if not, the
    /// frame is shown as it is).
    fn wanted(&self, _input: Size, _window: Size) -> bool {
        true
    }

    /// Size of the result for a stream of `input` pixels shown in `window` pixels. The present pass scales
    /// the result to the window, so it need not be the window's size.
    fn result_size(&self, input: Size, window: Size) -> Size;

    /// Sets up for a frame texture or sizes that changed. `frame` reads the corrected frame as sRGB-encoded
    /// values; `result` (RESULT_FORMAT, `result_size`) is where `draw` writes, also sRGB-encoded. For a mode
    /// that takes HDR, an HDR frame and its result are `Light::Hdr` textures instead (linear light).
    fn bind(&mut self, device: &wgpu::Device, frame: &wgpu::TextureView, input: Size, result: &wgpu::TextureView);

    /// Draws the result for the current frame with these settings.
    fn draw(&mut self, gpu: &mut Commands, settings: &Upscale);
}

/// The result texture's format: 8-bit sRGB-encoded values written as they are; the present pass reads them
/// through an sRGB view, so its filter blends in linear light as for the frame texture.
const RESULT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const RESULT_SRGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// HDR frames and their results: the frame texture's HDR format (linear light, 1.0 = SDR white).
const HDR_FORMAT: wgpu::TextureFormat = Light::Hdr.format();

/// What the present pass needs to read a result.
pub(crate) struct Present<'a> {
    pub layout: &'a wgpu::BindGroupLayout,
    pub params: &'a wgpu::Buffer,
    pub sampler: &'a wgpu::Sampler,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    frame: u64,
    hdr: bool,
    input: Size,
    window: Size,
    mode: Mode,
}

/// The result of the mode in use.
struct Current {
    key: Key,
    /// settings of the last draw (None: not drawn yet)
    drawn: Option<Upscale>,
    present: wgpu::BindGroup,
    /// read back only by the image test; the bind groups keep it alive
    #[cfg_attr(not(test), allow(dead_code))]
    result: wgpu::Texture,
}

/// What the renderer asks of the upscaler for a frame.
#[derive(Clone, Copy)]
pub(crate) struct Request {
    /// The frame's content changed since the last call
    pub(crate) new_frame: bool,
    /// The size to fill in pixels: the window's, or what its screen can show of it
    pub(crate) window: Size,
    /// The setting, with the mode `video::plan` picked for this stream
    pub(crate) settings: Upscale,
}

#[derive(Default)]
pub(crate) struct Upscaler {
    /// methods made so far, kept so switching back does not build their pipelines again
    methods: Vec<(Mode, Box<dyn Method>)>,
    current: Option<Current>,
}

impl Upscaler {
    /// Upscales `frame` (the corrected frame texture; `frame_id` changes whenever it is another texture) as
    /// `request` says. Returns the present bind group of the result, or None to show the frame as it is.
    pub(crate) fn run(
        &mut self,
        gpu: &mut Commands,
        frame: &wgpu::Texture,
        frame_id: u64,
        request: Request,
        present: &Present,
    ) -> Option<&wgpu::BindGroup> {
        let Request { new_frame, window, settings } = request;
        let device = gpu.device();
        let input = (frame.width(), frame.height());
        let light = Light::of(frame);
        let hdr = light == Light::Hdr;
        if settings.mode == Mode::OFF || window.0 == 0 || window.1 == 0 || !settings.mode.takes(light) {
            self.current = None;
            return None;
        }
        if !self.methods.iter().any(|(m, _)| *m == settings.mode) {
            let method = settings.mode.method(device).expect("a method for every mode but Off");
            self.methods.push((settings.mode, method));
        }
        let method = &mut self.methods.iter_mut().find(|(m, _)| *m == settings.mode).expect("made above").1;
        if !method.wanted(input, window) {
            self.current = None;
            return None;
        }
        let key = Key { frame: frame_id, hdr, input, window, mode: settings.mode };
        if self.current.as_ref().is_none_or(|c| c.key != key) {
            let size = method.result_size(input, window);
            if self.current.as_ref().is_none_or(|c| {
                (c.key.input, c.key.window, c.key.mode, c.key.hdr) != (input, window, settings.mode, hdr)
            }) {
                log::info!(
                    "upscaling {}x{} to {}x{} with {:?} ({})",
                    input.0,
                    input.1,
                    size.0,
                    size.1,
                    settings.mode,
                    if hdr { "HDR" } else { "SDR" }
                );
            }
            let (result, frame_view, present_view) = if hdr {
                let result = hdr_texture(device, "psconnector upscaled HDR frame", size);
                let present_view = view(&result, None);
                (result, view(frame, None), present_view)
            } else {
                let result = texture(device, "psconnector upscaled frame", size);
                let present_view = view(&result, Some(RESULT_SRGB));
                (result, view(frame, Some(RESULT_FORMAT)), present_view)
            };
            method.bind(device, &frame_view, input, &view(&result, None));
            let present = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("psconnector upscaled present bind group"),
                layout: present.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&present_view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(present.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: present.params.as_entire_binding() },
                ],
            });
            self.current = Some(Current { key, drawn: None, present, result });
        }
        let current = self.current.as_mut().expect("set above");
        // a still frame is drawn again only for other settings
        if new_frame || current.drawn != Some(settings) {
            method.draw(gpu, &settings);
            current.drawn = Some(settings);
        }
        Some(&current.present)
    }

    /// The present bind group of the last result.
    pub(crate) fn present(&self) -> Option<&wgpu::BindGroup> {
        self.current.as_ref().map(|c| &c.present)
    }
}

// Helpers for methods.

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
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

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// A full-screen-triangle pipeline (`vs_main` in the module) writing one RESULT_FORMAT target.
fn pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    entry: &str,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: RESULT_FORMAT,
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
}

/// An intermediate or result texture (RESULT_FORMAT, readable through an sRGB view).
fn texture(device: &wgpu::Device, label: &str, (w, h): Size) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: RESULT_FORMAT,
        // COPY_SRC: the image test reads results back
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[RESULT_SRGB],
    })
}

/// A result texture for HDR frames (HDR_FORMAT), for modes that take them.
fn hdr_texture(device: &wgpu::Device, label: &str, (w, h): Size) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn view(t: &wgpu::Texture, format: Option<wgpu::TextureFormat>) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor { format, ..Default::default() })
}

/// Draws `pipeline` over all of `target`.
fn draw_pass(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    target: &wgpu::TextureView,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("psconnector upscale pass"),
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
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::wgpu::util::DeviceExt;

    /// Every mode but Off this GPU has: what the GPU tests run.
    fn modes(device: &wgpu::Device) -> Vec<Mode> {
        Mode::available(device).into_iter().filter(|m| *m != Mode::OFF).collect()
    }

    /// Runs the upscaler for a new frame.
    fn run<'a>(
        up: &'a mut Upscaler,
        gpu: &Gpu,
        commands: &mut Commands,
        (frame, id): (&wgpu::Texture, u64),
        window: Size,
        settings: Upscale,
    ) -> Option<&'a wgpu::BindGroup> {
        up.run(commands, frame, id, Request { new_frame: true, window, settings }, &gpu.present())
    }

    #[test]
    fn every_mode_takes_sdr_and_fsr_leaves_hdr() {
        assert!(Mode::registered().all(|m| m.takes(Light::Sdr)) && Mode::OFF.takes(Light::Hdr));
        assert!(!Mode::parse("fsr").expect("FSR").takes(Light::Hdr));
    }

    #[test]
    fn modes_round_trip_by_id() {
        for m in std::iter::once(Mode::OFF).chain(Mode::registered()) {
            assert_eq!(Mode::parse(m.id()), Some(m));
        }
        assert_eq!(Mode::parse("fsrcnnx"), None);
        let ids: Vec<&str> = Mode::registered().map(Mode::id).collect();
        assert!(ids.iter().all(|id| ids.iter().filter(|x| *x == id).count() == 1), "ids are unique: {ids:?}");
    }

    struct Gpu {
        device: wgpu::Device,
        queue: wgpu::Queue,
        layout: wgpu::BindGroupLayout,
        params: wgpu::Buffer,
        sampler: wgpu::Sampler,
    }

    impl Gpu {
        fn new() -> Self {
            // WGPU_BACKEND and WGPU_ADAPTER_NAME choose the adapter: CI on Windows has no GPU and runs these
            // tests on D3D12's software renderer (WARP)
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
            let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(&instance, None))
                .expect("adapter");
            let info = adapter.get_info();
            println!("adapter: {} ({:?}, {:?})", info.name, info.backend, info.device_type);
            let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("device");
            // the present pass's layout (gpu.rs)
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    uniform_entry(2),
                ],
            });
            let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: &[0; 16],
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let sampler = device.create_sampler(&Default::default());
            Self { device, queue, layout, params, sampler }
        }

        fn present(&self) -> Present<'_> {
            Present { layout: &self.layout, params: &self.params, sampler: &self.sampler }
        }

        /// An HDR frame texture as the picture pass makes it.
        fn frame_hdr(&self, (w, h): Size) -> wgpu::Texture {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        }

        /// A frame texture as gpu.rs makes it.
        fn frame(&self, (w, h): Size) -> wgpu::Texture {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: RESULT_SRGB,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[RESULT_FORMAT],
            })
        }
    }

    /// Every mode at every window size, against wgpu's validation (which ends the program on an error): a
    /// window smaller than, as large as, and larger than the stream.
    /// cargo test -p psconnector-view upscale_every_window -- --ignored
    #[test]
    #[ignore]
    fn upscale_every_window() {
        let gpu = Gpu::new();
        let mut up = Upscaler::default();
        for (id, frame) in [(1, gpu.frame((1920, 1080))), (2, gpu.frame_hdr((1920, 1080)))] {
            for mode in modes(&gpu.device) {
                for window in [(1280, 720), (1920, 1080), (1920, 1200), (2560, 1440)] {
                    let mut commands = Commands::new(&gpu.device, &gpu.queue);
                    let settings = Upscale { mode, sharpness: 0.8, ai: false };
                    let r = run(&mut up, &gpu, &mut commands, (&frame, id), window, settings);
                    if !mode.takes(Light::of(&frame)) {
                        assert!(r.is_none(), "{mode:?} leaves HDR frames to the present pass");
                    }
                    gpu.queue.submit(commands.finish());
                    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                }
            }
        }
    }

    /// MetalFX scales HDR light as light: a frame twice as bright as SDR white comes out so, not clipped
    /// to 1.0 or black. cargo test -p psconnector-view metalfx_keeps_hdr_light -- --ignored
    #[test]
    #[ignore]
    fn metalfx_keeps_hdr_light() {
        let gpu = Gpu::new();
        // the system's upscaler that keeps HDR light (MetalFX on macOS)
        let Some(mode) = modes(&gpu.device).into_iter().find(|m| m.takes(Light::Hdr)) else {
            eprintln!("no upscaler for HDR here; skipped");
            return;
        };
        let (w, h) = (640u32, 360u32);
        let frame = gpu.frame_hdr((w, h));
        // RGBA16Float: 2.0 (0x4000) in every colour, alpha 1.0 (0x3C00)
        let texel: [u16; 4] = [0x4000, 0x4000, 0x4000, 0x3C00];
        let data: Vec<u8> = (0..w * h).flat_map(|_| texel).flat_map(u16::to_le_bytes).collect();
        gpu.queue.write_texture(
            frame.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: None },
            frame.size(),
        );
        let mut up = Upscaler::default();
        let window = (1280, 720);
        let settings = Upscale { mode, sharpness: 0.8, ai: false };
        let mut commands = Commands::new(&gpu.device, &gpu.queue);
        run(&mut up, &gpu, &mut commands, (&frame, 1), window, settings).expect("HDR frames are scaled");
        gpu.queue.submit(commands.finish());
        let result = &up.current.as_ref().expect("a result").result;
        assert_eq!(result.format(), HDR_FORMAT);
        let row = window.0 * 8;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * window.1),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            result.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
            },
            result.size(),
        );
        gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = buffer.slice(..).get_mapped_range().expect("mapped");
        let at = |x: u32, y: u32, c: u32| {
            let i = (y * row + x * 8 + c * 2) as usize;
            half_to_f32(u16::from_le_bytes([bytes[i], bytes[i + 1]]))
        };
        let centre = [at(640, 360, 0), at(640, 360, 1), at(640, 360, 2)];
        assert!(centre.iter().all(|v| (*v - 2.0).abs() < 0.1), "centre {centre:?}, expected 2.0");
    }

    /// An IEEE half as f32 (normal numbers and zero are enough here).
    fn half_to_f32(h: u16) -> f32 {
        let exp = i32::from((h >> 10) & 0x1f);
        let mant = f32::from(h & 0x3ff) / 1024.0;
        let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
        if exp == 0 { sign * mant * 2f32.powi(-14) } else { sign * (1.0 + mant) * 2f32.powi(exp - 15) }
    }

    /// GPU time per frame on this machine: cargo test --release -p psconnector-view upscale_gpu_time -- --ignored --nocapture
    #[test]
    #[ignore]
    fn upscale_gpu_time() {
        let gpu = Gpu::new();
        let mut up = Upscaler::default();
        let frames = [("SDR", gpu.frame((1920, 1080))), ("HDR", gpu.frame_hdr((1920, 1080)))];
        for (kind, frame) in &frames {
            for mode in modes(&gpu.device) {
                if !mode.takes(Light::of(frame)) {
                    continue;
                }
                for window in [(2560, 1440), (3840, 2160), (5120, 2880)] {
                    let settings = Upscale { mode, sharpness: 0.8, ai: false };
                    // many frames per submit, so the wait for the GPU is not counted with each frame
                    let batch = |up: &mut Upscaler, frames: usize| {
                        let mut commands = Commands::new(&gpu.device, &gpu.queue);
                        for _ in 0..frames {
                            run(up, &gpu, &mut commands, (frame, 1), window, settings).expect("upscaled");
                        }
                        gpu.queue.submit(commands.finish());
                        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                    };
                    batch(&mut up, 10);
                    let (n, per) = (5, 40);
                    let t = std::time::Instant::now();
                    for _ in 0..n {
                        batch(&mut up, per);
                    }
                    let ms = t.elapsed().as_secs_f64() * 1000.0 / (n * per) as f64;
                    println!("{kind} {mode:?} 1920x1080 -> {}x{}: {ms:.2} ms per frame", window.0, window.1);
                }
            }
        }
    }

    /// Writes 2x crops of an image (UPSCALE_IMAGE, 1920x1080 RGB PNG) as bilinear and every mode into
    /// UPSCALE_OUT: cargo test --release -p psconnector-view upscale_image -- --ignored
    #[test]
    #[ignore]
    fn upscale_image() {
        let path = std::env::var("UPSCALE_IMAGE").expect("UPSCALE_IMAGE");
        let out_dir = std::path::PathBuf::from(std::env::var("UPSCALE_OUT").expect("UPSCALE_OUT"));
        let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let (w, h) = (info.width, info.height);
        assert_eq!(info.color_type, png::ColorType::Rgb);
        let rgba: Vec<u8> = buf[..info.buffer_size()].chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect();

        let gpu = Gpu::new();
        let frame = gpu.frame((w, h));
        gpu.queue.write_texture(
            frame.as_image_copy(),
            &rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
            frame.size(),
        );
        let window = (w * 2, h * 2);
        // crops in source pixels: (x, y, w, h)
        let crops = [("text", 90, 600, 480, 140), ("art", 1240, 600, 400, 240), ("tiles", 340, 110, 480, 140)];
        let save = |name: &str, width: u32, height: u32, pixels: &[u8]| {
            let file = std::fs::File::create(out_dir.join(name)).unwrap();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, height);
            enc.set_color(png::ColorType::Rgb);
            enc.write_header().unwrap().write_image_data(pixels).unwrap();
        };
        let crop = |img: &dyn Fn(u32, u32) -> [u8; 3], name: &str| {
            for (label, x, y, cw, ch) in crops {
                let mut px = Vec::new();
                for yy in 0..ch * 2 {
                    for xx in 0..cw * 2 {
                        px.extend(img(x * 2 + xx, y * 2 + yy));
                    }
                }
                save(&format!("{label}-{name}.png"), cw * 2, ch * 2, &px);
            }
        };
        // bilinear in linear light, as the present pass does
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let enc = |v: f32| {
            let v = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            (v * 255.0).round().clamp(0.0, 255.0) as u8
        };
        let src = |x: i64, y: i64, c: usize| {
            let (x, y) = (x.clamp(0, w as i64 - 1) as u32, y.clamp(0, h as i64 - 1) as u32);
            lin(rgba[((y * w + x) * 4) as usize + c])
        };
        let bilinear = |x: u32, y: u32| {
            let fx = (x as f32 + 0.5) / 2.0 - 0.5;
            let fy = (y as f32 + 0.5) / 2.0 - 0.5;
            let (x0, y0) = (fx.floor() as i64, fy.floor() as i64);
            let (ax, ay) = (fx - fx.floor(), fy - fy.floor());
            std::array::from_fn(|c| {
                let top = src(x0, y0, c) * (1.0 - ax) + src(x0 + 1, y0, c) * ax;
                let bottom = src(x0, y0 + 1, c) * (1.0 - ax) + src(x0 + 1, y0 + 1, c) * ax;
                enc(top * (1.0 - ay) + bottom * ay)
            })
        };
        crop(&bilinear, "bilinear");
        let mut up = Upscaler::default();
        for mode in modes(&gpu.device) {
            for sharpness in [0.0, 0.8] {
                let mut commands = Commands::new(&gpu.device, &gpu.queue);
                let settings = Upscale { mode, sharpness, ai: false };
                run(&mut up, &gpu, &mut commands, (&frame, 1), window, settings).expect("upscaled");
                let result = &up.current.as_ref().expect("result").result;
                assert_eq!((result.width(), result.height()), window, "{mode:?} result size");
                let row = (window.0 * 4).next_multiple_of(256);
                let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: u64::from(row * window.1),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                commands.wgpu().copy_texture_to_buffer(
                    result.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(row),
                            rows_per_image: None,
                        },
                    },
                    result.size(),
                );
                gpu.queue.submit(commands.finish());
                buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
                gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                let data = buffer.slice(..).get_mapped_range().unwrap().to_vec();
                let at = |x: u32, y: u32| {
                    let i = (y * row + x * 4) as usize;
                    [data[i], data[i + 1], data[i + 2]]
                };
                crop(&at, &format!("{}-sharpness{sharpness}", mode.id()));
            }
        }
    }
}

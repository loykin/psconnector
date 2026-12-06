//! AMD FidelityFX Super Resolution 1: EASU scales the frame to the window by edge direction, RCAS sharpens
//! the result (fsr.wgsl). A window no larger than the stream gets only the sharpening, at the stream's size.

use eframe::wgpu;
use eframe::wgpu::util::DeviceExt;

use super::{Entry, Method, Size, Upscale};
use crate::video::commands::Commands;

pub(super) const ENTRY: Entry = Entry {
    id: "fsr",
    label: "FSR",
    hint: "Edge-aware scaling and sharpening (AMD FSR 1), when the window is larger than the stream.",
    sharpens: true,
    // its shader works on sRGB-encoded values
    scales_hdr: false,
    available: |_| true,
    make: |device| Box::new(Fsr::new(device)),
};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    in_size: [f32; 2],
    out_size: [f32; 2],
    /// .x: RCAS's sharpening factor
    amount: [f32; 4],
}

struct Bound {
    input: Size,
    output: Size,
    /// EASU's bind group and target, when the window is larger than the stream
    easu: Option<(wgpu::BindGroup, wgpu::TextureView, wgpu::Texture)>,
    rcas: wgpu::BindGroup,
    result: wgpu::TextureView,
}

pub(super) struct Fsr {
    layout: wgpu::BindGroupLayout,
    easu: wgpu::RenderPipeline,
    rcas: wgpu::RenderPipeline,
    easu_params: wgpu::Buffer,
    rcas_params: wgpu::Buffer,
    bound: Option<Bound>,
}

impl Fsr {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("psconnector FSR shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("fsr.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("psconnector FSR layout"),
            entries: &[super::texture_entry(0), super::uniform_entry(1)],
        });
        let params = |label| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::bytes_of(&Params { in_size: [1.0; 2], out_size: [1.0; 2], amount: [0.0; 4] }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            })
        };
        Self {
            easu: super::pipeline(device, "psconnector FSR EASU", &module, &layout, "easu"),
            rcas: super::pipeline(device, "psconnector FSR RCAS", &module, &layout, "rcas"),
            layout,
            easu_params: params("psconnector EASU params"),
            rcas_params: params("psconnector RCAS params"),
            bound: None,
        }
    }

    fn bind_group(&self, device: &wgpu::Device, input: &wgpu::TextureView, params: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("psconnector FSR bind group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(input) },
                wgpu::BindGroupEntry { binding: 1, resource: params.as_entire_binding() },
            ],
        })
    }
}

/// RCAS's factor: AMD's sharpness is in stops below the strongest (0 = strongest, 2 = a quarter of it);
/// the setting's 1 is the strongest and 0 turns it off.
fn rcas_amount(sharpness: f32) -> f32 {
    if sharpness <= 0.0 { 0.0 } else { (-(1.0 - sharpness) * 2.0).exp2() }
}

/// Up to the window; a window no larger than the stream gets only the sharpening, at the stream's size.
fn result_size(input: Size, window: Size) -> Size {
    if window.0 > input.0 || window.1 > input.1 { window } else { input }
}

impl Method for Fsr {
    fn result_size(&self, input: Size, window: Size) -> Size {
        result_size(input, window)
    }

    fn bind(&mut self, device: &wgpu::Device, frame: &wgpu::TextureView, input: Size, result: &wgpu::TextureView) {
        let output = (result.texture().width(), result.texture().height());
        let easu = (output != input).then(|| {
            let scaled = super::texture(device, "psconnector EASU result", output);
            let target = super::view(&scaled, None);
            (self.bind_group(device, frame, &self.easu_params), target, scaled)
        });
        let rcas_input = easu.as_ref().map_or(frame, |(_, target, _)| target);
        let rcas = self.bind_group(device, rcas_input, &self.rcas_params);
        self.bound = Some(Bound { input, output, easu, rcas, result: result.clone() });
    }

    fn draw(&mut self, gpu: &mut Commands, settings: &Upscale) {
        let queue = gpu.queue();
        let encoder = gpu.wgpu();
        let Some(b) = &self.bound else { return };
        let params = |input: Size, output: Size| Params {
            in_size: [input.0 as f32, input.1 as f32],
            out_size: [output.0 as f32, output.1 as f32],
            amount: [rcas_amount(settings.sharpness), 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.easu_params, 0, bytemuck::bytes_of(&params(b.input, b.output)));
        queue.write_buffer(&self.rcas_params, 0, bytemuck::bytes_of(&params(b.output, b.output)));
        if let Some((group, target, _)) = &b.easu {
            super::draw_pass(encoder, &self.easu, group, target);
        }
        super::draw_pass(encoder, &self.rcas, &b.rcas, &b.result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::wgpu::naga;

    #[test]
    fn shader_parses_and_validates() {
        let module = naga::front::wgsl::parse_str(include_str!("fsr.wgsl")).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .unwrap();
    }

    #[test]
    fn sharpens_without_scaling_when_the_window_is_small() {
        assert_eq!(result_size((1920, 1080), (1280, 720)), (1920, 1080));
        assert_eq!(result_size((1920, 1080), (2560, 1440)), (2560, 1440));
    }

    #[test]
    fn sharpness_maps_to_rcas_stops() {
        assert_eq!(rcas_amount(0.0), 0.0);
        assert_eq!(rcas_amount(1.0), 1.0);
        assert!((rcas_amount(0.5) - 0.5).abs() < 1e-6);
    }
}

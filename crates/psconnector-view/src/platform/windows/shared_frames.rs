//! Zero-copy video on Windows: the decoder's pictures are NV12 (or 10-bit P010) textures shared by handle, which are opened on
//! the window's Direct3D 12 device and bound as they are.

use std::ffi::c_void;
use std::sync::Arc;

use eframe::wgpu;
use psconnector::{Frame, PixelFormat};
use wgpu::hal::api::Dx12;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Resource};

pub(crate) struct SharedFrames {
    device: ID3D12Device,
    /// The frame opened last: the GPU may still read it, and the decoder would write over it once it is dropped
    shown: Option<Arc<Frame>>,
    failure_logged: bool,
}

impl SharedFrames {
    /// None when the window is not drawn with Direct3D 12.
    pub(crate) fn new(device: &wgpu::Device) -> Option<Self> {
        // SAFETY: the raw device is only used to open textures
        let hal = unsafe { device.as_hal::<Dx12>() }?;
        Some(Self { device: hal.raw_device().clone(), shown: None, failure_logged: false })
    }

    /// The frame's Y and CbCr planes, or None for a frame without a native buffer or on another GPU.
    pub(crate) fn textures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Arc<Frame>,
    ) -> Option<Vec<wgpu::Texture>> {
        let handle = frame.native_buffer()?;
        let formats = match frame.format {
            PixelFormat::Nv12 { .. } => [wgpu::TextureFormat::R8Unorm, wgpu::TextureFormat::Rg8Unorm],
            PixelFormat::Hdr10 | PixelFormat::Hdr10ToSdr
                if device.features().contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM) =>
            {
                [wgpu::TextureFormat::R16Unorm, wgpu::TextureFormat::Rg16Unorm]
            }
            _ => return None,
        };
        match planes(&self.device, device, handle, formats, frame.width as u32, frame.height as u32) {
            Ok(planes) => {
                // what draws the last frame has been submitted by now: it is let go when the GPU is done with that
                if let Some(last) = self.shown.replace(frame.clone()) {
                    queue.on_submitted_work_done(move || drop(last));
                }
                Some(planes)
            }
            Err(e) => {
                if !self.failure_logged {
                    log::warn!("video frames are copied: cannot open the decoder's pictures: {e}");
                    self.failure_logged = true;
                }
                None
            }
        }
    }
}

/// Opens a 4:2:0 texture of this size by its shared `handle`: its Y plane and its CbCr plane, in `formats`.
fn planes(
    raw: &ID3D12Device,
    device: &wgpu::Device,
    handle: *mut c_void,
    formats: [wgpu::TextureFormat; 2],
    width: u32,
    height: u32,
) -> windows::core::Result<Vec<wgpu::Texture>> {
    let mut opened = None::<ID3D12Resource>;
    // SAFETY: the frame keeps the handle open during the call
    unsafe { raw.OpenSharedHandle(HANDLE(handle), &mut opened) }?;
    let resource = opened.ok_or_else(windows::core::Error::empty)?;
    let plane = |slice: u32, format, width, height| {
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let dimension = wgpu::TextureDimension::D2;
        let desc = wgpu::TextureDescriptor {
            label: Some("psconnector decoded plane"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        };
        // SAFETY: a plane of this format and size of a texture on wgpu's device, which the decoder has finished.
        // Both planes are only ever read as shader resources, which Direct3D 12 allows without a barrier for a
        // texture in the common state (shared ones are), so wgpu tracking them apart does no harm.
        unsafe {
            let hal = wgpu::hal::dx12::Device::texture_from_raw(resource.clone(), format, dimension, size, 1, 1)
                .with_plane_slice(slice);
            device.create_texture_from_hal::<Dx12>(hal, &desc, wgpu::TextureUses::RESOURCE)
        }
    };
    Ok(vec![plane(0, formats[0], width, height), plane(1, formats[1], width.div_ceil(2), height.div_ceil(2))])
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{GENERIC_ALL, HMODULE};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::IDXGIResource1;
    use windows::core::Interface;

    use super::*;

    const SIZE: (u32, u32) = (64, 32);

    /// A texture made as the decoder makes them, with these samples (Y rows, then CbCr rows).
    fn shared(format: DXGI_FORMAT, samples: &[u8]) -> windows::core::Result<(ID3D11Texture2D, HANDLE)> {
        let (mut device, mut context, mut texture) = (None, None, None);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: SIZE.0,
            Height: SIZE.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
        };
        let row = samples.len() as u32 / (SIZE.1 * 3 / 2);
        let data = D3D11_SUBRESOURCE_DATA { pSysMem: samples.as_ptr().cast(), SysMemPitch: row, SysMemSlicePitch: 0 };
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_FLAG(0),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            device.unwrap().CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
            let texture = texture.unwrap();
            context.unwrap().Flush();
            let handle = texture.cast::<IDXGIResource1>()?.CreateSharedHandle(None, GENERIC_ALL.0, None)?;
            Ok((texture, handle))
        }
    }

    /// Both planes of a shared texture are read by a shader with the values the other device put in. CI's
    /// computers have no GPU, so there is nothing to test there.
    #[test]
    fn a_shared_picture_is_read_without_a_copy() {
        let count = (SIZE.0 * SIZE.1 * 3 / 2) as usize;
        let sample = |i: usize| i * 7 + i / SIZE.0 as usize * 13;
        let eight: Vec<u8> = (0..count).map(|i| sample(i) as u8).collect();
        let bytes = [wgpu::TextureFormat::R8Unorm, wgpu::TextureFormat::Rg8Unorm];
        read_back(DXGI_FORMAT_NV12, bytes, &eight, eight.iter().map(|v| u32::from(*v)).collect(), 255);
        // 10-bit values in the high bits
        let ten: Vec<u16> = (0..count).map(|i| (sample(i) as u16 % 1024) << 6).collect();
        let words = [wgpu::TextureFormat::R16Unorm, wgpu::TextureFormat::Rg16Unorm];
        let expected = ten.iter().map(|v| u32::from(*v)).collect();
        read_back(DXGI_FORMAT_P010, words, bytemuck::cast_slice(&ten), expected, 65535);
    }

    fn read_back(
        format: DXGI_FORMAT,
        planes_as: [wgpu::TextureFormat; 2],
        samples: &[u8],
        expected: Vec<u32>,
        most: u32,
    ) {
        let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
        let Ok((_texture, handle)) = shared(format, samples) else { return };
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else { return };
        let (device, queue) = {
            let required_features = adapter.features() & wgpu::Features::TEXTURE_FORMAT_16BIT_NORM;
            let desc = wgpu::DeviceDescriptor { required_features, ..Default::default() };
            pollster::block_on(adapter.request_device(&desc)).unwrap()
        };
        let raw = unsafe { device.as_hal::<Dx12>() }.unwrap().raw_device().clone();
        let planes = planes(&raw, &device, handle.0, planes_as, SIZE.0, SIZE.1).unwrap();

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var y: texture_2d<f32>;
                 @group(0) @binding(1) var uv: texture_2d<f32>;
                 @group(0) @binding(2) var<storage, read_write> out: array<vec4<u32>>;
                 @compute @workgroup_size(1) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                     let p = id.xy;
                     let c = textureLoad(uv, p / 2u, 0).rg;
                     let v = vec3<f32>(textureLoad(y, p, 0).r, c);
                     out[p.y * 64u + p.x] = vec4<u32>(vec3<u32>(round(v * MOST)), 0u);
                 }"
                .replace("MOST", &format!("{most}.0"))
                .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: None,
            compilation_options: Default::default(),
            cache: None,
        });
        let buffer = |usage| {
            let size = (w * h * 16) as u64;
            device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false })
        };
        let out = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let back = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let views: Vec<_> = planes.iter().map(|p| p.create_view(&Default::default())).collect();
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&views[0]) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&views[1]) },
                wgpu::BindGroupEntry { binding: 2, resource: out.as_entire_binding() },
            ],
        });
        let mut commands = device.create_command_encoder(&Default::default());
        {
            let mut pass = commands.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(SIZE.0, SIZE.1, 1);
        }
        commands.copy_buffer_to_buffer(&out, 0, &back, 0, None);
        queue.submit([commands.finish()]);
        back.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = back.slice(..).get_mapped_range().unwrap().to_vec();
        let got: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        for (i, got) in got.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let chroma = w * h + y / 2 * w + x / 2 * 2;
            let expected = [expected[i], expected[chroma], expected[chroma + 1], 0];
            assert_eq!(*got, expected, "at {x}, {y}");
        }
        unsafe { windows::Win32::Foundation::CloseHandle(handle) }.unwrap();
    }
}

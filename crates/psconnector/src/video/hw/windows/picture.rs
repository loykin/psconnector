//! Decoded pictures in textures of their own (NV12, or P010 for 10-bit ones), which the window opens on its
//! Direct3D 12 device by their shared handle. The decoder's textures are copied into them on the GPU: it has only
//! a few, in an array that cannot be shared, and needs them back.

use std::ffi::c_void;
use std::sync::Arc;

use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIResource1;
use windows::Win32::Media::MediaFoundation::MF_E_UNEXPECTED;
use windows::core::{Error, Interface, Result};

use super::super::super::color::nv12_to_rgb;
use super::super::super::hdr10::hdr10_to_sdr_rgb;
use super::super::super::{ColorSpec, Matrix, PixelFormat};
use super::super::Picture;
use super::gpu::{Finish, Gpu};

/// Textures kept for reuse: more than this are only made while something holds on to its frames.
const KEPT: usize = 8;

/// A decoded picture on the GPU. The texture is written to again only when nothing holds the picture any more.
#[derive(Clone)]
pub(crate) struct NativeBuf(Arc<Shared>);

struct Shared {
    gpu: Gpu,
    texture: ID3D11Texture2D,
    handle: HANDLE,
    format: DXGI_FORMAT,
    width: usize,
    height: usize,
}

// SAFETY: Direct3D 11 objects may be used from any thread, their context too once the device is protected
// (`Gpu::on`); the handle is only closed, once.
unsafe impl Send for Shared {}
// SAFETY: as above
unsafe impl Sync for Shared {}

impl Shared {
    fn new(gpu: &Gpu, format: DXGI_FORMAT, width: usize, height: usize) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32,
            ..yuv(format, width, height)
        };
        let texture = texture(gpu, &desc)?;
        // SAFETY: a plain call on a texture made to be shared this way
        let handle = unsafe { texture.cast::<IDXGIResource1>()?.CreateSharedHandle(None, GENERIC_ALL.0, None) }?;
        Ok(Self { gpu: gpu.clone(), texture, handle, format, width, height })
    }

    /// Copies the picture to main memory and gives `read` its Y plane, its CbCr plane and their row length.
    fn read(&self, read: impl FnOnce(&[u8], &[u8], usize)) -> Result<()> {
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..yuv(self.format, self.width, self.height)
        };
        let copy = texture(&self.gpu, &desc)?;
        let context = &self.gpu.context;
        // SAFETY: a 4:2:0 texture of `Height` rows is mapped as that many rows of Y, then half as many of CbCr
        unsafe {
            context.CopyResource(&copy, &self.texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let (stride, rows) = (mapped.RowPitch as usize, desc.Height as usize);
            let y = mapped.pData as *const u8;
            read(
                std::slice::from_raw_parts(y, stride * rows),
                std::slice::from_raw_parts(y.add(stride * rows), stride * rows / 2),
                stride,
            );
            context.Unmap(&copy, 0);
        }
        Ok(())
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: made by `new` and closed once; what the window opened by it stays open
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

impl Picture for NativeBuf {
    fn width(&self) -> usize {
        self.0.width
    }

    fn height(&self) -> usize {
        self.0.height
    }

    fn handle(&self) -> *mut c_void {
        self.0.handle.0
    }

    fn to_rgb(&self, format: PixelFormat, out: &mut [u8]) {
        let (w, h) = (self.0.width, self.0.height);
        let read = self.0.read(|y, uv, stride| match format {
            PixelFormat::Nv12 { full_range, bt709 } => {
                let matrix = if bt709 { Matrix::Bt709 } else { Matrix::Bt601 };
                let spec = ColorSpec { full_range, matrix, ..ColorSpec::default() };
                nv12_to_rgb(y, stride, uv, stride, w, h, spec, out);
            }
            PixelFormat::Hdr10 | PixelFormat::Hdr10ToSdr => hdr10_to_sdr_rgb(y, stride, uv, stride, w, h, out),
            _ => {}
        });
        if let Err(e) = read {
            log::warn!("cannot read a decoded picture: {e}");
        }
    }
}

/// The textures pictures are given out in.
pub(super) struct Pictures {
    gpu: Gpu,
    format: DXGI_FORMAT,
    finish: Finish,
    made: Vec<NativeBuf>,
}

impl Pictures {
    pub(super) fn new(gpu: &Gpu, format: DXGI_FORMAT) -> Result<Self> {
        Ok(Self { gpu: gpu.clone(), format, finish: Finish::new(gpu)?, made: Vec::new() })
    }

    /// Copies the top left `size` of a decoder's texture (`index` in its array) to a texture nothing holds, and
    /// waits until the GPU has finished it: the window's device does not know when that is.
    pub(super) fn copy(&mut self, from: &ID3D11Texture2D, index: u32, size: (usize, usize)) -> Result<NativeBuf> {
        self.made.retain(|p| (p.0.width, p.0.height) == size);
        // only this holds it: nobody else can take hold of it meanwhile
        let free = self.made.iter().find(|p| Arc::strong_count(&p.0) == 1).cloned();
        let picture = match free {
            Some(p) => p,
            None => {
                let new = NativeBuf(Arc::new(Shared::new(&self.gpu, self.format, size.0, size.1)?));
                if self.made.len() < KEPT {
                    self.made.push(new.clone());
                }
                new
            }
        };
        let to = yuv(self.format, size.0, size.1);
        let area = D3D11_BOX { left: 0, top: 0, front: 0, right: to.Width, bottom: to.Height, back: 1 };
        // SAFETY: both are textures of this format on this device, and `area` lies in both
        unsafe { self.gpu.context.CopySubresourceRegion(&picture.0.texture, 0, 0, 0, 0, from, index, Some(&area)) };
        self.finish.wait()?;
        Ok(picture)
    }
}

/// A 4:2:0 texture's description; its size is even in both directions.
fn yuv(format: DXGI_FORMAT, width: usize, height: usize) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width.next_multiple_of(2) as u32,
        Height: height.next_multiple_of(2) as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    }
}

fn texture(gpu: &Gpu, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
    let mut texture = None;
    // SAFETY: the out pointer lives through the call
    unsafe { gpu.device.CreateTexture2D(desc, None, Some(&mut texture)) }?;
    texture.ok_or_else(|| Error::from(MF_E_UNEXPECTED))
}

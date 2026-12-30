//! The Direct3D 11 device the decoder works on.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter, IDXGIFactory6,
};
use windows::Win32::Media::MediaFoundation::{MF_E_UNEXPECTED, MF_E_UNSUPPORTED_D3D_TYPE};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Error, GUID, Interface, Result};

/// The GPU not finishing a picture in this time (ms) counts as a failure.
const TIMEOUT: u32 = 1000;

#[derive(Clone)]
pub(super) struct Gpu {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
}

impl Gpu {
    /// The fastest GPU that decodes `profile` as 8-bit 4:2:0. The window prefers the fastest one too, and only
    /// on the same GPU can it open the decoder's pictures.
    pub(super) fn decoding(profile: &GUID) -> Result<Self> {
        // SAFETY: plain calls
        let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1() }?;
        let adapters = (0..).map_while(|i| {
            // SAFETY: a plain call; past the last GPU it fails
            unsafe { factory.EnumAdapterByGpuPreference::<IDXGIAdapter>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }.ok()
        });
        for adapter in adapters {
            if let Ok(gpu) = Self::on(&adapter)
                && gpu.decodes(profile)
            {
                return Ok(gpu);
            }
        }
        Err(Error::new(MF_E_UNSUPPORTED_D3D_TYPE, "no GPU here decodes this codec"))
    }

    fn on(adapter: &IDXGIAdapter) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: the out pointers live through the calls
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let (Some(device), Some(context)) = (device, context) else { return Err(MF_E_UNEXPECTED.into()) };
            // the decoder works on the device from threads of its own, and any thread may read a picture
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            Ok(Self { device, context })
        }
    }

    fn decodes(&self, profile: &GUID) -> bool {
        // SAFETY: plain calls
        self.device
            .cast::<ID3D11VideoDevice>()
            .and_then(|v| unsafe { v.CheckVideoDecoderFormat(profile, DXGI_FORMAT_NV12) })
            .is_ok_and(|yes| yes.as_bool())
    }
}

/// Waits, without using the CPU, for the GPU to finish what it was given.
pub(super) struct Finish {
    context: ID3D11DeviceContext4,
    fence: ID3D11Fence,
    event: HANDLE,
    last: u64,
}

impl Finish {
    pub(super) fn new(gpu: &Gpu) -> Result<Self> {
        let mut fence = None;
        // SAFETY: plain calls; the out pointer lives through its call
        unsafe {
            gpu.device.cast::<ID3D11Device5>()?.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)?;
            let fence = fence.ok_or_else(|| Error::from(MF_E_UNEXPECTED))?;
            Ok(Self { context: gpu.context.cast()?, fence, event: CreateEventW(None, false, false, None)?, last: 0 })
        }
    }

    pub(super) fn wait(&mut self) -> Result<()> {
        self.last += 1;
        // SAFETY: the event is open until this is dropped
        unsafe {
            self.context.Signal(&self.fence, self.last)?;
            self.context.Flush();
            self.fence.SetEventOnCompletion(self.last, self.event)?;
            if WaitForSingleObject(self.event, TIMEOUT) != WAIT_OBJECT_0 {
                return Err(Error::new(MF_E_UNEXPECTED, "the GPU did not finish a picture"));
            }
        }
        Ok(())
    }
}

impl Drop for Finish {
    fn drop(&mut self) {
        // SAFETY: made by this and closed once
        let _ = unsafe { CloseHandle(self.event) };
    }
}

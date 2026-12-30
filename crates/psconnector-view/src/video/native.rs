//! Drawing the decoder's own buffers without copying them. Which way a system does it (macOS: Metal
//! textures over the IOSurface-backed buffers; Windows: shared textures opened on Direct3D 12) is in `platform`; systems without one upload frames from
//! memory ([`NativeFrames::new`] returns `None`).

use std::sync::Arc;

use eframe::egui_wgpu::NativeAdapterSelectorMethod;
use eframe::wgpu;

pub(crate) use crate::platform::video_surface::{KIND, NativeFrames};

/// How the window picks its GPU where native frames need one of the GPU interfaces (`BACKEND`): the fastest kind
/// of GPU first, as without this, and among its interfaces that one. None where any will do.
pub(crate) fn window_adapter() -> Option<NativeAdapterSelectorMethod> {
    let wanted = crate::platform::video_surface::BACKEND?;
    Some(Arc::new(move |adapters, surface| {
        let picked = adapters
            .iter()
            .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
            .min_by_key(|a| rank(&a.get_info(), wanted))
            .ok_or("no graphics card can draw the window")?;
        let info = picked.get_info();
        log::info!("window drawn by {} ({:?}, driver {})", info.name, info.backend, info.driver);
        Ok(picked.clone())
    }))
}

/// The lowest is picked.
fn rank(info: &wgpu::AdapterInfo, wanted: wgpu::Backend) -> (u8, bool) {
    let kind = match info.device_type {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu => 2,
        wgpu::DeviceType::Other => 3,
        wgpu::DeviceType::Cpu => 4,
    };
    (kind, info.backend != wanted)
}

//! The display on Windows: whether HDR is on, and how far above SDR white it shows.

use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
use windows::core::Interface;

/// The most any display with HDR turned on could show above SDR white: at its darkest, white is 80 nits.
pub(crate) fn potential_headroom() -> f32 {
    // SAFETY: plain calls; past the last GPU or display they fail
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(f) => f,
        Err(e) => {
            log::warn!("cannot ask the displays for HDR: {e}");
            return 1.0;
        }
    };
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .flat_map(|gpu| (0..).map_while(move |i| unsafe { gpu.EnumOutputs(i) }.ok()))
        .filter_map(|display| unsafe { display.cast::<IDXGIOutput6>().and_then(|d| d.GetDesc1()) }.ok())
        .filter(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
        .fold(1.0, |most, d| most.max(d.MaxLuminance / 80.0))
}

/// What the window's painter found, which asks the display once a second (1.0 before that, and without HDR).
pub(crate) fn current_headroom() -> f32 {
    eframe::egui_wgpu::display_headroom().unwrap_or(1.0)
}

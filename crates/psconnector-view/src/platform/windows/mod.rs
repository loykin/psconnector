//! Windows.

mod display;
mod guide_page;
mod guide_window;
mod output;
mod outside_press;
mod recycle_bin;
mod shared_frames;

use std::process::{Child, Command};

use psconnector::Button;

pub(crate) use super::fallback::UPSCALERS;
pub(super) use super::fallback::read_text;
pub(super) use super::fallback::{
    NETWORK_PERMISSION, frame_drawn, hide_pointer_until_moved, prepare_display, read_system_pad, set_fullscreen,
    set_text_input, take_present_times, unnamed_axis, usb_pad_exchange,
};

pub(crate) use super::web_view::GuideView;
pub(super) use display::{current_headroom, potential_headroom};
pub(super) use guide_page::Page;
pub(super) use guide_window::{NativeWindow, reparent as reparent_guide, window_named, window_of};
pub(super) use output::connect_output;
pub(super) use outside_press::watch_outside_presses;
pub(super) use recycle_bin::move_to_trash;
pub(crate) use shared_frames::SharedFrames as NativeFrames;
pub(super) const NATIVE_FRAMES: &str = "zero-copy (textures shared between Direct3D 11 and 12)";
/// The decoder's textures can be opened with Direct3D 12; wgpu would pick Vulkan.
pub(super) const WINDOW_BACKEND: Option<eframe::wgpu::Backend> = Some(eframe::wgpu::Backend::Dx12);
pub(super) const GUIDE_VIEW: bool = true;

pub(super) async fn wait_for_quit_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

pub(super) fn catch_interrupt() {
    // Stop kills the process here; the window releases all input once a macro has ended.
}

pub(super) fn interrupted() -> bool {
    false
}

pub(super) fn shell_command(line: &str) -> Command {
    use std::os::windows::process::CommandExt;
    // the app has no console to share, and Windows would open a window for the macro's
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").raw_arg(line).creation_flags(CREATE_NO_WINDOW);
    cmd
}

pub(super) fn interrupt(child: &mut Child) {
    let _ = child.kill();
}

pub(super) const TRASH: Option<&str> = Some("Recycle Bin");

/// WSAENETUNREACH, WSAEHOSTUNREACH
pub(super) const UNREACHABLE: [i32; 2] = [10051, 10065];

pub(super) const UI_FONT: &str = "C:\\Windows\\Fonts\\malgun.ttf";

pub(super) fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn().map(drop)
}

pub(super) fn share_hid_devices(_api: &mut hidapi::HidApi) {}

pub(super) fn unnamed_button(raw: u32) -> Option<Button> {
    // a button's place in the pad's report, from 0: the DualSense touchpad click is the 14th
    const TOUCHPAD: u32 = 13;
    (raw == TOUCHPAD).then_some(Button::Touchpad)
}

pub(super) fn run_web_login() -> ! {
    super::web_view::run(|| (), |_| {})
}

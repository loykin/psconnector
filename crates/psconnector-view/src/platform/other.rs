//! Other systems (Linux and other Unixes).

use std::path::{Path, PathBuf};

use psconnector::Button;

pub(super) use super::fallback::read_text;
pub(super) use super::fallback::{
    NATIVE_FRAMES, NETWORK_PERMISSION, WINDOW_BACKEND, current_headroom, frame_drawn, hide_pointer_until_moved,
    potential_headroom, prepare_display, read_system_pad, set_fullscreen, set_text_input, take_present_times,
    unnamed_axis, usb_pad_exchange, watch_outside_presses,
};
pub(crate) use super::fallback::{NativeFrames, UPSCALERS};

pub(crate) use super::fallback::GuideView;
pub(super) const GUIDE_VIEW: bool = false;

pub(super) use super::unix::{
    catch_interrupt, connect_output, interrupt, interrupted, shell_command, wait_for_quit_signal,
};

pub(super) const TRASH: Option<&str> = None;

pub(super) fn move_to_trash(_path: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

pub(crate) const FOLDER_DIALOG: bool = false;

pub(crate) fn choose_folder(_from: &Path, _done: impl FnOnce(PathBuf) + Send + 'static) {}

/// ENETUNREACH, EHOSTUNREACH
pub(super) const UNREACHABLE: [i32; 2] = [libc::ENETUNREACH, libc::EHOSTUNREACH];

pub(super) const UI_FONT: &str = "/usr/share/fonts/truetype/nanum/NanumGothic.ttf";

pub(super) fn open_url(url: &str) -> std::io::Result<()> {
    std::process::Command::new("xdg-open").arg(url).spawn().map(drop)
}

pub(super) fn share_hid_devices(_api: &mut hidapi::HidApi) {}

pub(super) fn unnamed_button(_raw: u32) -> Option<Button> {
    None
}

pub(super) fn run_web_login() -> ! {
    eprintln!("the in-app sign-in window is only available on macOS and Windows");
    std::process::exit(2);
}

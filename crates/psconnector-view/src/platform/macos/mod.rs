//! macOS.

mod display;
mod drawables;
mod from_desktop;
mod guide_page;
mod guide_window;
mod keyboards;
mod metal;
mod metalfx;
mod outside_press;
mod present_time;
mod text_input;
mod trash;
mod usb_pad;
mod vision;
mod web_login;

pub(super) use super::unix::{
    catch_interrupt, connect_output, interrupt, interrupted, shell_command, wait_for_quit_signal,
};

pub(super) use display::{current_headroom, hide_pointer_until_moved, panel_pixels, potential_headroom};
pub(super) use drawables::set_fullscreen;
pub(super) use from_desktop::from_desktop;
pub(super) use keyboards::{ask_to_read_keyboards, may_read_keyboards};
pub(crate) use metal::MetalFrames as NativeFrames;
pub(crate) use metalfx::UPSCALERS;
pub(super) use outside_press::watch_outside_presses;
pub(super) use present_time::{frame_drawn, take as take_present_times};

pub(super) use text_input::set_text_input;
pub(super) use trash::move_to_trash;
pub(super) use usb_pad::exchange as usb_pad_exchange;
pub(super) use vision::read_text;
pub(super) use web_login::run as run_web_login;

pub(super) const NATIVE_FRAMES: &str = "zero-copy (decoder buffers drawn as Metal textures)";
/// Metal is the only one.
pub(super) const WINDOW_BACKEND: Option<eframe::wgpu::Backend> = None;

pub(crate) use super::web_view::GuideView;
pub(super) use guide_page::Page;
pub(super) use guide_window::{NativeWindow, reparent as reparent_guide, window_named, window_of};
pub(super) const GUIDE_VIEW: bool = true;

pub(super) const TRASH: Option<&str> = Some("Trash");

pub(super) const UI_FONT: &str = "/System/Library/Fonts/AppleSDGothicNeo.ttc";

pub(super) const NETWORK_PERMISSION: Option<&super::Permission> = Some(&super::Permission {
    advice: "macOS may be blocking PsConnector: turn it on in System Settings → Privacy & Security → Local Network",
    button: "Open System Settings",
    // Privacy & Security, the list "Local Network" is in: macOS 27 has no address for that page itself
    page: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork",
});

pub(super) const KEYBOARD_PERMISSION: Option<&super::Permission> = Some(&super::Permission {
    advice: "This controller is a keyboard too, and macOS lets PsConnector read it only after you allow it: turn \
             PsConnector on in System Settings → Privacy & Security → Input Monitoring, then open PsConnector again",
    button: "Open System Settings",
    page: "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent",
});

/// macOS passes on only the first 18 bytes of the report, and the paddles are behind them.
pub(super) const XBOX_PADDLES_ON_CABLE: bool = false;

pub(super) const XBOX_PADDLE_ADVICE: Option<&str> = None;

/// SDL reads them with the rest of the pad.
pub(crate) enum PaddleReader {}

impl PaddleReader {
    pub(crate) fn start() -> Option<Self> {
        None
    }

    pub(crate) fn next(&self) -> Option<[bool; 4]> {
        match *self {}
    }
}

pub(super) const UNREACHABLE: [i32; 2] = [libc::ENETUNREACH, libc::EHOSTUNREACH];

pub(super) fn prepare_display(measure: bool) {
    drawables::install();
    if measure {
        present_time::install();
    }
}

pub(super) fn open_url(url: &str) -> std::io::Result<()> {
    std::process::Command::new("open").arg(url).spawn().map(drop)
}

pub(super) fn share_hid_devices(api: &mut hidapi::HidApi) {
    // IOKit opens HID devices exclusively by default, which would take the pad away from other programs
    api.set_open_exclusive(false);
}

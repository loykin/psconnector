//! macOS.

mod display;
mod drawables;
mod guide_page;
mod guide_window;
mod metal;
mod metalfx;
mod outside_press;
mod present_time;
mod system_pad;
mod text_input;
mod trash;
mod usb_pad;
mod vision;
mod web_login;

use psconnector::Button;

pub(super) use super::unix::{
    catch_interrupt, connect_output, interrupt, interrupted, shell_command, wait_for_quit_signal,
};

pub(super) use display::{current_headroom, hide_pointer_until_moved, potential_headroom};
pub(super) use drawables::set_fullscreen;
pub(crate) use metal::MetalFrames as NativeFrames;
pub(crate) use metalfx::UPSCALERS;
pub(super) use outside_press::watch_outside_presses;
pub(super) use present_time::{frame_drawn, take as take_present_times};

pub(super) use system_pad::read_system_pad;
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

pub(super) const NETWORK_PERMISSION: Option<&super::network::Permission> = Some(&super::network::Permission {
    advice: "macOS may be blocking PsConnector: turn it on in System Settings → Privacy & Security → Local Network",
    button: "Open System Settings",
    // Privacy & Security, the list "Local Network" is in: macOS 27 has no address for that page itself
    page: "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork",
});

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
    // IOKit opens HID devices exclusively by default, which would take the pad away from gilrs
    api.set_open_exclusive(false);
}

pub(super) fn unnamed_button(raw: u32) -> Option<Button> {
    // IOKit: HID usage page 9 (buttons) << 16 | usage. gilrs reports the DualSense touchpad click (usage 14)
    // as `Unknown`, so without this the map, menus and anything else on the touchpad cannot be reached.
    const TOUCHPAD: u32 = 0x0009_000E;
    (raw == TOUCHPAD).then_some(Button::Touchpad)
}

pub(super) fn unnamed_axis(raw: u32) -> Option<usize> {
    // usage page 1 (desktop) << 16 | Rx, Ry: the right stick of pads whose triggers are Z and Rz
    match raw {
        0x0001_0033 => Some(2),
        0x0001_0034 => Some(3),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touchpad_click_reaches_the_ps5() {
        assert_eq!(unnamed_button(0x0009_000E), Some(Button::Touchpad));
        assert_eq!(unnamed_button(0x0009_0007), None, "L2's digital click stays with the analog trigger");
    }
}

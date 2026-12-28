//! Windows.

mod guide_window;
mod recycle_bin;

use std::ffi::c_void;
use std::process::{Child, Command};

use psconnector::Button;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2Settings2};
use windows_core::{HSTRING, Interface as _};

pub(super) use super::fallback::read_text;
pub(super) use super::fallback::{
    NATIVE_FRAMES, NETWORK_PERMISSION, current_headroom, frame_drawn, hide_pointer_until_moved, potential_headroom,
    prepare_display, set_fullscreen, set_text_input, take_present_times,
};
pub(crate) use super::fallback::{NativeFrames, UPSCALERS};

pub(crate) use super::web_view::GuideView;
pub(super) use guide_window::{NativeWindow, reparent as reparent_guide, window_named, window_of};
pub(super) use recycle_bin::move_to_trash;
pub(super) const GUIDE_VIEW: bool = true;

/// The page's view (its `ICoreWebView2`), for the handlers it calls.
pub(super) type PageView = *mut c_void;

/// Nothing to add: WebView2 handles the editing shortcuts itself.
pub(super) fn prepare_page(view: &wry::WebView) -> PageView {
    use wry::WebViewExtWindows as _;
    view.webview().as_raw()
}

/// Sets the browser the view says it is. Called while the page asks to go to another one, it already applies to
/// that one.
///
/// # Safety
/// `view` is alive, and this is the main thread.
pub(super) unsafe fn set_user_agent(view: PageView, agent: &str) {
    // SAFETY: as the caller promises
    let set = unsafe {
        ICoreWebView2::from_raw_borrowed(&view)
            .map(|view| view.Settings()?.cast::<ICoreWebView2Settings2>()?.SetUserAgent(&HSTRING::from(agent)))
    };
    if let Some(Err(e)) = set {
        log::warn!("guide: cannot set the browser's name: {e}");
    }
}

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
    let mut cmd = Command::new("cmd");
    cmd.arg("/C").raw_arg(line);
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

pub(super) fn unnamed_button(_raw: u32) -> Option<Button> {
    None
}

pub(super) fn run_web_login() -> ! {
    super::web_view::run(|| (), |_| {})
}

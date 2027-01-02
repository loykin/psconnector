//! What a system without a feature does instead, shared by the systems that lack it (Windows and others for
//! now). Each answers "not available" in the way its interface expects.

use std::time::Duration;

pub(super) const NETWORK_PERMISSION: Option<&super::Permission> = None;

pub(super) const KEYBOARD_PERMISSION: Option<&super::Permission> = None;

#[allow(dead_code)] // Windows has its own
pub(super) const XBOX_PADDLES_ON_CABLE: bool = true;

#[allow(dead_code)] // Windows has its own
pub(super) const XBOX_PADDLE_ADVICE: Option<&str> = None;

/// SDL reads them with the rest of the pad.
#[allow(dead_code)] // Windows has its own
pub(crate) enum PaddleReader {}

#[allow(dead_code)] // Windows has its own
impl PaddleReader {
    pub(crate) fn start() -> Option<Self> {
        None
    }

    pub(crate) fn next(&self) -> Option<[bool; 4]> {
        match *self {}
    }
}

pub(super) fn may_read_keyboards() -> bool {
    true
}

pub(super) fn ask_to_read_keyboards() {}

pub(super) fn from_desktop() {}

#[allow(dead_code)] // Windows has its own
pub(super) fn potential_headroom() -> f32 {
    1.0
}

#[allow(dead_code)] // Windows has its own
pub(super) fn current_headroom() -> f32 {
    1.0
}

pub(super) fn panel_pixels() -> Option<(u32, u32)> {
    None
}

pub(super) fn prepare_display(_measure: bool) {}

pub(super) fn set_fullscreen(_on: bool) {}

pub(super) fn hide_pointer_until_moved() {}

pub(super) fn set_text_input(_on: bool) {}

#[allow(dead_code)] // Windows has its own
pub(super) fn usb_pad_exchange(
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _commands: &[&[u8]],
) -> Option<Vec<Vec<u8>>> {
    None
}

#[allow(dead_code)] // Windows has its own
pub(super) fn watch_outside_presses(_pressed: impl Fn() + Send + Sync + 'static) {}

pub(super) fn frame_drawn(_seq: u64, _age: Duration) {}

pub(super) fn take_present_times() -> Vec<crate::platform::display::FrameWaits> {
    Vec::new()
}

pub(super) fn read_text(_png: &[u8]) -> Result<Vec<String>, String> {
    Err("text recognition is not available on this system yet".into())
}

/// Any of the GPU interfaces the system has will do.
#[allow(dead_code)] // Windows has its own (`other.rs` uses this, as the next two)
pub(super) const WINDOW_BACKEND: Option<wgpu::Backend> = None;

#[allow(dead_code)]
pub(super) const NATIVE_FRAMES: &str = "copied (no native frames on this platform)";

use std::sync::Arc;

use eframe::wgpu;
use psconnector::Frame;

/// No GPU upscaler of the system's own here.
pub(crate) const UPSCALERS: &[crate::video::upscale::Entry] = &[];

/// No native frames: this type has no values, so `Option<NativeFrames>` is always `None`.
#[allow(dead_code)]
pub(crate) enum NativeFrames {}

#[allow(dead_code)]
impl NativeFrames {
    pub(crate) fn new(_device: &wgpu::Device) -> Option<Self> {
        None
    }

    pub(crate) fn textures(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _frame: &Arc<Frame>,
    ) -> Option<Vec<wgpu::Texture>> {
        match *self {}
    }
}

/// No web view here: this type has no values, so `GuideView::new` always gives `None`.
#[allow(dead_code)] // built only where there is no web view (`other.rs`)
pub(crate) enum GuideView {}

#[allow(dead_code)] // built only where there is no web view (`other.rs`)
impl GuideView {
    pub(crate) fn new<P>(_parent: &P, _events: std::sync::mpsc::Sender<super::guide_view::Event>) -> Option<Self> {
        None
    }

    /// A fresh channel per click lets the panel drop a late answer on navigation or cancellation.
    #[cfg(feature = "ai-chat")]
    pub(crate) fn excerpt(&self) -> Option<std::sync::mpsc::Receiver<String>> {
        match *self {}
    }

    pub(crate) fn load(&mut self, _url: &str, _scroll: f32) {
        match *self {}
    }

    pub(crate) fn loaded(&mut self, _url: &str) {
        match *self {}
    }

    pub(crate) fn place(&mut self, _rect: [f32; 4]) {
        match *self {}
    }

    pub(crate) fn move_to_window_named(&mut self, _title: &str) -> bool {
        match *self {}
    }

    pub(crate) fn move_to_window_of<P>(&mut self, _parent: &P) -> bool {
        match *self {}
    }

    pub(crate) fn show(&mut self, _visible: bool) {
        match *self {}
    }

    pub(crate) fn release_keyboard(&self) {
        match *self {}
    }

    pub(crate) fn navigate(&mut self, _to: super::guide_view::Nav) {
        match *self {}
    }
}

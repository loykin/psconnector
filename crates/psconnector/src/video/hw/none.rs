//! No hardware decoder on this system: H.264 is decoded in software and H.265 is not offered.

use super::*;

pub(crate) const HEVC: bool = false;
pub(crate) const H264_NAME: &str = "hardware";

/// No native buffers here: this type has no values, so `Option<NativeBuf>` is always `None`.
#[derive(Clone)]
pub(crate) enum NativeBuf {}

impl NativeBuf {
    pub(crate) fn width(&self) -> usize {
        match *self {}
    }

    pub(crate) fn height(&self) -> usize {
        match *self {}
    }

    pub(crate) fn handle(&self) -> *mut std::ffi::c_void {
        match *self {}
    }

    pub(crate) fn to_rgb(&self, _format: PixelFormat, _out: &mut [u8]) {
        match *self {}
    }
}

/// No AI upscaling here: [`Upscaler::available`] is false and [`Upscaler::new`] always fails.
pub(crate) enum Upscaler {}

impl Upscaler {
    pub(crate) fn available() -> bool {
        false
    }

    pub(crate) fn takes(_width: usize, _height: usize) -> bool {
        false
    }

    pub(crate) fn new(_width: usize, _height: usize) -> Result<Self, String> {
        Err("not available on this system".into())
    }

    pub(crate) fn input(&self) -> (usize, usize) {
        match *self {}
    }

    pub(crate) fn scale(&mut self, _buf: &NativeBuf) -> Result<NativeBuf, String> {
        match *self {}
    }
}

/// No hardware H.264 decoder: [`HwH264::new`] always returns `None`.
pub(crate) enum HwH264 {}

impl HwH264 {
    pub(crate) fn new() -> Option<Self> {
        None
    }

    pub(crate) fn reset(&mut self) {
        match *self {}
    }

    pub(crate) fn decode(&mut self, _annex_b: &[u8]) -> Result<Option<(NativeBuf, Coded)>, String> {
        match *self {}
    }
}

pub(crate) fn spawn_hevc_decoder(
    _rx: std::sync::mpsc::Receiver<(u16, std::time::Instant, Vec<u8>)>,
    _out: watch::Sender<Option<Arc<Frame>>>,
    _need_key: Arc<std::sync::atomic::AtomicBool>,
    _hdr: bool,
    _passthrough: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(|| warn!("H.265 decoding is not available on this platform"))
}

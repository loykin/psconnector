//! No hardware decoder on this system: H.264 is decoded in software and H.265 is not offered. The types have
//! no values, so `Option<NativeBuf>` is always `None` and nothing below is ever called.

use super::*;

#[derive(Clone)]
pub(crate) enum NativeBuf {}

impl Picture for NativeBuf {
    fn width(&self) -> usize {
        match *self {}
    }

    fn height(&self) -> usize {
        match *self {}
    }

    fn handle(&self) -> *mut std::ffi::c_void {
        match *self {}
    }

    fn to_rgb(&self, _format: PixelFormat, _out: &mut [u8]) {
        match *self {}
    }
}

pub(crate) enum Upscaler {}

impl SuperResolution for Upscaler {
    fn available() -> bool {
        false
    }

    fn takes(_width: usize, _height: usize) -> bool {
        false
    }

    fn new(_width: usize, _height: usize) -> Result<Self, String> {
        Err("not available on this system".into())
    }

    fn input(&self) -> (usize, usize) {
        match *self {}
    }

    fn scale(&mut self, _buf: &NativeBuf) -> Result<NativeBuf, String> {
        match *self {}
    }
}

pub(crate) enum HwH264 {}

impl H264 for HwH264 {
    const NAME: &'static str = "hardware";

    fn new() -> Option<Self> {
        None
    }

    fn reset(&mut self) {
        match *self {}
    }

    fn decode(&mut self, _annex_b: &[u8]) -> Result<Option<(NativeBuf, Coded)>, String> {
        match *self {}
    }
}

pub(crate) enum HwHevc {}

impl H265 for HwHevc {
    const AVAILABLE: bool = false;
    const NAME: &'static str = "none";

    fn new(_out: Decoded) -> Option<Self> {
        None
    }

    fn reset(&mut self) {
        match *self {}
    }

    fn decode(&mut self, _annex_b: &[u8]) -> Result<NativeBuf, HevcError> {
        match *self {}
    }
}

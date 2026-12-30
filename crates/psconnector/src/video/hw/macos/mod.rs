//! What macOS registers for decoding: VideoToolbox (`vt`) for H.264 and H.265 (`decoders`), AI super
//! resolution of decoded frames (`super_resolution`, `ai`), HDR10 colour math (`hdr10`), and the decode
//! thread's QoS class (`thread`).

mod ai;
mod decoders;
mod hdr10;
mod super_resolution;
mod thread;
mod vt;

use super::super::decode::DecoderEntry;
use super::super::stage::StageEntry;

pub(crate) const DECODERS: &[DecoderEntry] = &[decoders::H264, decoders::H265];
pub(crate) const STAGES: &[StageEntry] = &[ai::SUPER_RESOLUTION];
pub(crate) use thread::decode_thread_started;

use super::super::frame::*;
use super::*;

/// The decoder's own pixel buffer: an IOSurface-backed, Metal-compatible CVPixelBuffer.
#[derive(Clone)]
pub(crate) struct NativeBuf(vt::PixelBuf);

// SAFETY: a CVPixelBuffer is reference counted atomically; the decoder no longer writes to it once it
// has handed it over, and it is only read (locked read-only) afterwards.
unsafe impl Send for NativeBuf {}
unsafe impl Sync for NativeBuf {}

impl Picture for NativeBuf {
    fn width(&self) -> usize {
        self.0.width()
    }

    fn height(&self) -> usize {
        self.0.height()
    }

    /// The CVPixelBufferRef, for the window's Metal texture cache.
    fn handle(&self) -> *mut std::ffi::c_void {
        &*self.0 as *const cidre::cv::PixelBuf as *mut std::ffi::c_void
    }

    /// Reads the buffer into packed RGB (locked read-only for the copy).
    fn to_rgb(&self, format: PixelFormat, out: &mut [u8]) {
        let mut pb = self.0.retained();
        let flags = cidre::cv::pixel_buffer::LockFlags::READ_ONLY;
        // SAFETY: the planes are valid while locked; every read stays inside each plane's rows.
        unsafe {
            if pb.lock_base_addr(flags).result().is_err() {
                return;
            }
            let (w, h) = (pb.width(), pb.height());
            match format {
                PixelFormat::Nv12 { full_range, bt709 } if pb.plane_count() == 2 => {
                    let (y, ys) = (pb.plane_base_address(0), pb.plane_bytes_per_row(0));
                    let (uv, uvs) = (pb.plane_base_address(1), pb.plane_bytes_per_row(1));
                    if !y.is_null() && !uv.is_null() {
                        let y = std::slice::from_raw_parts(y, ys * h);
                        let uv = std::slice::from_raw_parts(uv, uvs * h.div_ceil(2));
                        let spec = ColorSpec {
                            full_range,
                            matrix: if bt709 { Matrix::Bt709 } else { Matrix::Bt601 },
                            ..ColorSpec::default()
                        };
                        nv12_to_rgb(y, ys, uv, uvs, w, h, spec, out);
                    }
                }
                PixelFormat::Hdr10 if pb.plane_count() == 2 => {
                    let (y, ys) = (pb.plane_base_address(0), pb.plane_bytes_per_row(0));
                    let (uv, uvs) = (pb.plane_base_address(1), pb.plane_bytes_per_row(1));
                    if !y.is_null() && !uv.is_null() {
                        let y = std::slice::from_raw_parts(y, ys * h);
                        let uv = std::slice::from_raw_parts(uv, uvs * h.div_ceil(2));
                        hdr10::hdr10_to_sdr_rgb(y, ys, uv, uvs, w, h, out);
                    }
                }
                PixelFormat::Bgra8 | PixelFormat::BgraHdr8 => {
                    let (base, stride) = (pb.base_address() as *const u8, pb.bytes_per_row());
                    if !base.is_null() {
                        let mut bgra = Vec::with_capacity(w * h * 4);
                        for row in 0..h {
                            bgra.extend_from_slice(std::slice::from_raw_parts(base.add(row * stride), w * 4));
                        }
                        if format == PixelFormat::Bgra8 {
                            bgra_to_rgb(&bgra, out);
                        } else {
                            hdr_bgra_to_sdr_rgb(&bgra, out, &hdr_sdr_curve());
                        }
                    }
                }
                _ => {}
            }
            pb.unlock_lock_base_addr(flags);
        }
    }
}

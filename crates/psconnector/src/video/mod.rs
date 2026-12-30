//! Video: Takion video packets → H.264 frames → RGB.
//!
//! Video packet header (big-endian):
//! ```text
//! [0] low 4 bits = type (2 = video), bit 4 = has NALU info
//! [1..3] packet index in the stream   [3..5] frame index
//! [5..9] unit info (bit 21+ unit index, bit 10+ total units - 1, bit 0+ FEC unit count)
//! [14..18] key_pos   [18..] data (video skips 3 bytes, plus 3 more when NALU info is present)
//! ```
//! Data is decrypted with the receive key stream. Dropping the first 2 bytes of each source unit, joining
//! them, and prepending the video header (SPS/PPS) from STREAMINFO gives an Annex-B frame. Missing units are
//! rebuilt from the FEC units (`fec.rs`); only when that is not enough is the frame dropped and a key frame
//! requested.
//!
//! Modules: `packet` (unit assembly), `fec`; the decoding stages: `decode` (the decoders' contract and the
//! decoders there are), `stage` (stages after the decoder, such as AI upscaling), `runtime` (the decode
//! thread that runs and connects them), `software` (openh264), `hw` (what the system registers: VideoToolbox
//! in `hw/macos`); `path` (which branch a stream takes), `frame` (decoded frames → RGB), `color` (YUV → RGB
//! from the SPS), `hdr10` (HDR10 → SDR RGB), `bits` (bitstream reading), `stats`.

use std::collections::BTreeMap;

mod bits;
mod color;
pub(crate) mod decode;
mod fec;
mod frame;
#[allow(dead_code)] // used by the systems' decoders (`hw`), which not every system has
mod hdr10;
// what this system registers for decoding (VideoToolbox on macOS, Media Foundation on Windows)
mod hw;
mod packet;
mod path;
pub(crate) mod runtime;
mod software;
mod stage;
mod stats;

pub use color::VideoRange;
pub(crate) use color::*;
pub use frame::{Frame, PixelFormat, hdr_sdr_curve};
pub use path::{DecodePath, Decoded, decode_path};
pub use stage::{VideoControls, super_resolution_available};
pub(crate) use stats::*;

pub use packet::*;

#[cfg(test)]
mod tests {
    use openh264::formats::YUVSource;

    use super::*;

    struct TestYuv {
        y: Vec<u8>,
        u: Vec<u8>,
        v: Vec<u8>,
    }

    impl YUVSource for TestYuv {
        fn dimensions(&self) -> (usize, usize) {
            (2, 2)
        }

        fn strides(&self) -> (usize, usize, usize) {
            (2, 1, 1)
        }

        fn y(&self) -> &[u8] {
            &self.y
        }

        fn u(&self) -> &[u8] {
            &self.u
        }

        fn v(&self) -> &[u8] {
            &self.v
        }
    }

    fn unit(a: &mut Assembler, frame: u16) -> usize {
        let mut out = Vec::new();
        a.push(frame, 0, 1, 1, vec![0, 0, 9], &mut out);
        out.iter().filter(|x| matches!(x, Assembled::Frame(..))).count()
    }

    #[test]
    fn rebuilds_a_lost_source_unit_from_fec() {
        // 3 source units of 40 bytes (2-byte padding field + data; the last one has 6 bytes of filler)
        let mut src: Vec<Vec<u8>> = (0..3u8).map(|i| [vec![0, 0], vec![i + 1; 38]].concat()).collect();
        src[2] = [vec![0, 6], vec![9; 32], vec![0; 6]].concat();
        let fec = fec::encode(&src, 2);
        let expected: Vec<u8> = [vec![1u8; 38], vec![2; 38], vec![9; 32]].concat();
        for lost in 0..3u16 {
            let mut a = Assembler::new(vec![]);
            let mut out = Vec::new();
            for (i, u) in src.iter().chain(&fec).enumerate() {
                if i as u16 != lost {
                    a.push(7, i as u16, 3, 5, u.clone(), &mut out);
                }
            }
            let frames: Vec<Vec<u8>> = out
                .into_iter()
                .filter_map(|x| match x {
                    Assembled::Frame(_, f) => Some(f),
                    _ => None,
                })
                .collect();
            assert_eq!(frames.len(), 1, "one frame when unit {lost} is lost");
            let got = &frames[0];
            assert_eq!(&got[..76], &expected[..76], "unit {lost}");
            assert_eq!(&got[76..76 + 32], &expected[76..], "unit {lost}");
        }
    }

    #[test]
    fn follows_restarted_frame_numbers() {
        let mut a = Assembler::new(vec![]);
        for f in 5000..5010 {
            assert_eq!(unit(&mut a, f), 1);
        }
        // the console starts over at 0: ignored at first, then followed
        let got: usize = (0..200).map(|f| unit(&mut a, f)).sum();
        assert!(got >= 70, "frames after the restart: {got}");
        // a stray old unit afterwards is still ignored
        assert_eq!(unit(&mut a, 150), 0);
        // and a stream of late units for recent frames never looks like a restart
        let last = (0..200u16).rev().find(|_| true).unwrap();
        for _ in 0..1000 {
            assert_eq!(unit(&mut a, last), 0);
        }
        assert_eq!(unit(&mut a, last + 1), 1, "still following the stream");
    }

    #[test]
    fn reads_actual_ps5_bt709_limited_vui() {
        let h264 = [
            0, 0, 0, 1, 0x67, 0x4d, 0x40, 0x32, 0x91, 0x8a, 0x01, 0xe0, 0x08, 0x9f, 0x97, 0x01, 0x6a, 0x02, 0x02, 0x02,
            0x80, 0x00, 0x03, 0xe9, 0x00, 0x01, 0xd4, 0xc0, 0x44, 0xd0, 0xf1, 0xf1, 0x50, 0, 0, 0, 1, 0x68, 0xee, 0x3c,
            0x80,
        ];
        let spec = ColorSpec::from_h264(&h264).unwrap();
        assert_eq!(
            spec,
            ColorSpec { full_range: false, matrix: Matrix::Bt709, primaries: 1, transfer: 1, matrix_code: 1 }
        );
    }

    #[test]
    fn bt709_limited_maps_reference_black_and_white() {
        let yuv = TestYuv { y: vec![16, 235, 16, 235], u: vec![128], v: vec![128] };
        let mut rgb = vec![0; 12];
        write_rgb8(
            &yuv,
            ColorSpec { full_range: false, matrix: Matrix::Bt709, primaries: 1, transfer: 1, matrix_code: 1 },
            &mut rgb,
        );
        assert_eq!(&rgb[0..3], &[0, 0, 0]);
        assert_eq!(&rgb[3..6], &[255, 255, 255]);
    }

    #[test]
    fn hdr_display_curve_preserves_endpoints_and_never_reverses() {
        let lut = hdr_sdr_curve();
        assert_eq!((lut[0], lut[255]), (0, 255));
        assert!(lut.windows(2).all(|pair| pair[0] <= pair[1]));
    }
}

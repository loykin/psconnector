//! Media Foundation's H.264 and H.265 decoders as registered decoders. They decode on the GPU, and the
//! pictures stay there.

use std::sync::atomic::AtomicU8;
use std::sync::{Arc, OnceLock};

use super::super::super::bits::start_code;
use super::super::super::decode::{AccessUnit, DecodeError, Decoder, DecoderEntry, Output};
use super::super::super::{Decoded, Frame, H264Color, Matrix, PixelFormat};
use super::transform::{self, Codec, Transform};
use crate::VideoCodec;

pub(super) const H264: DecoderEntry = DecoderEntry {
    name: "Media Foundation H.264 (hardware)",
    hardware: true,
    takes: |codec, decoded| codec == VideoCodec::H264 && decoded == Decoded::Yuv8,
    make: |setup| MfDecoder::make(&transform::H264, |unit| nal_types(unit).any(|n| n & 0x1f == 5), None, &setup.range),
};

pub(super) const H265: DecoderEntry = DecoderEntry {
    name: "Media Foundation H.265 (hardware)",
    hardware: true,
    takes: |codec, decoded| {
        codec == VideoCodec::H265 && decoded == Decoded::Yuv8 && works(&transform::H265, &H265_WORKS)
    },
    make: |setup| MfDecoder::make(&transform::H265, h265_key, None, &setup.range),
};

pub(super) const H265_HDR: DecoderEntry = DecoderEntry {
    name: "Media Foundation H.265 10-bit (hardware)",
    hardware: true,
    takes: |codec, decoded| {
        codec == VideoCodec::H265Hdr
            && matches!(decoded, Decoded::Hdr10 | Decoded::SdrFromHdr)
            && works(&transform::H265_10BIT, &H265_10BIT_WORKS)
    },
    make: |setup| {
        // the picture is the same; the window maps it to SDR where it shows only that
        let hdr = if setup.decoded == Decoded::Hdr10 { PixelFormat::Hdr10 } else { PixelFormat::Hdr10ToSdr };
        MfDecoder::make(&transform::H265_10BIT, h265_key, Some(hdr), &setup.range)
    },
};

/// A picture later ones can start from (IRAP).
fn h265_key(unit: &[u8]) -> bool {
    nal_types(unit).any(|n| (16..=23).contains(&(n >> 1 & 0x3f)))
}

static H265_WORKS: OnceLock<bool> = OnceLock::new();
static H265_10BIT_WORKS: OnceLock<bool> = OnceLock::new();

/// H.265 needs a GPU that decodes it and Microsoft's HEVC Video Extensions, which not every computer has.
fn works(codec: &'static Codec, known: &OnceLock<bool>) -> bool {
    *known.get_or_init(|| {
        // on a thread of its own: this may be asked from the window's, whose COM setup is not ours to choose
        let tried = std::thread::spawn(move || Transform::new(codec).map(drop).map_err(|e| e.to_string()));
        match tried.join() {
            Ok(Ok(())) => true,
            Ok(Err(e)) => {
                log::info!("H.265 {} is not offered: {e}", if codec.ten_bit() { "HDR" } else { "SDR" });
                false
            }
            Err(_) => false,
        }
    })
}

/// The first byte of each NAL unit.
fn nal_types(unit: &[u8]) -> impl Iterator<Item = u8> {
    let mut from = 0;
    std::iter::from_fn(move || {
        let (_, nal) = start_code(unit, from)?;
        from = nal;
        unit.get(nal).copied()
    })
}

struct MfDecoder {
    codec: &'static Codec,
    /// Whether a unit holds a picture that decoding can start from
    key: fn(&[u8]) -> bool,
    /// None after a reset, until the next key frame
    transform: Option<Transform>,
    waiting_for_key: bool,
    /// What the pictures are, where the stream does not say it (HDR)
    format: Option<PixelFormat>,
    color: H264Color,
    range: Arc<AtomicU8>,
}

impl MfDecoder {
    fn make(
        codec: &'static Codec,
        key: fn(&[u8]) -> bool,
        format: Option<PixelFormat>,
        range: &Arc<AtomicU8>,
    ) -> Option<Box<dyn Decoder>> {
        let transform = Transform::new(codec).inspect_err(|e| log::warn!("no hardware video decoder: {e}")).ok()?;
        Some(Box::new(Self {
            codec,
            key,
            transform: Some(transform),
            waiting_for_key: true,
            format,
            color: H264Color::default(),
            range: range.clone(),
        }))
    }
}

impl Decoder for MfDecoder {
    fn decode(&mut self, unit: &AccessUnit, wanted: bool) -> Result<Output, DecodeError> {
        if self.codec.subtype == transform::H264.subtype {
            self.color.follow(&unit.data);
        }
        if self.waiting_for_key && !(self.key)(&unit.data) {
            return Err(DecodeError::NeedKey);
        }
        let transform = match &mut self.transform {
            Some(t) => t,
            None => {
                let new = Transform::new(self.codec).map_err(|e| DecodeError::Failed(e.to_string()))?;
                self.transform.insert(new)
            }
        };
        let failed = |e: windows::core::Error| DecodeError::Failed(e.to_string());
        let decoded = transform.decode(&unit.data, unit.index).map_err(failed)?;
        self.waiting_for_key = false;
        let Some(decoded) = decoded else { return Ok(Output::Nothing) };
        if !wanted {
            return Ok(Output::Skipped);
        }
        let spec = self.color.spec(&self.range);
        let picture = transform.keep(&decoded).map_err(failed)?;
        let format = self
            .format
            .unwrap_or(PixelFormat::Nv12 { full_range: spec.full_range, bt709: spec.matrix == Matrix::Bt709 });
        Ok(Output::Picture(Frame::native(picture, format, decoded.index)))
    }

    fn reset(&mut self) {
        self.transform = None;
        self.waiting_for_key = true;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use openh264::OpenH264API;
    use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate};
    use openh264::formats::YUVBuffer;

    use super::super::super::super::decode::{Setup, decoders_for};
    use super::*;

    const SIZE: (usize, usize) = (640, 360);

    /// A picture whose left half is as bright as `level` and whose right half is dark.
    fn picture(level: u8) -> YUVBuffer {
        let (w, h) = SIZE;
        let mut yuv = vec![128u8; w * h * 3 / 2];
        for row in yuv[..w * h].chunks_exact_mut(w) {
            row[..w / 2].fill(level);
            row[w / 2..].fill(30);
        }
        YUVBuffer::from_vec(yuv, w, h)
    }

    fn units(count: u16) -> Vec<AccessUnit> {
        let config = EncoderConfig::new()
            .max_frame_rate(FrameRate::from_hz(60.0))
            .bitrate(BitRate::from_bps(8_000_000))
            .skip_frames(false);
        let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), config).unwrap();
        (0..count)
            .map(|i| AccessUnit {
                // the console's index wraps
                index: i.wrapping_sub(5),
                queued: Instant::now(),
                data: encoder.encode(&picture(level(i))).unwrap().to_vec(),
            })
            .collect()
    }

    fn level(i: u16) -> u8 {
        60 + (i * 6) as u8
    }

    fn setup() -> Setup {
        Setup { decoded: Decoded::Yuv8, range: Default::default() }
    }

    /// Each unit gives its own picture at once, the same one to the byte as from the software decoder; a fresh
    /// start waits for a key frame. CI's computers have no GPU that decodes, so there is nothing to test there.
    #[test]
    fn every_unit_gives_the_software_decoders_picture() {
        let Some(mut decoder) = (H264.make)(&setup()) else { return };
        let software = decoders_for(VideoCodec::H264, Decoded::Yuv8).into_iter().find(|d| !d.hardware).unwrap();
        let mut software = (software.make)(&setup()).unwrap();
        let units = units(20);
        let mut brightness = Vec::new();
        for (i, unit) in units.iter().enumerate() {
            let Ok(Output::Picture(expected)) = software.decode(unit, true) else { panic!("unit {i} is not coded") };
            let Ok(Output::Picture(frame)) = decoder.decode(unit, true) else { panic!("no picture for unit {i}") };
            assert_eq!((frame.width, frame.height, frame.index), (SIZE.0, SIZE.1, unit.index));
            let off = frame.rgb().iter().zip(expected.rgb()).filter(|(a, b)| a != b).count();
            assert_eq!(off, 0, "unit {i} differs from the software decoder's picture");
            brightness.push(frame.rgb()[(180 * SIZE.0 + 100) * 3]);
        }
        assert!(brightness.windows(2).all(|p| p[0] < p[1]), "every picture is brighter: {brightness:?}");
        decoder.reset();
        assert!(matches!(decoder.decode(&units[3], true), Err(DecodeError::NeedKey)));
        assert!(matches!(decoder.decode(&units[0], false), Ok(Output::Skipped)));
        assert!(matches!(decoder.decode(&units[1], true), Ok(Output::Picture(_))));
    }

    /// Prints what a 1080p picture costs with each decoder, in ms: a moving, detailed picture and a still one, fed
    /// 60 times a second. The hardware's stays on the GPU; the software's is RGB. Run with `--release -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement"]
    fn cost_of_a_1080p_picture() {
        const SIZE: (usize, usize) = (1920, 1080);
        const COUNT: usize = 180;
        for moving in [true, false] {
            let config = EncoderConfig::new()
                .max_frame_rate(FrameRate::from_hz(60.0))
                .bitrate(BitRate::from_bps(15_000_000))
                .skip_frames(false);
            let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), config).unwrap();
            let units: Vec<AccessUnit> = (0..COUNT)
                .map(|i| {
                    let mut yuv = vec![128u8; SIZE.0 * SIZE.1 * 3 / 2];
                    let shift = if moving { i * 7 } else { 0 };
                    for (y, row) in yuv[..SIZE.0 * SIZE.1].chunks_mut(SIZE.0).enumerate() {
                        for (x, p) in row.iter_mut().enumerate() {
                            let (x, y) = ((x + shift) / 3, (y + shift / 2) / 3);
                            *p = 40 + (((x * 31) ^ (y * 17) ^ ((x * y) >> 4)) % 160) as u8;
                        }
                    }
                    let data = encoder.encode(&YUVBuffer::from_vec(yuv, SIZE.0, SIZE.1)).unwrap().to_vec();
                    AccessUnit { index: i as u16, queued: Instant::now(), data }
                })
                .collect();
            let report = |what: &str, mut ms: Vec<f64>| {
                ms.sort_by(f64::total_cmp);
                let (n, mean) = (ms.len(), ms.iter().sum::<f64>() / ms.len() as f64);
                println!("moving={moving} {what}: mean {mean:.1}, p50 {:.1}, p95 {:.1}", ms[n / 2], ms[n * 95 / 100]);
            };
            // runs `f` for each unit at the stream's pace
            let paced = |f: &mut dyn FnMut(&AccessUnit)| {
                let start = Instant::now();
                for (i, unit) in units.iter().enumerate() {
                    let due = std::time::Duration::from_micros(16_667 * i as u64);
                    std::thread::sleep(due.saturating_sub(start.elapsed()));
                    f(unit);
                }
            };
            for entry in decoders_for(VideoCodec::H264, Decoded::Yuv8) {
                let Some(mut decoder) = (entry.make)(&setup()) else { continue };
                let mut ms = Vec::new();
                paced(&mut |unit| {
                    let t = Instant::now();
                    if let Ok(Output::Picture(f)) = decoder.decode(unit, true) {
                        ms.push(t.elapsed().as_secs_f64() * 1000.0);
                        decoder.recycle(f);
                    }
                });
                report(entry.name, ms);
            }
        }
    }

    /// A computer whose GPU decodes 10-bit H.265 is offered it, unless the HEVC Video Extensions are missing (then
    /// 8-bit is not offered either).
    #[test]
    fn hdr_is_offered_where_the_gpu_decodes_it() {
        let ten_bit = super::super::gpu::Gpu::decoding(&transform::H265_10BIT).is_ok();
        assert_eq!(VideoCodec::H265Hdr.available(), ten_bit && VideoCodec::H265.available());
    }

    #[test]
    fn key_frames_are_told_by_their_nal_type() {
        let types: Vec<u8> = nal_types(&[0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65]).collect();
        assert_eq!(types, [0x67, 0x68, 0x65]);
    }
}

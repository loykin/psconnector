//! HDR10 (PQ, BT.2020) pictures passed through from the H.265 HDR stream: the colour math, and 8-bit SDR
//! RGB from them for macros, OCR and screenshots. The window does the same math on the GPU (and maps to the
//! display's own headroom instead of SDR).

use rayon::prelude::*;

/// SDR reference white in nits (ITU-R BT.2408): this many nits become 1.0.
pub const SDR_WHITE_NITS: f32 = 203.0;

/// Linear BT.2020 to linear BT.709 / sRGB primaries (row-major).
pub const BT2020_TO_BT709: [[f32; 3]; 3] =
    [[1.6605, -0.5876, -0.0728], [-0.1246, 1.1329, -0.0083], [-0.0182, -0.1006, 1.1187]];

/// PQ (SMPTE ST 2084) signal 0..1 to nits.
pub fn pq_to_nits(e: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let p = e.clamp(0.0, 1.0).powf(1.0 / M2);
    10000.0 * ((p - C1).max(0.0) / (C2 - C3 * p)).powf(1.0 / M1)
}

/// One pixel of 10-bit video-range BT.2020 YCbCr (PQ) to linear BT.709 light, 1.0 = SDR white. Values can
/// exceed 1 (highlights) or go below 0 (colours outside BT.709).
pub fn ycbcr_to_linear(y: u16, cb: u16, cr: u16) -> [f32; 3] {
    let y = (f32::from(y) - 64.0) / 876.0;
    let cb = (f32::from(cb) - 512.0) / 896.0;
    let cr = (f32::from(cr) - 512.0) / 896.0;
    // BT.2020 non-constant luminance
    let rgb = [y + 1.4746 * cr, y - 0.164_55 * cb - 0.571_35 * cr, y + 1.8814 * cb];
    let lin = rgb.map(|c| pq_to_nits(c) / SDR_WHITE_NITS);
    BT2020_TO_BT709.map(|row| row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2])
}

/// Brings light above `knee` smoothly under `peak` (both relative to SDR white), keeping hue: the curve is
/// applied to the brightest channel and the others are scaled with it.
pub fn tone_map(rgb: [f32; 3], knee: f32, peak: f32) -> [f32; 3] {
    let m = rgb[0].max(rgb[1]).max(rgb[2]);
    if m <= knee || peak <= knee {
        return rgb;
    }
    let span = peak - knee;
    let mapped = knee + span * (1.0 - (-(m - knee) / span).exp());
    rgb.map(|c| c * mapped / m)
}

fn srgb_encode(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let e = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (e * 255.0).round() as u8
}

/// 4:2:0 planes of 16-bit samples holding 10-bit values in their high bits (`x420`), strides in bytes,
/// to 8-bit SDR RGB.
#[allow(clippy::too_many_arguments)]
pub(crate) fn hdr10_to_sdr_rgb(y: &[u8], ys: usize, uv: &[u8], uvs: usize, w: usize, h: usize, out: &mut [u8]) {
    let sample = |plane: &[u8], i: usize| u16::from_ne_bytes([plane[i], plane[i + 1]]) >> 6;
    out.par_chunks_exact_mut(w * 3).take(h).enumerate().for_each(|(row, line)| {
        for x in 0..w {
            let yv = sample(y, row * ys + x * 2);
            let c = (row / 2) * uvs + (x / 2) * 4;
            let (cb, cr) = (sample(uv, c), sample(uv, c + 2));
            let rgb = tone_map(ycbcr_to_linear(yv, cb, cr), 0.6, 1.0);
            line[x * 3..x * 3 + 3].copy_from_slice(&rgb.map(srgb_encode));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pq_reference_points() {
        assert!(pq_to_nits(0.0).abs() < 1e-3);
        assert!((pq_to_nits(1.0) - 10000.0).abs() < 1.0);
        // 0.58 is about 203 nits (BT.2408 reference white)
        assert!((pq_to_nits(0.5807) - 203.0).abs() < 2.0, "{}", pq_to_nits(0.5807));
    }

    #[test]
    fn reference_white_is_one() {
        // Y at PQ 0.5807, neutral chroma
        let y = (0.5807 * 876.0 + 64.0_f32).round() as u16;
        let rgb = ycbcr_to_linear(y, 512, 512);
        for c in rgb {
            assert!((c - 1.0).abs() < 0.02, "{rgb:?}");
        }
    }

    #[test]
    fn tone_map_keeps_low_values_and_stays_under_peak() {
        assert_eq!(tone_map([0.3, 0.5, 0.2], 0.6, 1.0), [0.3, 0.5, 0.2]);
        let m = tone_map([40.0, 20.0, 10.0], 0.6, 1.0);
        assert!(m[0] <= 1.0 && m[0] > 0.95, "{m:?}");
        // hue kept: same ratios
        assert!((m[1] / m[0] - 0.5).abs() < 1e-5);
    }
}

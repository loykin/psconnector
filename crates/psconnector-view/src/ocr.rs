//! Text recognition on a cropped frame.
//!
//! The recognition itself is the system's (`platform::text`: Vision on macOS; not available elsewhere yet).

use psconnector::Frame;

/// Crops `region` = [x, y, w, h] (frame pixels) from the frame and scales it by `scale` (bilinear).
pub fn crop_scale(f: &Frame, region: [u32; 4], scale: f32) -> (usize, usize, Vec<u8>) {
    let [x, y, w, h] = region.map(|v| v as usize);
    let x = x.min(f.width.saturating_sub(1));
    let y = y.min(f.height.saturating_sub(1));
    let w = w.clamp(1, f.width - x);
    let h = h.clamp(1, f.height - y);
    let scale = scale.clamp(0.1, 8.0);
    let ow = ((w as f32 * scale).round() as usize).max(1);
    let oh = ((h as f32 * scale).round() as usize).max(1);
    let mut out = vec![0u8; ow * oh * 3];
    let px = |sx: usize, sy: usize, c: usize| f.rgb()[((y + sy) * f.width + x + sx) * 3 + c] as f32;
    for oy in 0..oh {
        let fy = ((oy as f32 + 0.5) / scale - 0.5).clamp(0.0, (h - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy.fract());
        let y1 = (y0 + 1).min(h - 1);
        for ox in 0..ow {
            let fx = ((ox as f32 + 0.5) / scale - 0.5).clamp(0.0, (w - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx.fract());
            let x1 = (x0 + 1).min(w - 1);
            for c in 0..3 {
                let top = px(x0, y0, c) * (1.0 - tx) + px(x1, y0, c) * tx;
                let bottom = px(x0, y1, c) * (1.0 - tx) + px(x1, y1, c) * tx;
                out[(oy * ow + ox) * 3 + c] = (top * (1.0 - ty) + bottom * ty).round() as u8;
            }
        }
    }
    (ow, oh, out)
}

/// Recognized lines of text in a PNG image (where the system has text recognition).
pub fn read_text(png: &[u8]) -> Result<Vec<String>, String> {
    crate::platform::text::read_text(png)
}

//! Stick positions from a local pad, sent only when they move, so an idle pad does not override a macro's
//! stick commands. Shared by every driver.

/// Stick values inside this radius count as centered (pads rest slightly off zero).
const DEAD_ZONE: f32 = 0.08;
/// Smallest stick change worth sending.
const STEP: f32 = 0.01;

/// Current stick position from the pad, and what was last sent to the PS5.
#[derive(Default)]
pub(crate) struct Sticks {
    raw: [f32; 4],
    sent: [f32; 4],
}

impl Sticks {
    /// Sets one axis: 0/1 left x/y, 2/3 right x/y, y pointing down as the PS5 expects.
    pub(crate) fn set_raw(&mut self, i: usize, v: f32) {
        self.raw[i] = v;
    }

    /// Dead-zoned position of one stick if it changed enough since the last send.
    pub(crate) fn changed(&mut self, right: bool) -> Option<(f32, f32)> {
        let i = if right { 2 } else { 0 };
        let (x, y) = (self.raw[i], self.raw[i + 1]);
        let (x, y) = if x.hypot(y) < DEAD_ZONE { (0.0, 0.0) } else { (x, y) };
        let [sx, sy] = [self.sent[i], self.sent[i + 1]];
        let centered_now = x == 0.0 && y == 0.0 && (sx != 0.0 || sy != 0.0);
        if (x - sx).abs() < STEP && (y - sy).abs() < STEP && !centered_now {
            return None;
        }
        self.sent[i] = x;
        self.sent[i + 1] = y;
        Some((x, y))
    }
}

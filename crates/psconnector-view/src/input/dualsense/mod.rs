//! A DualSense connected to this computer, through its own HID reports (and on USB its audio device):
//!
//! - in: touchpad fingers, motion sensors, and on Bluetooth the buttons (`device`, `touch`, `motion`,
//!   `buttons`)
//! - out: the console's adaptive trigger effects, light bar, player LEDs and rumble (`report`), and its
//!   haptics (`haptics`)
//!
//! [`DualSense`] is the [`PadOutput`](super::PadOutput) the session talks to; the device thread writes
//! what changed to the pad.

mod buttons;
mod device;
mod haptics;
mod motion;
mod report;
mod touch;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use psconnector::{Client, PadFeedback};

use report::Output;

/// How the pad is connected, as the device thread last saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    None,
    Usb,
    Bluetooth,
}

/// What the pad should show, whether it changed since the device thread last wrote it, and how the pad is
/// connected (haptics play differently over USB).
#[derive(Default)]
struct OutputState {
    state: Mutex<(Output, bool)>,
    link: AtomicU8,
    /// Haptic samples waiting to go out over Bluetooth (signed 8-bit, stereo interleaved, 3000 Hz)
    bt_haptics: Mutex<HapticQueue>,
}

/// Bluetooth haptics: filled by the haptics thread, emptied a report (32 frames) at a time by the device
/// thread every 10.67 ms. Playback starts once PREFILL is in (so network jitter does not make it stutter)
/// and a queue that grew past MAX drops its oldest samples back to PREFILL (so it does not lag behind).
#[derive(Default)]
struct HapticQueue {
    samples: VecDeque<i8>,
    playing: bool,
}

impl HapticQueue {
    /// 32 ms and 96 ms of stereo samples at 3000 Hz (chiaki-ng's values).
    const PREFILL: usize = 2 * 96;
    const MAX: usize = 2 * 288;

    fn push(&mut self, pcm: &[i16]) {
        // 16-bit to signed 8-bit as chiaki-ng does it (dividing, so negatives round towards zero)
        self.samples.extend(pcm.iter().map(|&s| (i32::from(s) / 256).clamp(-128, 127) as i8));
        if self.samples.len() > Self::MAX {
            let excess = self.samples.len() - Self::PREFILL;
            self.samples.drain(..excess);
        }
    }

    /// The next report's frames, or None while filling up (or when there is nothing to play).
    fn take(&mut self) -> Option<[i8; report::HAPTIC_FRAMES * 2]> {
        let block = report::HAPTIC_FRAMES * 2;
        if !self.playing {
            if self.samples.len() < Self::PREFILL {
                return None;
            }
            self.playing = true;
        }
        if self.samples.is_empty() {
            self.playing = false;
            return None;
        }
        // a partial last block is padded with silence
        let mut out = [0i8; report::HAPTIC_FRAMES * 2];
        for (slot, s) in out.iter_mut().zip(self.samples.drain(..block.min(self.samples.len()))) {
            *slot = s;
        }
        Some(out)
    }
}

impl OutputState {
    fn set_link(&self, link: Link) {
        self.link.store(link as u8, Ordering::Relaxed);
    }

    fn link(&self) -> Link {
        match self.link.load(Ordering::Relaxed) {
            1 => Link::Usb,
            2 => Link::Bluetooth,
            _ => Link::None,
        }
    }

    /// Takes in one message from the console; returns whether it changed what the pad shows.
    fn apply(&self, f: &PadFeedback) -> bool {
        let mut st = self.state.lock().unwrap();
        let before = st.0.clone();
        let o = &mut st.0;
        match f {
            PadFeedback::TriggerEffects { left_mode, right_mode, left, right } => {
                let mut l = [0u8; 11];
                let mut r = [0u8; 11];
                (l[0], r[0]) = (*left_mode, *right_mode);
                l[1..].copy_from_slice(left);
                r[1..].copy_from_slice(right);
                o.triggers = Some([l, r]);
            }
            PadFeedback::PadInfo { player, light_bar, .. } => {
                o.light_bar = Some(*light_bar);
                o.player = Some(*player);
            }
            PadFeedback::Rumble { left, right } => o.rumble = Some((*left, *right)),
        }
        let changed = st.0 != before;
        st.1 |= changed;
        changed
    }

    /// Triggers and motors off, LEDs back to the pad.
    fn reset(&self) {
        let mut st = self.state.lock().unwrap();
        let off = [report::TRIGGER_OFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        st.0 = Output { triggers: Some([off, off]), light_bar: None, player: None, rumble: Some((0, 0)) };
        st.1 = true;
    }

    fn push_bt_haptics(&self, pcm: &[i16]) {
        self.bt_haptics.lock().unwrap().push(pcm);
    }

    fn take_bt_haptics(&self) -> Option<[i8; report::HAPTIC_FRAMES * 2]> {
        self.bt_haptics.lock().unwrap().take()
    }

    fn clear_bt_haptics(&self) {
        *self.bt_haptics.lock().unwrap() = HapticQueue::default();
    }

    /// Leaves the actuators to the haptics audio: a report that sets the motors (even to 0) puts them in
    /// rumble mode, which mutes haptics played on the pad's audio device.
    fn release_rumble(&self) {
        let mut st = self.state.lock().unwrap();
        if st.0.rumble.take().is_some() {
            st.1 = true;
        }
    }

    /// The output to write, if it changed.
    fn take(&self) -> Option<Output> {
        let mut st = self.state.lock().unwrap();
        std::mem::take(&mut st.1).then(|| st.0.clone())
    }
}

/// A local DualSense: reads its extra input for the session and plays the console's output on it.
pub(crate) struct DualSense {
    out: Arc<OutputState>,
}

impl DualSense {
    /// Starts the device thread (it waits for a pad to be connected). `client` gives the current
    /// connection (None: not connected, input is dropped).
    pub(crate) fn spawn(
        client: impl Fn() -> Option<Arc<Client>> + Send + 'static,
        recorder: Arc<crate::macros::record::Recorder>,
    ) -> Arc<Self> {
        let out = Arc::new(OutputState::default());
        device::spawn(client, recorder, out.clone());
        Arc::new(Self { out })
    }
}

impl super::PadOutput for DualSense {
    fn feedback(&self, f: &PadFeedback) -> bool {
        self.out.apply(f)
    }

    fn haptics(&self, rx: std::sync::mpsc::Receiver<Vec<i16>>) {
        haptics::run(rx, &self.out);
    }

    fn reset(&self) {
        self.out.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_are_written() {
        let out = OutputState::default();
        let info = PadFeedback::PadInfo {
            player: 0,
            light_bar: [0, 0, 255],
            motion_reset: true,
            haptic_intensity: 1,
            trigger_intensity: 1,
        };
        assert!(out.apply(&info));
        assert!(out.take().is_some());
        assert!(!out.apply(&info), "the same again");
        assert!(out.take().is_none());
    }

    #[test]
    fn bluetooth_haptics_wait_for_the_prefill_then_play_a_report_at_a_time() {
        let mut q = HapticQueue::default();
        q.push(&[256; 2 * 60]); // 60 frames: under the 96-frame prefill
        assert!(q.take().is_none());
        q.push(&[-512; 2 * 40]);
        let first = q.take().unwrap();
        assert_eq!((first[0], first[63]), (1, 1));
        let second = q.take().unwrap();
        assert_eq!((second[55], second[56]), (1, -2), "the second push follows the first");
        assert_eq!(q.take().unwrap()[63], -2);
        let last = q.take().unwrap();
        assert_eq!((last[7], last[8]), (-2, 0), "a partial last block is padded with silence");
        assert!(q.take().is_none(), "empty: stops until the prefill is in again");
        q.push(&[0; 2 * 500]);
        assert_eq!(q.samples.len(), HapticQueue::PREFILL, "too far behind: back to the prefill");
    }

    #[test]
    fn releasing_rumble_leaves_the_motors_out_of_the_report() {
        let out = OutputState::default();
        out.apply(&PadFeedback::Rumble { left: 0, right: 0 });
        out.take();
        out.release_rumble();
        assert_eq!(out.take().map(|o| o.rumble), Some(None), "written again, without motors");
        out.release_rumble();
        assert!(out.take().is_none(), "nothing left to change");
    }

    #[test]
    fn reset_turns_triggers_and_motors_off() {
        let out = OutputState::default();
        out.reset();
        let o = out.take().unwrap();
        assert_eq!(o.rumble, Some((0, 0)));
        assert_eq!(o.triggers.map(|[l, r]| (l[0], r[0])), Some((report::TRIGGER_OFF, report::TRIGGER_OFF)));
        assert_eq!(o.light_bar, None, "the light bar goes back to the pad");
    }
}

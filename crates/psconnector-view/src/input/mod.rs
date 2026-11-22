//! The game controller connected to this computer: its input goes to the PS5 (`pad` through gilrs for any
//! pad, `dualsense` for what only a DualSense has), and what the PS5 sends back for the controller goes to
//! it through a [`PadOutput`].

pub(crate) mod dualsense;
pub(crate) mod pad;

use psconnector::PadFeedback;

/// Where the console's output for the controller goes. A session hands everything here; which pad (if any)
/// plays it, and how, is up to the implementation.
pub(crate) trait PadOutput: Send + Sync {
    /// Rumble, adaptive trigger effects, light bar and player number from the console. Returns whether it
    /// changed what the pad shows (for logging).
    fn feedback(&self, f: &PadFeedback) -> bool;

    /// Plays one session's haptic stream (16-bit stereo PCM at 3000 Hz chunks) until it ends. Blocks: the
    /// caller gives it a thread.
    fn haptics(&self, rx: std::sync::mpsc::Receiver<Vec<i16>>);

    /// The session ended: nothing left running on the pad (trigger resistance, rumble).
    fn reset(&self);

    /// How haptics play over Bluetooth (None: the pad is not one that has the choice, or not on Bluetooth).
    fn bt_vibration(&self) -> Option<dualsense::BtVibration> {
        None
    }

    fn set_bt_vibration(&self, _: dualsense::BtVibration) {}
}

/// No local pad (`--no-pad`): the console's output is dropped.
pub(crate) struct NoPad;

impl PadOutput for NoPad {
    fn feedback(&self, _: &PadFeedback) -> bool {
        false
    }

    fn haptics(&self, rx: std::sync::mpsc::Receiver<Vec<i16>>) {
        while rx.recv().is_ok() {}
    }

    fn reset(&self) {}
}

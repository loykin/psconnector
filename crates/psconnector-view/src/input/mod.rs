//! Game controllers connected to this computer. Each kind is a driver (`drivers/`) behind the same
//! interface: what it sends to the PS5, and where the console's output for the controller goes
//! ([`PadOutput`]). `registry` starts the drivers; nothing else knows which ones there are.
//!
//! `generic` (SDL) reads any pad. One that SDL cannot read, or that can do more than a plain gamepad, has a driver of
//! its own, which reads all of it (`dualsense`: touchpad, motion, haptics, trigger effects).
//!
//! Buttons, triggers and sticks go through [`pads`], where the player's choice of buttons is applied.

pub(crate) mod drivers;
pub(crate) mod labels;
pub(crate) mod pads;
pub(crate) mod registry;
pub(crate) mod sticks;

use std::sync::Arc;

use psconnector::{Client, PadFeedback};

use crate::macros::record::Recorder;

/// What a driver is given when it starts.
pub(crate) struct DriverContext {
    /// The current connection (it changes when the viewer reconnects; None: not connected, input is dropped)
    pub(crate) client: Arc<dyn Fn() -> Option<Arc<Client>> + Send + Sync>,
    /// Takes the buttons, triggers and sticks of every pad
    pub(crate) pads: Arc<pads::Pads>,
    /// Everything sent while Record is on is also handed here
    pub(crate) recorder: Arc<Recorder>,
}

/// One kind of controller.
pub(crate) trait ControllerDriver: Sync {
    /// For the log.
    fn name(&self) -> &'static str;

    /// Starts the driver for the whole program (it waits for its pads to be connected). Returns where the
    /// console's output for its pads goes, if it plays any.
    fn start(&self, ctx: &DriverContext) -> Option<Arc<dyn PadOutput>>;
}

/// A setting only some pads have (the DualSense's vibration over Bluetooth, say). The window lists them
/// without knowing what they are.
pub(crate) struct Setting {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) choices: &'static [Choice],
    /// The chosen value (one of `choices`)
    pub(crate) value: &'static str,
}

pub(crate) struct Choice {
    pub(crate) value: &'static str,
    pub(crate) label: &'static str,
    /// One line on what it does
    pub(crate) hint: &'static str,
}

/// A pad's battery, as it last reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Battery {
    pub(crate) percent: u8,
    pub(crate) charging: bool,
}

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

    /// Settings the connected pad has right now.
    fn settings(&self) -> Vec<Setting> {
        Vec::new()
    }

    /// Changes one of [`settings`](Self::settings) (and keeps it for next time).
    fn set_setting(&self, _id: &str, _value: &str) {}

    /// The battery of the pad with this name (the one the window shows), if this driver reads it.
    fn battery(&self, _pad_name: &str) -> Option<Battery> {
        None
    }
}

/// No local pad (`--no-pad`), or none that plays the console's output: it is dropped.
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

/// Several drivers' outputs as one: feedback, reset and settings go to all of them, the haptic stream to
/// the first (it is one stream, played on one pad).
pub(crate) struct AllOutputs(pub(crate) Vec<Arc<dyn PadOutput>>);

impl PadOutput for AllOutputs {
    fn feedback(&self, f: &PadFeedback) -> bool {
        self.0.iter().fold(false, |changed, o| o.feedback(f) | changed)
    }

    fn haptics(&self, rx: std::sync::mpsc::Receiver<Vec<i16>>) {
        match self.0.first() {
            Some(o) => o.haptics(rx),
            None => NoPad.haptics(rx),
        }
    }

    fn reset(&self) {
        for o in &self.0 {
            o.reset();
        }
    }

    fn settings(&self) -> Vec<Setting> {
        self.0.iter().flat_map(|o| o.settings()).collect()
    }

    fn set_setting(&self, id: &str, value: &str) {
        for o in &self.0 {
            o.set_setting(id, value);
        }
    }

    fn battery(&self, pad_name: &str) -> Option<Battery> {
        self.0.iter().find_map(|o| o.battery(pad_name))
    }
}

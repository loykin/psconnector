//! A DualSense connected to this computer, through its own HID reports (and on USB its audio device):
//!
//! - in: buttons, touchpad fingers, motion sensors and the battery (`device`, `touch`,
//!   `motion`, `battery`, `buttons`)
//! - out: the console's adaptive trigger effects, light bar, player LEDs and rumble (`report`), and its
//!   haptics (`haptics`)
//!
//! [`DualSense`] is the [`PadOutput`](crate::input::PadOutput) the session talks to; the device thread writes
//! what changed to the pad.

mod battery;
mod buttons;
mod device;
mod haptics;
mod motion;
mod report;
mod touch;

pub(super) use device::IDS;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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
    state: Mutex<Wanted>,
    link: AtomicU8,
    /// The pad's battery (None: no pad, or not known)
    battery: Mutex<Option<crate::input::Battery>>,
    bt_detailed: AtomicBool,
    /// Haptic samples waiting to go out over Bluetooth (signed 8-bit, stereo interleaved, 3000 Hz)
    bt_haptics: Mutex<HapticQueue>,
    /// wakes the writer thread: something to write
    work: (Mutex<bool>, Condvar),
}

/// How long a change of the rumble can wait after the last report over Bluetooth. The link carries a report every
/// 15 ms at best, both ways: one for every step of a rumble that fades makes the next hit late, and the buttons too.
/// What a hand notices goes out at once: a start, a stop, and getting stronger.
const SMALL_CHANGE_WAITS: Duration = Duration::from_millis(50);
const FADING_WAITS: Duration = Duration::from_millis(30);

fn can_wait(old: (u8, u8), new: (u8, u8)) -> Duration {
    let motors = [(old.0, new.0), (old.1, new.1)];
    let small = |(a, b): (u8, u8)| u32::from(a.abs_diff(b)) * 6 <= u32::from(a.max(b)).max(36);
    if motors.iter().any(|(a, b)| (*a == 0) != (*b == 0)) {
        Duration::ZERO
    } else if motors.into_iter().all(small) {
        SMALL_CHANGE_WAITS
    } else if motors.into_iter().all(|m| m.1 <= m.0 || small(m)) {
        FADING_WAITS
    } else {
        Duration::ZERO
    }
}

/// What the console wants the pad to show, and what the pad was last told.
#[derive(Default)]
struct Wanted {
    /// (its rumble is made from the fields below when it is written)
    now: Output,
    written: Output,
    /// When the first thing came that the pad was not told yet
    since: Option<Instant>,
    /// When the pad was last told something
    told: Option<Instant>,
    /// Small changes that waited, for the log
    held: u32,
    /// The console's own rumble
    rumble: (u8, u8),
    /// Rumble made from the haptics waveform, and the strongest since the last report: a report that could
    /// only go out after a short effect still has it
    haptic: (u8, u8),
    haptic_since: Option<Instant>,
    peak: (u8, u8),
    /// The actuators stay motors, even at rest: the waveform does not go to the pad
    motors: bool,
}

impl Wanted {
    fn strongest(&self) -> (u8, u8) {
        (self.rumble.0.max(self.peak.0), self.rumble.1.max(self.peak.1))
    }

    /// Whether the rumble is the only news, and not worth a report of its own yet.
    fn may_wait(&self, rumble: (u8, u8)) -> bool {
        let Some(old) = self.written.rumble else { return false };
        let (now, was) = (&self.now, &self.written);
        let rest = |o: &Output| (o.triggers, o.light_bar, o.player, o.power);
        old != rumble && rest(now) == rest(was) && self.told.is_some_and(|t| t.elapsed() < can_wait(old, rumble))
    }
}

/// How the console's haptics play over Bluetooth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum BtVibration {
    /// As rumble that follows the waveform's strength, in the report that has the trigger effects. Reports
    /// can be as slow as one every 15 ms (macOS with a few Bluetooth input devices) and it still keeps up.
    #[default]
    Simple,
    /// The waveform itself, in reports of its own: it needs 94 a second, or parts of it are lost.
    Detailed,
}

impl BtVibration {
    const KEY: &str = "bt_vibration";

    fn name(self) -> &'static str {
        match self {
            Self::Simple => "simple",
            Self::Detailed => "detailed",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "simple" => Some(Self::Simple),
            "detailed" => Some(Self::Detailed),
            _ => None,
        }
    }

    fn saved() -> Self {
        let saved = psconnector_protocol::settings::get(Self::KEY);
        saved.as_ref().and_then(|v| v.as_str()).and_then(Self::from_name).unwrap_or_default()
    }

    fn save(self) {
        psconnector_protocol::settings::set(Self::KEY, self.name().into());
    }
}

/// Bluetooth haptics: filled by the haptics thread, emptied a report (32 frames) at a time by the device
/// thread every 10.67 ms. Playback starts once PREFILL is in (so network jitter does not make it stutter),
/// or when samples have waited PREFILL_TIME (an effect shorter than that has nothing more coming), and a
/// queue that grew past MAX drops its oldest samples back to PREFILL (so it does not lag behind).
#[derive(Default)]
struct HapticQueue {
    samples: VecDeque<i8>,
    playing: bool,
    /// when the first sample waiting to be played came in
    waiting_since: Option<Instant>,
    stats: HapticStats,
}

/// Since the last report in the log.
#[derive(Default)]
struct HapticStats {
    /// samples taken in, and those dropped because the queue was too long
    samples: usize,
    dropped: usize,
    /// playback starts with the prefill in, and starts because a short effect had waited long enough
    starts: u32,
    short_starts: u32,
    /// silent blocks, which need no report
    silent: u32,
}

/// One report's worth (10.67 ms) of haptics.
enum Block {
    Loud([i8; report::HAPTIC_FRAMES * 2]),
    /// Nothing to feel: takes its time, but no report (macOS writes only about 32 of the 94 reports a
    /// second this stream would need over Bluetooth, so none is spent on silence).
    Silent,
}

impl HapticQueue {
    /// 32 ms and 96 ms of stereo samples at 3000 Hz (chiaki-ng's values).
    const PREFILL: usize = 2 * 96;
    const MAX: usize = 2 * 288;
    const PREFILL_TIME: Duration = Duration::from_millis(32);

    fn push(&mut self, pcm: &[i16], now: Instant) {
        self.stats.samples += pcm.len();
        if !pcm.is_empty() {
            self.waiting_since.get_or_insert(now);
        }
        // 16-bit to signed 8-bit as chiaki-ng does it (dividing, so negatives round towards zero)
        self.samples.extend(pcm.iter().map(|&s| (i32::from(s) / 256).clamp(-128, 127) as i8));
        if self.samples.len() > Self::MAX {
            let excess = self.samples.len() - Self::PREFILL;
            self.samples.drain(..excess);
            self.stats.dropped += excess;
        }
    }

    /// The next report's frames, or None while filling up (or when there is nothing to play).
    fn take(&mut self, now: Instant) -> Option<Block> {
        let block = report::HAPTIC_FRAMES * 2;
        if self.samples.is_empty() {
            self.playing = false;
            self.waiting_since = None;
            return None;
        }
        if !self.playing {
            let full = self.samples.len() >= Self::PREFILL;
            let waited = self.waiting_since.is_some_and(|t| now.duration_since(t) >= Self::PREFILL_TIME);
            if !full && !waited {
                return None;
            }
            self.playing = true;
            if full {
                self.stats.starts += 1;
            } else {
                self.stats.short_starts += 1;
            }
        }
        // a partial last block is padded with silence
        let mut out = [0i8; report::HAPTIC_FRAMES * 2];
        for (slot, s) in out.iter_mut().zip(self.samples.drain(..block.min(self.samples.len()))) {
            *slot = s;
        }
        if out.iter().all(|&s| s == 0) {
            self.stats.silent += 1;
            return Some(Block::Silent);
        }
        Some(Block::Loud(out))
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

    fn bt_vibration(&self) -> BtVibration {
        if self.bt_detailed.load(Ordering::Relaxed) { BtVibration::Detailed } else { BtVibration::Simple }
    }

    fn set_bt_vibration(&self, v: BtVibration) {
        self.bt_detailed.store(v == BtVibration::Detailed, Ordering::Relaxed);
    }

    /// Takes in one message from the console; returns whether it changed what the pad shows.
    fn apply(&self, f: &PadFeedback) -> bool {
        let mut st = self.state.lock().unwrap();
        let before = (st.now.clone(), st.rumble);
        let o = &mut st.now;
        match f {
            PadFeedback::TriggerEffects { left_mode, right_mode, left, right } => {
                let mut l = [0u8; 11];
                let mut r = [0u8; 11];
                (l[0], r[0]) = (*left_mode, *right_mode);
                l[1..].copy_from_slice(left);
                r[1..].copy_from_slice(right);
                o.triggers = Some([l, r]);
            }
            PadFeedback::PadInfo { player, light_bar, haptic_intensity, trigger_intensity, .. } => {
                o.light_bar = Some(*light_bar);
                o.player = Some(*player);
                let power = report::power_level(*haptic_intensity, *trigger_intensity);
                if o.power.replace(power) != Some(power) {
                    log::info!(
                        "pad strength set on the console: vibration {haptic_intensity}, triggers {trigger_intensity} \
                         (0 off, 1 strong, 2 medium, 3 weak)"
                    );
                }
            }
            PadFeedback::Rumble { left, right } => st.rumble = (*left, *right),
        }
        let changed = (&st.now, st.rumble) != (&before.0, before.1);
        if changed {
            st.since.get_or_insert_with(Instant::now);
        }
        drop(st);
        if changed {
            self.wake();
        }
        changed
    }

    fn wake(&self) {
        *self.work.0.lock().unwrap() = true;
        self.work.1.notify_one();
    }

    /// Waits until there may be something to write, at most `timeout`.
    fn wait(&self, timeout: Duration) {
        let guard = self.work.0.lock().unwrap();
        let (mut ready, _) = self.work.1.wait_timeout_while(guard, timeout, |ready| !*ready).unwrap();
        *ready = false;
    }

    /// Triggers and motors off, LEDs back to the pad.
    fn reset(&self) {
        let mut st = self.state.lock().unwrap();
        let off = [report::TRIGGER_OFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        st.now = Output { triggers: Some([off, off]), ..Output::default() };
        (st.rumble, st.haptic, st.peak) = ((0, 0), (0, 0), (0, 0));
        drop(st);
        self.wake();
    }

    fn push_bt_haptics(&self, pcm: &[i16]) {
        self.bt_haptics.lock().unwrap().push(pcm, Instant::now());
        self.wake();
    }

    fn take_bt_haptics(&self) -> Option<Block> {
        self.bt_haptics.lock().unwrap().take(Instant::now())
    }

    fn take_haptic_stats(&self) -> HapticStats {
        std::mem::take(&mut self.bt_haptics.lock().unwrap().stats)
    }

    fn take_held(&self) -> u32 {
        std::mem::take(&mut self.state.lock().unwrap().held)
    }

    fn clear_bt_haptics(&self) {
        *self.bt_haptics.lock().unwrap() = HapticQueue::default();
    }

    /// The haptics waveform as rumble (on top of the console's own).
    fn set_haptic_rumble(&self, (left, right): (u8, u8)) {
        let mut st = self.state.lock().unwrap();
        if st.haptic != (left, right) {
            let now = Instant::now();
            st.haptic_since = Some(now);
            st.since.get_or_insert(now);
        }
        st.haptic = (left, right);
        st.peak = (st.peak.0.max(left), st.peak.1.max(right));
        drop(st);
        self.wake();
    }

    /// No rumble from the waveform; `motors`: the actuators are motors from now on, else the waveform has
    /// them whenever the console's own rumble is off.
    fn release_rumble(&self, motors: bool) {
        let mut st = self.state.lock().unwrap();
        (st.motors, st.haptic, st.peak) = (motors, (0, 0), (0, 0));
        drop(st);
        self.wake();
    }

    /// A pad that was just opened knows nothing: everything goes out again.
    fn resend(&self) {
        self.state.lock().unwrap().written = Output::default();
    }

    /// What to write and since when, if anything changed: only the parts that did (writing an unchanged trigger effect
    /// starts it over), and the motors while they are used (see [`Output::rumble`]).
    fn take(&self) -> Option<(Output, Instant)> {
        let mut st = self.state.lock().unwrap();
        let mut rumble = st.strongest();
        if self.link() == Link::Bluetooth && st.may_wait(rumble) {
            // the peak was as good as written: what counts is what comes after it
            st.peak = st.haptic;
            rumble = st.strongest();
            if st.may_wait(rumble) {
                st.held += u32::from(st.since.take().is_some());
                return None;
            }
        }
        st.now.rumble = (st.motors || rumble != (0, 0)).then_some(rumble);
        let since = st.since.take().unwrap_or_else(Instant::now);
        if st.peak != st.haptic {
            // what comes after the peak has been waiting as well
            st.since = st.haptic_since;
        }
        st.peak = st.haptic;
        if st.now == st.written {
            return None;
        }
        let (now, old) = (&st.now, &st.written);
        let changed = Output {
            triggers: now.triggers.filter(|_| now.triggers != old.triggers),
            light_bar: now.light_bar.filter(|_| now.light_bar != old.light_bar),
            player: now.player.filter(|_| now.player != old.player),
            rumble: now.rumble,
            // in every report: it says nothing new to the pad, and leaves no report without anything in it
            // (the one that stops the motors)
            power: now.power,
        };
        st.written = st.now.clone();
        st.told = Some(Instant::now());
        Some((changed, since))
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
        client: impl Fn() -> Option<Arc<Client>> + Send + Sync + 'static,
        pads: Arc<crate::input::pads::Pads>,
        recorder: Arc<crate::macros::record::Recorder>,
    ) -> Arc<Self> {
        let out = Arc::new(OutputState::default());
        out.set_bt_vibration(BtVibration::saved());
        device::spawn(client, pads, recorder, out.clone());
        Arc::new(Self { out })
    }
}

/// A DualSense or DualSense Edge, through its own HID reports: buttons, touchpad, motion, haptics, trigger
/// effects, light bar. `generic` leaves it alone.
pub(crate) struct Driver;

impl crate::input::ControllerDriver for Driver {
    fn name(&self) -> &'static str {
        "DualSense"
    }

    fn start(&self, ctx: &crate::input::DriverContext) -> Option<Arc<dyn crate::input::PadOutput>> {
        let client = ctx.client.clone();
        Some(DualSense::spawn(move || client(), ctx.pads.clone(), ctx.recorder.clone()))
    }
}

impl crate::input::PadOutput for DualSense {
    fn feedback(&self, f: &PadFeedback) -> bool {
        self.out.apply(f)
    }

    fn haptics(&self, rx: std::sync::mpsc::Receiver<Vec<i16>>) {
        haptics::run(rx, &self.out);
    }

    fn reset(&self) {
        self.out.reset();
    }

    fn battery(&self, pad_name: &str) -> Option<crate::input::Battery> {
        // another kind of pad may be the one shown
        if pad_name.contains("DualSense") { *self.out.battery.lock().unwrap() } else { None }
    }

    fn settings(&self) -> Vec<crate::input::Setting> {
        use crate::input::{Choice, Setting};
        if self.out.link() != Link::Bluetooth {
            return Vec::new();
        }
        const CHOICES: &[Choice] = &[
            Choice { value: "simple", label: "Simple", hint: "Plain rumble, in step with the triggers" },
            Choice { value: "detailed", label: "Detailed", hint: "The game's own haptics; parts can be lost" },
        ];
        vec![Setting {
            id: BtVibration::KEY,
            label: "Vibration over Bluetooth",
            choices: CHOICES,
            value: self.out.bt_vibration().name(),
        }]
    }

    fn set_setting(&self, id: &str, value: &str) {
        if id == BtVibration::KEY
            && let Some(v) = BtVibration::from_name(value)
        {
            self.out.set_bt_vibration(v);
            v.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(out: &OutputState) -> Option<Output> {
        out.take().map(|(o, _)| o)
    }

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
        assert!(written(&out).is_some());
        assert!(!out.apply(&info), "the same again");
        assert!(written(&out).is_none());
    }

    #[test]
    fn bluetooth_haptics_wait_for_the_prefill_then_play_a_report_at_a_time() {
        let mut q = HapticQueue::default();
        let t = Instant::now();
        q.push(&[256; 2 * 60], t); // 60 frames: under the 96-frame prefill
        assert!(q.take(t).is_none());
        q.push(&[-512; 2 * 40], t);
        let take = |q: &mut HapticQueue| loud(q.take(t));
        let first = take(&mut q).unwrap();
        assert_eq!((first[0], first[63]), (1, 1));
        let second = take(&mut q).unwrap();
        assert_eq!((second[55], second[56]), (1, -2), "the second push follows the first");
        assert_eq!(take(&mut q).unwrap()[63], -2);
        let last = take(&mut q).unwrap();
        assert_eq!((last[7], last[8]), (-2, 0), "a partial last block is padded with silence");
        assert!(q.take(t).is_none(), "empty: stops until the prefill is in again");
        q.push(&[0; 2 * 500], t);
        assert_eq!(q.samples.len(), HapticQueue::PREFILL, "too far behind: back to the prefill");
    }

    fn loud(b: Option<Block>) -> Option<[i8; report::HAPTIC_FRAMES * 2]> {
        match b {
            Some(Block::Loud(b)) => Some(b),
            _ => None,
        }
    }

    #[test]
    fn silence_takes_its_time_but_no_report() {
        let mut q = HapticQueue::default();
        let t = Instant::now();
        q.push(&[200; 2 * 64], t); // under one step of the pad's 8 bits: nothing to feel
        q.push(&[2560; 2 * 32], t);
        assert!(matches!(q.take(t), Some(Block::Silent)));
        assert!(matches!(q.take(t), Some(Block::Silent)));
        assert_eq!(loud(q.take(t)).map(|b| b[0]), Some(10), "in its place after the silence");
        assert_eq!(q.stats.silent, 2);
    }

    #[test]
    fn an_effect_shorter_than_the_prefill_still_plays() {
        let mut q = HapticQueue::default();
        let t = Instant::now();
        q.push(&[256; 2 * 30], t); // 10 ms, and nothing after it
        assert!(q.take(t + Duration::from_millis(20)).is_none(), "more may still come");
        let block = loud(q.take(t + HapticQueue::PREFILL_TIME)).expect("plays once it has waited");
        assert_eq!((block[59], block[60]), (1, 0));
        assert!(q.take(t + Duration::from_millis(60)).is_none());
        // the next one waits from its own arrival
        let later = t + Duration::from_secs(1);
        q.push(&[256; 2 * 30], later);
        assert!(q.take(later + Duration::from_millis(5)).is_none());
        assert!(q.take(later + HapticQueue::PREFILL_TIME).is_some());
    }

    #[test]
    fn only_the_changed_parts_are_written_but_running_motors_always() {
        let out = OutputState::default();
        let effect = |m| PadFeedback::TriggerEffects { left_mode: m, right_mode: 5, left: [1; 10], right: [0; 10] };
        out.apply(&effect(0x21));
        assert!(written(&out).unwrap().triggers.is_some());
        out.apply(&PadFeedback::Rumble { left: 9, right: 0 });
        let o = written(&out).unwrap();
        assert_eq!((o.triggers, o.rumble), (None, Some((9, 0))), "the trigger effect is not started over");
        out.apply(&effect(0x26));
        let o = written(&out).unwrap();
        assert!(o.triggers.is_some());
        assert_eq!(o.rumble, Some((9, 0)), "a trigger change does not stop the motors");
        out.apply(&PadFeedback::Rumble { left: 0, right: 0 });
        assert_eq!(written(&out).map(|o| o.rumble), Some(None), "motors stop, haptics get the actuators back");
        assert!(written(&out).is_none());
        out.resend();
        assert!(written(&out).unwrap().triggers.is_some(), "a pad opened again gets the effect");
    }

    #[test]
    fn waveform_strength_rumbles_along_with_the_triggers() {
        let out = OutputState::default();
        out.release_rumble(true);
        assert_eq!(written(&out).unwrap().rumble, Some((0, 0)), "the motors take over, at rest");
        let effect = PadFeedback::TriggerEffects { left_mode: 0x21, right_mode: 5, left: [1; 10], right: [0; 10] };
        out.set_haptic_rumble((40, 0));
        out.apply(&effect);
        let o = written(&out).unwrap();
        assert_eq!((o.triggers.is_some(), o.rumble), (true, Some((40, 0))), "in one report");
        // a short effect between two reports
        out.set_haptic_rumble((200, 30));
        out.set_haptic_rumble((0, 0));
        assert_eq!(written(&out).unwrap().rumble, Some((200, 30)), "still felt");
        assert_eq!(written(&out).unwrap().rumble, Some((0, 0)), "then over");
        assert!(written(&out).is_none());
        // the console's own rumble, whichever is stronger
        out.apply(&PadFeedback::Rumble { left: 90, right: 10 });
        out.set_haptic_rumble((50, 50));
        assert_eq!(written(&out).unwrap().rumble, Some((90, 50)));
        out.apply(&PadFeedback::Rumble { left: 0, right: 0 });
        out.release_rumble(false);
        assert_eq!(written(&out).unwrap().rumble, None, "back to the waveform");
    }

    #[test]
    fn small_changes_wait_over_bluetooth() {
        let out = OutputState::default();
        out.set_link(Link::Bluetooth);
        out.release_rumble(true);
        let felt = |left| {
            out.set_haptic_rumble((left, 0));
            written(&out).map(|o| o.rumble.unwrap().0)
        };
        assert_eq!(felt(0), Some(0));
        assert_eq!(felt(3), Some(3), "a start, however weak");
        assert_eq!(felt(100), Some(100));
        assert_eq!((felt(105), felt(95)), (None, None));
        assert_eq!(felt(140), Some(140));
        assert_eq!(felt(145), None);
        assert_eq!(felt(0), Some(0), "a stop does not wait");
        assert!(written(&out).is_none());
        felt(100);
        felt(105);
        out.state.lock().unwrap().told = Instant::now().checked_sub(SMALL_CHANGE_WAITS);
        assert_eq!(written(&out).unwrap().rumble, Some((105, 0)), "a small one goes out later");
        out.set_link(Link::Usb);
        assert_eq!((felt(106), felt(106)), (Some(106), None), "a cable has room for all");
    }

    #[test]
    fn only_what_is_not_noticed_waits() {
        assert_eq!(can_wait((0, 0), (1, 0)), Duration::ZERO, "a start");
        assert_eq!(can_wait((90, 40), (90, 0)), Duration::ZERO, "one motor stops");
        assert_eq!(can_wait((90, 90), (40, 140)), Duration::ZERO, "one gets stronger");
        assert_eq!(can_wait((90, 90), (60, 92)), FADING_WAITS);
        assert_eq!(can_wait((90, 90), (95, 88)), SMALL_CHANGE_WAITS);
    }

    #[test]
    fn a_wait_is_counted_from_the_change_it_is_for() {
        let out = OutputState::default();
        out.set_haptic_rumble((200, 0));
        std::thread::sleep(Duration::from_millis(5));
        let fell = Instant::now();
        out.set_haptic_rumble((50, 0));
        let (peak, after) = (out.take().unwrap(), out.take().unwrap());
        assert_eq!((peak.0.rumble, after.0.rumble), (Some((200, 0)), Some((50, 0))));
        assert!(peak.1 < fell && after.1 >= fell);
    }

    #[test]
    fn reset_turns_triggers_and_motors_off() {
        let out = OutputState::default();
        out.reset();
        let o = written(&out).unwrap();
        assert_eq!(o.rumble, None);
        assert_eq!(o.triggers.map(|[l, r]| (l[0], r[0])), Some((report::TRIGGER_OFF, report::TRIGGER_OFF)));
        assert_eq!(o.light_bar, None, "the light bar goes back to the pad");
    }
}

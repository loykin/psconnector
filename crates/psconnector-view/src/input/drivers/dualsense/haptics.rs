//! DualSense haptics from the console: 16-bit stereo PCM at 3000 Hz.
//!
//! A DualSense on USB is also a 4-channel audio device whose channels 3 and 4 drive its haptic actuators,
//! so the waveform plays there as it would on the console (resampled to 48 kHz; what chiaki-ng does).
//! Over Bluetooth its strength becomes rumble (in the report with the trigger effects), or the waveform goes
//! to the pad in its haptics report (0x32, written by the device thread): see [`BtVibration`].

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{BtVibration, Link, OutputState};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

const IN_RATE: u32 = 3000;
const OUT_RATE: u32 = 48_000;
const STEP: usize = (OUT_RATE / IN_RATE) as usize;
/// More than this waiting (120 ms) means the device fell behind: keep only the newest half.
const MAX_QUEUED: usize = MS * 120;
/// Output frames in a millisecond.
const MS: usize = OUT_RATE as usize / 1000;
/// An effect starts this long after its first chunk came, however much has come by then: chunks come in
/// bursts, and this is how late the next burst may be without cutting a hole into the effect. It grows by
/// DELAY_STEP for each hole, up to DELAY_MAX.
const DELAY: usize = MS * 20;
const DELAY_STEP: usize = MS * 10;
const DELAY_MAX: usize = MS * 60;
/// More within this time after an effect ran dry: it was the same effect.
const SAME_EFFECT: usize = MS * 60;
/// Below this average strength (of 2 × |sample|) the motors stay still (chiaki-ng's threshold).
const RUMBLE_MIN: u32 = 100;
/// No haptics for this long: motors off.
const QUIET: Duration = Duration::from_millis(60);

/// How often to look for the pad's audio device again while the pad is on USB without it (it appears a
/// moment after the cable goes in).
const RETRY: Duration = Duration::from_secs(1);

/// Plays one session's haptics until its sender goes away: on the pad's audio device while the pad is on
/// USB, over Bluetooth as [`BtVibration`] says, else as rumble through the output report. Follows the pad being plugged in, unplugged or moved
/// between USB and Bluetooth during the session.
pub(super) fn run(rx: Receiver<Vec<i16>>, out: &OutputState) {
    let mut audio: Option<(cpal::Stream, Queue)> = None;
    let mut upsampler = Upsampler::default();
    let (mut link, mut tried) = (None, None::<Instant>);
    // rumble from the waveform, for the log: chunks, those with rumble, and the strongest
    let (mut chunks, mut felt, mut strongest) = (0u32, 0u32, (0u8, 0u8));
    // over USB, for the log: samples that came, and the strongest sample in them
    let (mut samples, mut peak, mut since) = (0usize, 0u16, Instant::now());
    loop {
        let chunk = match rx.recv_timeout(QUIET) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let (now, simple) = (out.link(), out.bt_vibration() == BtVibration::Simple);
        if link != Some((now, simple)) {
            link = Some((now, simple));
            tried = None;
            if audio.take().is_some() {
                log::info!("haptics: pad no longer on USB");
            }
            out.clear_bt_haptics();
            // rumble made from the waveform meanwhile ends; the console's own rumble still comes through
            out.release_rumble(now == Link::Bluetooth && simple);
            if now == Link::Bluetooth {
                log::info!("haptics: over Bluetooth as {}", if simple { "rumble" } else { "the waveform" });
            }
        }
        if audio.is_none() && now == Link::Usb && tried.is_none_or(|t| t.elapsed() >= RETRY) {
            tried = Some(Instant::now());
            if let Some((stream, queue, name)) = open_pad_audio() {
                log::info!("haptics: playing on {name}");
                out.release_rumble(false);
                upsampler = Upsampler::default();
                audio = Some((stream, queue));
            }
        }
        let waveform = now == Link::Bluetooth && !simple;
        match (&audio, waveform, chunk) {
            (Some((_, queue)), _, Some(chunk)) => {
                samples += chunk.len();
                peak = chunk.iter().map(|s| s.unsigned_abs()).fold(peak, u16::max);
                upsampler.push(&chunk, queue);
            }
            (Some(_), _, None) => {}
            // Bluetooth: the waveform goes in the pad's haptics report (written by the device thread)
            (None, true, Some(chunk)) => out.push_bt_haptics(&chunk),
            (None, true, None) => {}
            // rumble from the waveform's strength: simple over Bluetooth, or USB before its audio device
            // shows up
            (None, false, Some(chunk)) => {
                let s = strength(&chunk);
                (chunks, felt) = (chunks + 1, felt + u32::from(s != (0, 0)));
                strongest = (strongest.0.max(s.0), strongest.1.max(s.1));
                out.set_haptic_rumble(motors(s));
            }
            (None, false, None) => out.set_haptic_rumble((0, 0)),
        }
        if since.elapsed() >= Duration::from_secs(10) {
            if felt > 0 {
                log::info!(
                    "haptics as rumble in {:.0} s: {chunks} chunks, {felt} with rumble, strongest left {} right {} of 255",
                    since.elapsed().as_secs_f64(),
                    strongest.0,
                    strongest.1,
                );
            }
            (chunks, felt, strongest) = (0, 0, (0, 0));
            if let Some((_, queue)) = &audio
                && samples > 0
            {
                let mut q = queue.lock().unwrap();
                log::info!(
                    "haptics over USB in 10 s: {:.1} s received, strongest sample {:.0}% of full scale, {} holes, \
                     {} ms dropped, {} starts, {} ms delay",
                    samples as f64 / f64::from(2 * IN_RATE),
                    f64::from(peak) / 327.68,
                    q.holes,
                    q.dropped * 1000 / OUT_RATE as usize,
                    q.starts,
                    q.delay / MS,
                );
                (q.holes, q.dropped, q.starts) = (0, 0, 0);
            }
            (samples, peak, since) = (0, 0, Instant::now());
        }
    }
    out.clear_bt_haptics();
    out.release_rumble(false);
}

/// 3 kHz stereo to 48 kHz, linear between samples, carried across chunks.
#[derive(Default)]
struct Upsampler {
    prev: [f32; 2],
}

impl Upsampler {
    /// Appends one chunk to the device's queue; a queue that fell behind keeps only its newest half.
    fn push(&mut self, chunk: &[i16], queue: &Mutex<Playback>) {
        let mut out = Vec::with_capacity(chunk.len() / 2 * STEP);
        for s in chunk.as_chunks::<2>().0 {
            let next = [f32::from(s[0]) / 32768.0, f32::from(s[1]) / 32768.0];
            for k in 1..=STEP {
                let t = k as f32 / STEP as f32;
                out.push([self.prev[0] + (next[0] - self.prev[0]) * t, self.prev[1] + (next[1] - self.prev[1]) * t]);
            }
            self.prev = next;
        }
        queue.lock().unwrap().push(out);
    }
}

/// How strongly each side's channel shakes: chiaki-ng's measure, the mean of 2 × |sample|, below RUMBLE_MIN
/// nothing; on the 0-65535 scale it uses, so a byte is that over 256.
fn strength(chunk: &[i16]) -> (u8, u8) {
    let frames = (chunk.len() / 2).max(1) as u32;
    let mut sum = [0u32; 2];
    for s in chunk.as_chunks::<2>().0 {
        sum[0] += 2 * u32::from(s[0].unsigned_abs());
        sum[1] += 2 * u32::from(s[1].unsigned_abs());
    }
    let [left, right] = sum.map(|s| s / frames).map(|v| if v > RUMBLE_MIN { (v.min(65535) / 256) as u8 } else { 0 });
    (left, right)
}

/// The motors for a waveform of this strength on either side. The left one is the heavy motor and the right one
/// the light motor, which shakes the pad about half as much at the same value, so it gets more: the value at
/// which the pad's accelerometer reads as much as for the left motor (measured on a
/// DualSense Edge; what the right motor cannot reach stays at its most).
fn motors((left, right): (u8, u8)) -> (u8, u8) {
    const RIGHT: [(u32, u32); 6] = [(0, 0), (10, 75), (30, 112), (60, 138), (100, 160), (200, 255)];
    let x = u32::from(right);
    let matched = RIGHT
        .windows(2)
        .find(|w| x <= w[1].0)
        .map_or(255, |w| w[0].1 + (x - w[0].0) * (w[1].1 - w[0].1) / (w[1].0 - w[0].0));
    (left, matched as u8)
}

type Queue = Arc<Mutex<Playback>>;

/// What the pad's audio device plays next.
struct Playback {
    frames: VecDeque<[f32; 2]>,
    playing: bool,
    /// how long effects wait before they start, and output frames since the waiting one's first chunk came
    delay: usize,
    waited: usize,
    /// for the log: times an effect ran dry in the middle (more came within 60 ms), frames dropped for being
    /// late, times playback started
    holes: u32,
    dropped: usize,
    starts: u32,
    /// output frames since playback ran dry while not at rest
    dry: Option<usize>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            frames: VecDeque::new(),
            playing: false,
            delay: DELAY,
            waited: 0,
            holes: 0,
            dropped: 0,
            starts: 0,
            dry: None,
        }
    }
}

impl Playback {
    fn push(&mut self, frames: Vec<[f32; 2]>) {
        // ran dry at a sample that was not rest, and more followed soon: a hole in an effect
        if self.dry.take().is_some_and(|d| d < SAME_EFFECT) {
            self.holes += 1;
            self.delay = (self.delay + DELAY_STEP).min(DELAY_MAX);
        }
        if self.frames.is_empty() {
            self.waited = 0;
        }
        self.frames.extend(frames);
        if self.frames.len() > MAX_QUEUED {
            let excess = self.frames.len() - MAX_QUEUED / 2;
            self.frames.drain(..excess);
            self.dropped += excess;
        }
    }

    /// The next output frame (silence while waiting for more).
    fn next(&mut self, last: &mut [f32; 2]) -> [f32; 2] {
        self.waited += 1;
        if !self.playing && !self.frames.is_empty() && self.waited > self.delay {
            self.playing = true;
            self.starts += 1;
        }
        let next = if self.playing { self.frames.pop_front() } else { None };
        match next {
            Some(f) => *last = f,
            None => {
                if std::mem::take(&mut self.playing) {
                    self.dry = last.iter().any(|v| v.abs() > 0.01).then_some(0);
                }
                if let Some(d) = &mut self.dry {
                    *d += 1;
                }
                *last = [0.0; 2];
            }
        }
        *last
    }
}

/// The DualSense's own audio output (4 channels at 48 kHz), playing from the returned queue.
fn open_pad_audio() -> Option<(cpal::Stream, Queue, String)> {
    let host = cpal::default_host();
    let device = host.output_devices().ok()?.find(|d| {
        d.description().is_ok_and(|n| {
            let n = n.name().to_string();
            n.contains("DualSense") || n.contains("Wireless Controller")
        })
    })?;
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_default();
    let supported = device
        .supported_output_configs()
        .ok()?
        .filter(|c| c.channels() >= 4 && c.min_sample_rate() <= OUT_RATE && c.max_sample_rate() >= OUT_RATE)
        // Windows lists every format it can convert from, 8-bit first
        .min_by_key(|c| preference(c.sample_format()))?
        .with_sample_rate(OUT_RATE);
    let config = supported.config();
    let queue = Queue::default();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, &config, queue.clone()),
        SampleFormat::I16 => build::<i16>(&device, &config, queue.clone()),
        SampleFormat::I32 => build::<i32>(&device, &config, queue.clone()),
        other => {
            log::warn!("haptics: unsupported sample format {other:?}");
            return None;
        }
    };
    let stream = match stream {
        Ok(s) => s,
        Err(e) => {
            log::warn!("haptics: cannot open {name}: {e}");
            return None;
        }
    };
    if let Err(e) = stream.play() {
        log::warn!("haptics: cannot start {name}: {e}");
        return None;
    }
    Some((stream, queue, name))
}

/// Which of a device's formats to play in: the lowest. The last is one `open_pad_audio` cannot fill.
fn preference(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I16 => 2,
        _ => 3,
    }
}

/// Channels 3 and 4 get the haptics, the rest silence.
fn build<T>(device: &cpal::Device, config: &cpal::StreamConfig, queue: Queue) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let mut last = [0.0; 2];
    device.build_output_stream(
        *config,
        move |data: &mut [T], _| {
            let mut q = queue.lock().unwrap();
            for frame in data.chunks_mut(channels) {
                let [l, r] = q.next(&mut last);
                for (i, slot) in frame.iter_mut().enumerate() {
                    *slot = T::from_sample(match i {
                        2 => l,
                        3 => r,
                        _ => 0.0,
                    });
                }
            }
        },
        |e| log::warn!("haptics output error: {e}"),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_format_the_pad_can_be_played_in_is_picked() {
        // as Windows lists a DualSense Edge
        use SampleFormat::{F32, F64, I16, I24, I32, I64, U8};
        assert_eq!([U8, I16, I24, I32, I64, F32, F64].into_iter().min_by_key(|f| preference(*f)), Some(F32));
        assert_eq!([U8, I16].into_iter().min_by_key(|f| preference(*f)), Some(I16));
    }

    #[test]
    fn strength_is_per_side() {
        assert_eq!(strength(&[0; 60]), (0, 0));
        // mean of 2 × |s| = 40: under the threshold
        assert_eq!(strength(&[20, -20, 20, -20]), (0, 0));
        // left at full scale: 65534 → 255
        assert_eq!(strength(&[i16::MAX, 0, -i16::MAX, 0]), (255, 0));
        // right at a quarter: 2 × 8192 = 16384 → 64
        assert_eq!(strength(&[0, 8192, 0, -8192]), (0, 64));
    }

    #[test]
    fn the_light_motor_gets_more_for_the_same_strength() {
        assert_eq!(motors((0, 0)), (0, 0));
        assert_eq!(motors((100, 100)), (100, 160));
        assert_eq!(motors((0, 20)), (0, 93), "between two measured values");
        assert_eq!((motors((255, 200)).1, motors((255, 255)).1), (255, 255));
        assert!((1..=255u8).all(|v| motors((0, v)).1 >= motors((0, v - 1)).1));
    }

    #[test]
    fn upsampling_fills_sixteen_output_frames_per_input_frame() {
        let q = Mutex::new(Playback::default());
        let mut up = Upsampler::default();
        up.push(&[16384, -16384, 16384, -16384], &q);
        let q = q.into_inner().unwrap().frames;
        assert_eq!(q.len(), 32);
        assert_eq!(q[STEP - 1], [0.5, -0.5], "reaches the first sample at the end of its step");
        assert_eq!(q[0], [0.5 / 16.0, -0.5 / 16.0], "ramps from silence");
        assert_eq!(q[31], [0.5, -0.5]);
    }

    #[test]
    fn usb_playback_bridges_late_chunks_and_plays_short_effects() {
        let chunk = || vec![[0.5, 0.5]; 480]; // 10 ms
        let mut play = Playback::default();
        let mut last = [0.0; 2];
        play.push(chunk());
        play.push(chunk());
        // a burst of two chunks, and the next one 29 ms later
        let sounding =
            |play: &mut Playback, n: usize, last: &mut [f32; 2]| (0..n).filter(|_| play.next(last) != [0.0; 2]).count();
        assert_eq!(sounding(&mut play, DELAY, &mut last), 0, "waits although 20 ms are in");
        assert_eq!(sounding(&mut play, 9 * MS, &mut last), 9 * MS);
        play.push(chunk());
        play.push(chunk());
        assert_eq!(sounding(&mut play, 31 * MS, &mut last), 31 * MS, "no hole");
        // a single chunk with nothing after it
        sounding(&mut play, OUT_RATE as usize, &mut last);
        play.push(chunk());
        assert_eq!(sounding(&mut play, 2 * DELAY, &mut last), 480, "a short effect plays in full");
        assert_eq!((play.starts, play.holes, play.delay), (2, 0, DELAY));
        // ran dry in the middle of an effect: counted, and the next effects wait longer
        play.push(chunk());
        assert_eq!((play.holes, play.delay), (1, DELAY + DELAY_STEP));
    }

    #[test]
    fn without_the_pad_on_usb_haptics_drive_the_motors() {
        let out = OutputState::default();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(vec![i16::MAX, 0, -i16::MAX, 0]).unwrap();
        drop(tx);
        run(rx, &out);
        // the strong chunk became rumble, then the end of the stream turned it off
        assert!(out.take().is_none(), "off again, which is what the pad was last told");
    }
}

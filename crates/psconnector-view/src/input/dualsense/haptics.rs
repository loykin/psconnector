//! DualSense haptics from the console: 16-bit stereo PCM at 3000 Hz.
//!
//! A DualSense on USB is also a 4-channel audio device whose channels 3 and 4 drive its haptic actuators,
//! so the waveform plays there as it would on the console (resampled to 48 kHz; what chiaki-ng does).
//! Over Bluetooth the same waveform goes to the pad in its haptics report (0x32, written by the device
//! thread). Only without either (no pad) does its strength turn into rumble.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use psconnector::PadFeedback;

use super::{Link, OutputState};

const IN_RATE: u32 = 3000;
const OUT_RATE: u32 = 48_000;
const STEP: usize = (OUT_RATE / IN_RATE) as usize;
/// More than this waiting (60 ms) means the device fell behind: keep only the newest half.
const MAX_QUEUED: usize = OUT_RATE as usize * 60 / 1000;
/// Below this average strength (of 2 × |sample|) the motors stay still (chiaki-ng's threshold).
const RUMBLE_MIN: u32 = 100;
/// No haptics for this long: motors off.
const QUIET: Duration = Duration::from_millis(60);

/// How often to look for the pad's audio device again while the pad is on USB without it (it appears a
/// moment after the cable goes in).
const RETRY: Duration = Duration::from_secs(1);

/// Plays one session's haptics until its sender goes away: on the pad's audio device while the pad is on
/// USB, else as rumble through the output report. Follows the pad being plugged in, unplugged or moved
/// between USB and Bluetooth during the session.
pub(super) fn run(rx: Receiver<Vec<i16>>, out: &OutputState) {
    let mut audio: Option<(cpal::Stream, Queue)> = None;
    let mut upsampler = Upsampler::default();
    let (mut link, mut tried) = (None, None::<Instant>);
    loop {
        let chunk = match rx.recv_timeout(QUIET) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let now = out.link();
        if link != Some(now) {
            link = Some(now);
            tried = None;
            if audio.take().is_some() {
                log::info!("haptics: pad no longer on USB");
            }
            out.clear_bt_haptics();
            if now == Link::Bluetooth {
                log::info!("haptics: sending the waveform over Bluetooth");
            }
        }
        if audio.is_none() && now == Link::Usb && tried.is_none_or(|t| t.elapsed() >= RETRY) {
            tried = Some(Instant::now());
            if let Some((stream, queue, name)) = open_pad_audio() {
                log::info!("haptics: playing on {name}");
                out.release_rumble();
                upsampler = Upsampler::default();
                audio = Some((stream, queue));
            }
        }
        match (&audio, now, chunk) {
            (Some((_, queue)), _, Some(chunk)) => upsampler.push(&chunk, queue),
            (Some(_), _, None) => {}
            // Bluetooth: the waveform goes in the pad's haptics report (written by the device thread)
            (None, Link::Bluetooth, Some(chunk)) => {
                out.release_rumble();
                out.push_bt_haptics(&chunk);
            }
            (None, Link::Bluetooth, None) => {}
            // no pad, or USB before its audio device shows up: rumble from the waveform's strength
            (None, _, Some(chunk)) => {
                let m = motor_strength(&chunk);
                out.apply(&PadFeedback::Rumble { left: m, right: m });
            }
            (None, _, None) => {
                out.apply(&PadFeedback::Rumble { left: 0, right: 0 });
            }
        }
    }
    out.clear_bt_haptics();
    out.apply(&PadFeedback::Rumble { left: 0, right: 0 });
}

/// 3 kHz stereo to 48 kHz, linear between samples, carried across chunks.
#[derive(Default)]
struct Upsampler {
    prev: [f32; 2],
}

impl Upsampler {
    /// Appends one chunk to the device's queue; a queue that fell behind keeps only its newest half.
    fn push(&mut self, chunk: &[i16], queue: &Mutex<VecDeque<[f32; 2]>>) {
        let mut out = Vec::with_capacity(chunk.len() / 2 * STEP);
        for s in chunk.as_chunks::<2>().0 {
            let next = [f32::from(s[0]) / 32768.0, f32::from(s[1]) / 32768.0];
            for k in 1..=STEP {
                let t = k as f32 / STEP as f32;
                out.push([self.prev[0] + (next[0] - self.prev[0]) * t, self.prev[1] + (next[1] - self.prev[1]) * t]);
            }
            self.prev = next;
        }
        let mut q = queue.lock().unwrap();
        q.extend(out);
        if q.len() > MAX_QUEUED {
            let excess = q.len() - MAX_QUEUED / 2;
            q.drain(..excess);
        }
    }
}

/// chiaki-ng's measure: per channel the mean of 2 × |sample|, below RUMBLE_MIN nothing, the stronger channel
/// wins; on the 0-65535 scale it uses, so one motor byte is that over 256.
fn motor_strength(chunk: &[i16]) -> u8 {
    let frames = (chunk.len() / 2).max(1) as u32;
    let mut sum = [0u32; 2];
    for s in chunk.as_chunks::<2>().0 {
        sum[0] += 2 * u32::from(s[0].unsigned_abs());
        sum[1] += 2 * u32::from(s[1].unsigned_abs());
    }
    let strength = sum.map(|s| s / frames).into_iter().filter(|&v| v > RUMBLE_MIN).max().unwrap_or(0);
    (strength.min(65535) / 256) as u8
}

type Queue = Arc<Mutex<VecDeque<[f32; 2]>>>;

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
        .find(|c| c.channels() >= 4 && c.min_sample_rate() <= OUT_RATE && c.max_sample_rate() >= OUT_RATE)?
        .with_sample_rate(OUT_RATE);
    let config = supported.config();
    let queue: Queue = Arc::new(Mutex::new(VecDeque::new()));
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

/// Channels 3 and 4 get the haptics, the rest silence.
fn build<T>(device: &cpal::Device, config: &cpal::StreamConfig, queue: Queue) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    device.build_output_stream(
        *config,
        move |data: &mut [T], _| {
            let mut q = queue.lock().unwrap();
            for frame in data.chunks_mut(channels) {
                let [l, r] = q.pop_front().unwrap_or([0.0; 2]);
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
    fn motor_strength_follows_the_louder_channel() {
        assert_eq!(motor_strength(&[0; 60]), 0);
        // mean of 2 × |s| = 40: under the threshold
        assert_eq!(motor_strength(&[20, -20, 20, -20]), 0);
        // left at full scale: 65534 → 255
        assert_eq!(motor_strength(&[i16::MAX, 0, -i16::MAX, 0]), 255);
        // right at a quarter: 2 × 8192 = 16384 → 64
        assert_eq!(motor_strength(&[0, 8192, 0, -8192]), 64);
    }

    #[test]
    fn upsampling_fills_sixteen_output_frames_per_input_frame() {
        let q = Mutex::new(VecDeque::new());
        let mut up = Upsampler::default();
        up.push(&[16384, -16384, 16384, -16384], &q);
        let q = q.into_inner().unwrap();
        assert_eq!(q.len(), 32);
        assert_eq!(q[STEP - 1], [0.5, -0.5], "reaches the first sample at the end of its step");
        assert_eq!(q[0], [0.5 / 16.0, -0.5 / 16.0], "ramps from silence");
        assert_eq!(q[31], [0.5, -0.5]);
    }

    #[test]
    fn without_the_pad_on_usb_haptics_drive_the_motors() {
        let out = OutputState::default();
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(vec![i16::MAX, 0, -i16::MAX, 0]).unwrap();
        drop(tx);
        run(rx, &out);
        // the strong chunk became rumble, then the end of the stream turned it off
        assert_eq!(out.take().and_then(|o| o.rumble), Some((0, 0)));
    }
}

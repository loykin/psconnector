//! DualSense haptics from the console: 16-bit stereo PCM at 3000 Hz.
//!
//! A DualSense on USB is also a 4-channel audio device whose channels 3 and 4 drive its haptic actuators,
//! so the waveform plays there as it would on the console (resampled to 48 kHz; what chiaki-ng does).
//! Without that device (Bluetooth, or another pad) the waveform's strength drives the rumble motors through
//! the output report instead, as chiaki-ng's fallback does.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use psconnector::PadFeedback;

const IN_RATE: u32 = 3000;
const OUT_RATE: u32 = 48_000;
const STEP: usize = (OUT_RATE / IN_RATE) as usize;
/// More than this waiting (60 ms) means the device fell behind: keep only the newest half.
const MAX_QUEUED: usize = OUT_RATE as usize * 60 / 1000;
/// Below this average strength (of 2 × |sample|) the motors stay still (chiaki-ng's threshold).
const RUMBLE_MIN: u32 = 100;
/// No haptics for this long: motors off.
const QUIET: Duration = Duration::from_millis(60);

/// Plays the haptics of one session until its sender goes away.
pub(crate) fn spawn(rx: Receiver<Vec<i16>>) {
    std::thread::Builder::new()
        .name("haptics".into())
        .spawn(move || match open_pad_audio() {
            Some((stream, queue, name)) => {
                log::info!("haptics: playing on {name}");
                play(rx, &queue);
                drop(stream);
            }
            None => {
                log::info!("haptics: no DualSense audio device (USB only); using the rumble motors");
                rumble(rx);
            }
        })
        .expect("haptics thread");
}

/// Upsamples to 48 kHz into the device's queue (linear between samples).
fn play(rx: Receiver<Vec<i16>>, queue: &Mutex<VecDeque<[f32; 2]>>) {
    let mut prev = [0.0f32; 2];
    while let Ok(chunk) = rx.recv() {
        let mut out = Vec::with_capacity(chunk.len() / 2 * STEP);
        for s in chunk.as_chunks::<2>().0 {
            let next = [f32::from(s[0]) / 32768.0, f32::from(s[1]) / 32768.0];
            for k in 1..=STEP {
                let t = k as f32 / STEP as f32;
                out.push([prev[0] + (next[0] - prev[0]) * t, prev[1] + (next[1] - prev[1]) * t]);
            }
            prev = next;
        }
        let mut q = queue.lock().unwrap();
        q.extend(out);
        if q.len() > MAX_QUEUED {
            let excess = q.len() - MAX_QUEUED / 2;
            q.drain(..excess);
        }
    }
}

/// Waveform strength → both motors, 0-255.
fn rumble(rx: Receiver<Vec<i16>>) {
    let out = &crate::input::dualsense::PAD_OUT;
    loop {
        match rx.recv_timeout(QUIET) {
            Ok(chunk) => {
                let m = motor_strength(&chunk);
                out.apply(&PadFeedback::Rumble { left: m, right: m });
            }
            Err(RecvTimeoutError::Timeout) => {
                out.apply(&PadFeedback::Rumble { left: 0, right: 0 });
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    out.apply(&PadFeedback::Rumble { left: 0, right: 0 });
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
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(vec![16384, -16384, 16384, -16384]).unwrap();
        drop(tx);
        let q = Mutex::new(VecDeque::new());
        play(rx, &q);
        let q = q.into_inner().unwrap();
        assert_eq!(q.len(), 32);
        assert_eq!(q[STEP - 1], [0.5, -0.5], "reaches the first sample at the end of its step");
        assert_eq!(q[0], [0.5 / 16.0, -0.5 / 16.0], "ramps from silence");
        assert_eq!(q[31], [0.5, -0.5]);
    }
}

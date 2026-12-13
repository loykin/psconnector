//! The decode thread: the one place that runs the decoding stages and connects them.
//!
//! ```text
//! stream task ──(every unit, in order)──→ decoder ─→ stages ──(latest frame only)──→ window
//!      ↑                                     │       (AI…)
//!      └────────(key frame request)──────────┘
//! ```
//!
//! The decoder and the stages after it run one after another on this thread, with no channel between
//! them. The two edges are fixed: units come in a queue that keeps them all (later pictures refer to
//! earlier ones), and frames go out as the latest one only (a window that falls behind skips frames instead
//! of showing them late). When more units are already waiting, the current one is still decoded but not
//! made into a picture.
//!
//! The runtime, not the decoders, decides what to do when decoding fails: it tells the console the picture is
//! damaged from the first failed frame (the console then codes from pictures before it; it does not send a
//! key frame for that report), resets a decoder that stays stuck and asks for a key frame (an IDR request,
//! which the console does answer) while a decoder waits for one, and moves on to the next registered decoder
//! when one cannot decode the stream.

use std::sync::Arc;
use std::sync::atomic::AtomicU8;
use std::sync::mpsc::TryRecvError;
use std::time::Instant;

use log::{info, warn};
use tokio::sync::watch;

use super::decode::{self, DecodeError, Decoder, DecoderEntry, KeyRequest, Output, Setup, UnitRx};
use super::stage::{self, FrameStage, VideoControls};
use super::{DecodeStats, Decoded, Frame, decode_path, hw};
use crate::VideoCodec;

/// The edge from the decode thread to the window: the latest frame.
pub(crate) type FrameTx = watch::Sender<Option<Arc<Frame>>>;

/// What the decode thread is started with.
pub(crate) struct Config {
    pub(crate) codec: VideoCodec,
    pub(crate) hdr_passthrough: bool,
    pub(crate) range: Arc<AtomicU8>,
    pub(crate) controls: VideoControls,
}

/// Failed units in a row after which the console is told again
const ASK_KEY_EVERY: u32 = 10;
/// Failed units in a row after which the decoder is reset
const RESET_AFTER: u32 = 60;
/// Errors from a decoder that never gave a picture after which the next decoder takes over
const GIVE_UP_AFTER: u64 = 120;

/// Starts the decode thread for a stream of `config.codec`.
pub(crate) fn spawn(units: UnitRx, out: FrameTx, key: KeyRequest, config: Config) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("psconnector-video".into())
        .spawn(move || run(units, out, key, config))
        .expect("video thread")
}

/// The decoder in use and how it has done.
struct Current {
    entry: &'static DecoderEntry,
    decoder: Box<dyn Decoder>,
    pictures: u64,
    errors: u64,
    /// units in a row that gave no picture
    failing: u32,
    /// the first unit of those that failed to decode: the picture is damaged from there on
    damaged_from: Option<u16>,
    /// no picture since the decoder started or was reset: it holds nothing to code from, so only a key
    /// frame brings the picture back, whatever the decoder
    empty: bool,
}

impl Current {
    fn reset(&mut self) {
        self.decoder.reset();
        self.failing = 0;
        self.empty = true;
    }
}

fn run(units: UnitRx, out: FrameTx, key: KeyRequest, config: Config) {
    hw::decode_thread_started();
    // the output as `decode_path` says: 8-bit YUV for SDR (what AI upscaling takes), BGRA mapped to SDR or
    // 10-bit as sent for HDR
    let decoded = decode_path(config.codec, 0, 0, config.hdr_passthrough).decoded;
    let setup = Setup { decoded, range: config.range };
    let mut candidates = decode::decoders_for(config.codec, decoded).into_iter();
    let Some(mut current) = next_decoder(&mut candidates, &setup, &key) else {
        warn!("no decoder for {:?} on this system", config.codec);
        return;
    };
    let mut stages: Vec<Box<dyn FrameStage>> = stage::stages().filter_map(|s| (s.make)(&setup)).collect();
    let mut stats = DecodeStats::default();
    let mut announced = false;

    let mut last_forced_reset = Instant::now();
    let mut next = units.recv().ok();
    while let Some(unit) = next.take() {
        let queued = unit.queued.elapsed();
        let waiting = units.try_recv();
        let behind = waiting.is_ok();
        let t0 = Instant::now();
        let result = current.decoder.decode(&unit, !behind);
        stats.decode += t0.elapsed();
        match result {
            Ok(Output::Picture(frame)) => {
                current.failing = 0;
                current.damaged_from = None;
                current.empty = false;
                current.pictures += 1;
                if behind {
                    stats.skipped += 1;
                } else {
                    if !announced {
                        announce(current.entry, &frame, decoded);
                        announced = true;
                    }
                    let t1 = Instant::now();
                    let frame = stages.iter_mut().fold(frame, |f, s| s.run(f, &config.controls));
                    if let Some(old) = out.send_replace(Some(Arc::new(frame)))
                        && let Ok(old) = Arc::try_unwrap(old)
                    {
                        current.decoder.recycle(old);
                    }
                    stats.shown += 1;
                    stats.convert += t1.elapsed();
                }
            }
            Ok(Output::Skipped) => {
                current.failing = 0;
                current.damaged_from = None;
                current.empty = false;
                stats.skipped += 1;
            }
            Ok(Output::Nothing) => current.failing += 1,
            Err(DecodeError::NeedKey) => {
                current.failing += 1;
                key.ask(current.damaged_from);
            }
            Err(DecodeError::Failed(e)) => {
                current.failing += 1;
                current.errors += 1;
                stats.failed += 1;
                // tells the console the picture is damaged from here, so it codes the next frames from
                // pictures before it
                key.ask(Some(*current.damaged_from.get_or_insert(unit.index)));
                if current.errors <= 3 || current.errors.is_multiple_of(100) {
                    warn!("{}: {e}", current.entry.name);
                }
            }
            Err(DecodeError::Broken(e)) => {
                warn!("{}: {e}; starting it again", current.entry.name);
                current.errors += 1;
                current.reset();
                key.ask(Some(*current.damaged_from.get_or_insert(unit.index)));
            }
        }
        if current.failing > 0 && current.failing.is_multiple_of(ASK_KEY_EVERY) {
            key.ask(current.damaged_from);
        }
        if let Some(every) = reset_every()
            && last_forced_reset.elapsed() >= every
        {
            last_forced_reset = Instant::now();
            info!("video decoder reset on purpose (PSCONNECTOR_RESET_VIDEO)");
            current.reset();
        }
        if current.failing >= RESET_AFTER {
            info!("video decoder stuck after a damaged frame; starting a fresh one");
            current.reset();
        }
        // an IDR request is the one message the console answers with a key frame (the stream task sends it
        // at most once a second); a corrupt-frame report is not
        if current.empty && current.failing > 0 {
            key.ask_key_frame();
        }
        if current.pictures == 0 && current.errors >= GIVE_UP_AFTER {
            warn!("{} cannot decode this stream; trying the next decoder", current.entry.name);
            match next_decoder(&mut candidates, &setup, &key) {
                Some(c) => {
                    current = c;
                    announced = false;
                }
                None => current.errors = 0,
            }
        }
        stats.decoded += 1;
        stats.queue += queued;
        stats.max_queue = stats.max_queue.max(queued);
        stats.report();
        next = match waiting {
            Ok(u) => Some(u),
            Err(TryRecvError::Empty) => units.recv().ok(),
            Err(TryRecvError::Disconnected) => None,
        };
    }
}

/// The next registered decoder that starts. A new decoder has no reference pictures, so a key frame is asked
/// for.
fn next_decoder(
    candidates: &mut impl Iterator<Item = &'static DecoderEntry>,
    setup: &Setup,
    key: &KeyRequest,
) -> Option<Current> {
    let current = candidates.find_map(|entry| {
        let decoder = (entry.make)(setup)?;
        Some(Current { entry, decoder, pictures: 0, errors: 0, failing: 0, damaged_from: None, empty: true })
    })?;
    info!("video decoder: {}", current.entry.name);
    key.ask(None);
    Some(current)
}

fn announce(entry: &DecoderEntry, frame: &Frame, decoded: Decoded) {
    info!(
        "video decoded by {}: {}x{} ({})",
        entry.name,
        frame.width,
        frame.height,
        match (decoded, frame.format) {
            (_, super::PixelFormat::Rgb8) => "RGB",
            (Decoded::Hdr10, _) => "HDR10 passed through as 10-bit YUV",
            (Decoded::SdrFromHdr, _) => "BGRA, HDR mapped to SDR display",
            (Decoded::Yuv8, _) => "8-bit 4:2:0, SDR",
        }
    );
}

/// Diagnostics: PSCONNECTOR_RESET_VIDEO=seconds resets the decoder that often, to test how the picture
/// comes back from a fresh decoder (one that has to wait for a key frame).
fn reset_every() -> Option<std::time::Duration> {
    static EVERY: std::sync::OnceLock<Option<std::time::Duration>> = std::sync::OnceLock::new();
    *EVERY.get_or_init(|| {
        let s = std::env::var("PSCONNECTOR_RESET_VIDEO").ok()?.parse::<f64>().ok().filter(|s| *s > 0.0)?;
        warn!("resetting the video decoder every {s} s on purpose (PSCONNECTOR_RESET_VIDEO)");
        Some(std::time::Duration::from_secs_f64(s))
    })
}

//! psconnector: a PS5 Remote Play client library.
//!
//! Scope: console status and wake-up, session setup, controller input (buttons and sticks), rest mode,
//! video (H.264 → RGB) and audio (Opus → 16-bit PCM, when `Options::audio` is on).
//!
//! ```no_run
//! # async fn demo(ps5_address: &str) -> psconnector::Result<()> {
//! use psconnector::{Button, Client};
//! let client = Client::connect(ps5_address, Default::default()).await?;
//! client.tap(Button::Cross, std::time::Duration::from_millis(80)).await;
//! client.close().await;
//! # Ok(()) }
//! ```

mod account;
mod audio;
mod controller;
mod crypto;
mod error;
mod net;
mod platform;
mod stream;
mod video;

// Public: finding consoles and waking them, PSN login, PIN registration, registration data
pub use account::{profile, psn, register};
pub use net::ddp;

// Internals (protocol, crypto, packets). Only the needed types are re-exported below.
use net::session;

use std::path::PathBuf;
use std::time::{Duration, Instant};

pub use error::{Error, Result};
use tokio::sync::{mpsc, watch};

pub use audio::Audio;
pub use controller::{Button, Motion, PadFeedback, TOUCHPAD_SIZE};
use std::sync::Arc;
pub use stream::{Phase, StreamConfig};
pub use video::VideoRange;
pub use video::{
    DecodePath, Decoded, Frame, PixelFormat, VideoControls, decode_path, hdr_sdr_curve, super_resolution_available,
};

/// Video stream requested from the PS5.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoCodec {
    #[default]
    H264,
    H265,
    H265Hdr,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 3] = [VideoCodec::H264, VideoCodec::H265, VideoCodec::H265Hdr];

    /// Whether this system can decode it. H.264 always can be; H.265 and its HDR each need a decoder of the
    /// system's.
    pub fn available(self) -> bool {
        video::decode::available(self)
    }

    /// Short name used on the command line and the command port.
    pub const fn name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::H265 => "h265",
            Self::H265Hdr => "h265-hdr",
        }
    }

    /// Reads [`name`](Self::name) and a few aliases (avc, hevc, hdr), ignoring case.
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "h264" | "avc" => Some(Self::H264),
            "h265" | "hevc" => Some(Self::H265),
            "h265-hdr" | "hevc-hdr" | "hdr" => Some(Self::H265Hdr),
            _ => None,
        }
    }

    pub(crate) const fn streaming_type(self) -> u32 {
        match self {
            Self::H264 => 1,
            Self::H265 => 2,
            Self::H265Hdr => 3,
        }
    }

    pub(crate) const fn launch_values(self) -> (&'static str, &'static str) {
        match self {
            Self::H264 => ("avc", "SDR"),
            Self::H265 => ("hevc", "SDR"),
            Self::H265Hdr => ("hevc", "HDR"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Registration file (default: ~/.psconnector/profile.json, then pyremoteplay's ~/.pyremoteplay/.profile.json)
    pub profile: Option<PathBuf>,
    /// Registered PSN user name (default: the first user registered with that console)
    pub user: Option<String>,
    pub stream: StreamConfig,
    /// Whether to receive and decode video (when off, only input is used and the lowest quality is requested)
    pub video: bool,
    /// Whether to decode audio. Take the decoded chunks with [`Client::take_audio`].
    pub audio: bool,
    /// YUV sample range. Auto follows H.264 metadata; overrides help streams with incorrect VUI flags.
    pub video_range: VideoRange,
    /// H.264 SDR, H.265 SDR, or H.265 HDR (PS5 only).
    pub video_codec: VideoCodec,
    /// H.265 HDR: hand the frames over as HDR10 ([`PixelFormat::Hdr10`]) for a window that shows HDR, instead
    /// of for one that shows SDR ([`PixelFormat::BgraHdr8`] on macOS, [`PixelFormat::Hdr10ToSdr`] on Windows).
    pub hdr_passthrough: bool,
    /// Switches for the stages after decoding (AI upscaling), shared with the app so they can change while
    /// streaming and outlive a reconnect
    pub video_controls: VideoControls,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            profile: None,
            user: None,
            stream: StreamConfig::default(),
            video: true,
            audio: false,
            video_range: VideoRange::Auto,
            video_codec: VideoCodec::H264,
            hdr_passthrough: false,
            video_controls: VideoControls::default(),
        }
    }
}

/// A connected Remote Play session. Input goes through a channel to the stream task, so it is safe to call
/// from many places. It can be shared between tasks as `Arc<Client>`.
pub struct Client {
    cmd: mpsc::UnboundedSender<stream::Cmd>,
    ctrl: mpsc::UnboundedSender<session::CtrlCmd>,
    phase: watch::Receiver<Phase>,
    frame: watch::Receiver<Option<Arc<Frame>>>,
    audio: std::sync::Mutex<Option<std::sync::mpsc::Receiver<Audio>>>,
    stream_task: std::sync::Mutex<Option<tokio::task::JoinHandle<Result<()>>>>,
    ctrl_task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    video_range: Arc<std::sync::atomic::AtomicU8>,
    pad: tokio::sync::broadcast::Sender<PadFeedback>,
    haptics: std::sync::Mutex<Option<std::sync::mpsc::Receiver<Vec<i16>>>>,
    video_codec: VideoCodec,
}

impl Client {
    /// Connects to the console and waits until the stream is ready.
    pub async fn connect(host: &str, opts: Options) -> Result<Client> {
        let st = ddp::status(host).await?;
        if !st.is_on() {
            return Err(Error::NotOn { code: st.code });
        }
        let host_id = st.host_id().ok_or_else(|| error::protocol("console response has no host-id"))?;
        let reg = match &opts.profile {
            Some(path) => profile::load(path, opts.user.as_deref(), host_id)?,
            None => profile::load_any(opts.user.as_deref(), host_id)?,
        };

        if !opts.video_codec.available() {
            return Err(Error::Unsupported(format!("{} cannot be decoded on this system", opts.video_codec.name())));
        }
        let started = session::start(host, &reg, opts.video_codec).await?;
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (phase_tx, mut phase_rx) = watch::channel(Phase::Connecting);
        let (frame_tx, frame_rx) = watch::channel(None);
        let video_range = Arc::new(std::sync::atomic::AtomicU8::new(opts.video_range.atomic()));
        let (video_tx, cfg) = if opts.video {
            let (tx, rx) = std::sync::mpsc::channel();
            let key = video::decode::KeyRequest::default();
            video::runtime::spawn(
                rx,
                frame_tx,
                key.clone(),
                video::runtime::Config {
                    codec: opts.video_codec,
                    hdr_passthrough: opts.hdr_passthrough,
                    range: video_range.clone(),
                    controls: opts.video_controls.clone(),
                },
            );
            (Some((tx, key)), opts.stream)
        } else {
            (None, StreamConfig::minimal())
        };
        // decoded audio waits here for at most ~0.5 s; past that it is dropped rather than piling up
        let (audio_tx, audio_rx) = if opts.audio {
            let (tx, rx) = std::sync::mpsc::channel();
            let (out_tx, out_rx) = std::sync::mpsc::sync_channel(50);
            audio::spawn_decoder(rx, out_tx);
            (Some(tx), Some(out_rx))
        } else {
            (None, None)
        };
        // rumble comes many times a second; a slow listener only misses old values
        let (pad, _) = tokio::sync::broadcast::channel(64);
        // haptic chunks are 10 ms; nobody taking them only loses them (a full queue drops new ones)
        let (haptics_tx, haptics_rx) = std::sync::mpsc::sync_channel(32);
        let stream_task = tokio::spawn(stream::run(
            host.to_string(),
            started.session_id,
            started.launch_cipher,
            cfg,
            cmd_rx,
            phase_tx,
            stream::Outputs {
                video: video_tx,
                audio: audio_tx,
                video_codec: opts.video_codec,
                pad: pad.clone(),
                haptics: haptics_tx,
            },
        ));
        let phase =
            match tokio::time::timeout(Duration::from_secs(15), phase_rx.wait_for(|p| *p != Phase::Connecting)).await {
                Ok(Ok(p)) => p.clone(),
                Ok(Err(_)) => Phase::Closed("stream task ended".into()),
                Err(_) => Phase::Closed("timed out waiting for the stream".into()),
            };
        if let Phase::Closed(why) = phase {
            stream_task.abort();
            started.ctrl_task.abort();
            return Err(Error::Closed(format!("stream setup failed: {why}")));
        }
        Ok(Client {
            cmd: cmd_tx,
            ctrl: started.ctrl,
            phase: phase_rx,
            frame: frame_rx,
            audio: std::sync::Mutex::new(audio_rx),
            stream_task: std::sync::Mutex::new(Some(stream_task)),
            ctrl_task: std::sync::Mutex::new(Some(started.ctrl_task)),
            video_range,
            pad,
            haptics: std::sync::Mutex::new(Some(haptics_rx)),
            video_codec: opts.video_codec,
        })
    }

    /// The codec this session was started with (it cannot change during a session).
    pub fn video_codec(&self) -> VideoCodec {
        self.video_codec
    }

    /// Rumble, adaptive trigger effects and light bar colour the console sends for the controller.
    pub fn pad_feedback(&self) -> tokio::sync::broadcast::Receiver<PadFeedback> {
        self.pad.subscribe()
    }

    /// DualSense haptics from the console: 16-bit stereo PCM at 3000 Hz, a chunk per received unit (10 ms).
    /// Can be taken once.
    pub fn take_haptics(&self) -> Option<std::sync::mpsc::Receiver<Vec<i16>>> {
        self.haptics.lock().unwrap().take()
    }

    /// The pad's motion sensors (gyro aiming, tilting); sent with the stick state.
    pub fn motion(&self, m: Motion) {
        let _ = self.cmd.send(stream::Cmd::Motion(m));
    }

    /// How far L2 (`right` false) or R2 is pulled, 0.0-1.0.
    pub fn trigger(&self, right: bool, value: f32) {
        let value = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        let _ = self.cmd.send(stream::Cmd::Trigger { right, value });
    }

    pub fn phase(&self) -> Phase {
        self.phase.borrow().clone()
    }

    pub fn is_ready(&self) -> bool {
        self.phase() == Phase::Ready
    }

    /// The most recently decoded frame (when video is on).
    pub fn frame(&self) -> Option<Arc<Frame>> {
        self.frame.borrow().clone()
    }

    /// Waits for the next frame.
    pub async fn next_frame(&mut self) -> Option<Arc<Frame>> {
        self.frame.changed().await.ok()?;
        self.frame()
    }

    /// Returns another frame receiver (for receiving frames on other threads or tasks).
    pub fn frames(&self) -> watch::Receiver<Option<Arc<Frame>>> {
        self.frame.clone()
    }

    /// Changes sample-range interpretation for subsequent frames without reconnecting.
    pub fn set_video_range(&self, range: VideoRange) {
        self.video_range.store(range.atomic(), std::sync::atomic::Ordering::Relaxed);
    }

    /// Decoded audio, in 10 ms chunks (only with `Options::audio`). Can be taken once.
    pub fn take_audio(&self) -> Option<std::sync::mpsc::Receiver<Audio>> {
        self.audio.lock().unwrap().take()
    }

    pub fn press(&self, b: Button) {
        let _ = self.cmd.send(stream::Cmd::Button { button: b, pressed: true, queued_at: Instant::now() });
    }

    pub fn release(&self, b: Button) {
        let _ = self.cmd.send(stream::Cmd::Button { button: b, pressed: false, queued_at: Instant::now() });
    }

    /// Presses, waits `hold`, then releases.
    pub async fn tap(&self, b: Button, hold: Duration) {
        self.press(b);
        tokio::time::sleep(hold).await;
        self.release(b);
    }

    /// A finger on the touchpad: `id` tells fingers apart (a new touch should get a new id), `x`/`y` are in
    /// [`TOUCHPAD_SIZE`] coordinates. Send `down` with each new position while it moves, then `down = false`
    /// (with the last position) when it lifts.
    pub fn touch(&self, id: u8, down: bool, x: u16, y: u16) {
        let _ = self.cmd.send(stream::Cmd::Touch { id, down, x, y });
    }

    /// Stick: x and y are -1.0 to 1.0 (up is negative).
    pub fn stick(&self, right: bool, x: f32, y: f32) {
        let _ = self.cmd.send(stream::Cmd::Stick { right, x, y, queued_at: Instant::now() });
    }

    /// Puts the console into rest mode (this also ends the session).
    pub fn standby(&self) {
        let _ = self.ctrl.send(session::CtrlCmd::Standby);
    }

    /// Tells the console we are disconnecting and cleans up. Safe to call more than once.
    pub async fn close(&self) {
        // the order the official app uses: end the session on the control connection, give the console a
        // second, then end the stream
        if self.ctrl.send(session::CtrlCmd::SessionEnd).is_ok() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let _ = self.cmd.send(stream::Cmd::Stop);
        let task = self.stream_task.lock().unwrap().take();
        if let Some(mut t) = task {
            match tokio::time::timeout(Duration::from_secs(4), &mut t).await {
                Ok(_) => {}
                Err(_) => {
                    log::warn!("stream task did not stop in time; aborting it");
                    t.abort();
                }
            }
        }
        let task = self.ctrl_task.lock().unwrap().take();
        if let Some(mut t) = task {
            // the official app closes the control connection itself, 1.0 s after the console's Disconnect
            // (2.9 s after the session-end message); the console does not close it
            if tokio::time::timeout(Duration::from_millis(1000), &mut t).await.is_err() {
                let _ = self.ctrl.send(session::CtrlCmd::Close);
                if tokio::time::timeout(Duration::from_secs(1), &mut t).await.is_err() {
                    log::warn!("control task did not stop in time; aborting it");
                    t.abort();
                }
            }
        }
    }
}

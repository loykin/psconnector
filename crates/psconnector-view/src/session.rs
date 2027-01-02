//! The connection to the console while the window is open: shared state, start/stop, reconnect, supervisor.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use eframe::egui;
use psconnector::{Audio, Button, Client, Options, VideoCodec, VideoRange};
use tokio::net::TcpListener;

use crate::app::{Launch, Outputs};
use crate::commands::serve;
use crate::macros::record;
use crate::macros::{Runner, load_macros};
use crate::quality::{self, Quality};
use crate::video::{picture, presets};

pub(crate) struct Shared {
    /// Current connection; replaced when the viewer reconnects (quality change)
    pub(crate) client: std::sync::RwLock<Arc<Client>>,
    pub(crate) host: String,
    pub(crate) quality: Mutex<Quality>,
    pub(crate) video_codec: Mutex<VideoCodec>,
    pub(crate) video_range: Mutex<VideoRange>,
    /// The switches of the stages after decoding, handed to every connection
    pub(crate) video_controls: psconnector::VideoControls,
    pub(crate) bitrate_kbps: Option<u32>,
    pub(crate) use_audio: bool,
    /// Where each connection's audio is forwarded to (None when sound is off)
    pub(crate) audio_out: Option<std::sync::mpsc::Sender<Audio>>,
    /// Set while reconnecting; shown in the window
    pub(crate) reconnecting: Mutex<Option<String>>,
    pub(crate) rt: tokio::runtime::Handle,
    pub(crate) runner: Arc<Mutex<Runner>>,
    pub(crate) osd: Mutex<String>,
    /// The local pads' input, with the choice of buttons
    pub(crate) pads: Arc<crate::input::pads::Pads>,
    /// Where the console's output for the controller goes
    pub(crate) pad_out: Arc<dyn crate::input::PadOutput>,
    pub(crate) recorder: Arc<record::Recorder>,
    /// Finger ids for swipes sent through the command port
    pub(crate) touch_ids: std::sync::atomic::AtomicU32,
    /// Sound is playing (false with --no-audio or without an output device)
    pub(crate) sound: bool,
    pub(crate) muted: Arc<AtomicBool>,
    pub(crate) playing: AtomicBool,
    pub(crate) stop_play: AtomicBool,
    /// The window's egui context, to wake it up from other threads
    pub(crate) ctx: std::sync::OnceLock<egui::Context>,
    /// The window's picture on the GPU, once there is one: its scaling is a setting
    pub(crate) gpu: std::sync::OnceLock<crate::video::gpu::GpuVideo>,
    /// Disconnect was pressed: go back to the start screen
    pub(crate) leave: AtomicBool,
    /// The session is over; its threads and tasks stop
    pub(crate) ended: AtomicBool,
    pub(crate) serve_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Picture adjustment for the window, and a counter bumped on every change
    pub(crate) picture: Mutex<picture::Picture>,
    /// The preset and game the picture was set for
    pub(crate) picture_base: Mutex<presets::Base>,
    pub(crate) picture_version: std::sync::atomic::AtomicU64,
    /// The guide panel's game, place, pages and notes, also read and changed through the command port
    pub(crate) guide: Mutex<crate::guide::Guide>,
}

impl Shared {
    /// Why the connection is gone when the user did not leave: the console or the network ended it, or a
    /// reconnect at another quality failed. None while it is up or a reconnect is under way.
    pub(crate) fn lost(&self) -> Option<String> {
        if let Some(note) = self.reconnecting.lock().unwrap().as_deref() {
            return (!note.starts_with("reconnecting")).then(|| note.to_string());
        }
        match self.client().phase() {
            psconnector::Phase::Closed(why) => Some(why),
            _ => None,
        }
    }

    /// Changes the picture adjustment. Only a change made in the panel is kept for the next session
    /// (`keep_picture`); one from the command port is for this session.
    pub(crate) fn set_picture(&self, p: picture::Picture) {
        *self.picture.lock().unwrap() = p;
        self.picture_version.fetch_add(1, Ordering::SeqCst);
        if let Some(ctx) = self.ctx.get() {
            ctx.request_repaint();
        }
    }

    /// Changes to a preset, for the game chosen now.
    pub(crate) fn use_preset(&self, preset: &presets::Preset) {
        if let Some(range) = preset.range {
            self.set_video_range(range);
        }
        self.set_picture(preset.picture);
        let game = self.chosen_game();
        *self.picture_base.lock().unwrap() = presets::Base { preset: Some(preset.name.clone()), game };
    }

    /// The id of the game chosen in the guide.
    fn chosen_game(&self) -> Option<String> {
        self.guide.lock().unwrap().profile().map(|p| p.id.clone())
    }

    /// Keeps the picture in use for the next session, as the one of the game chosen now (of none yet when no game
    /// is chosen: the next one picked may keep it).
    pub(crate) fn keep_picture(&self) {
        let game = self.chosen_game();
        let base = {
            let mut base = self.picture_base.lock().unwrap();
            base.game = game;
            base.clone()
        };
        presets::keep_last(*self.picture.lock().unwrap(), *self.video_range.lock().unwrap(), &base);
    }

    /// Changes to the preset of a game the player just picked in the guide.
    pub(crate) fn follow_game(&self) {
        let Some(game) = self.guide.lock().unwrap().take_picked() else { return };
        let preset = presets::for_game(&presets::all(), &self.picture_base.lock().unwrap(), &game);
        if let Some(preset) = preset {
            self.use_preset(&preset);
        }
        self.keep_picture();
    }

    pub(crate) fn set_video_range(&self, range: VideoRange) {
        *self.video_range.lock().unwrap() = range;
        self.client().set_video_range(range);
    }

    pub(crate) fn client(&self) -> Arc<Client> {
        self.client.read().unwrap().clone()
    }

    pub(crate) fn release_all(&self) {
        let c = self.client();
        for b in Button::ALL {
            c.release(b);
        }
        c.stick(false, 0.0, 0.0);
        c.stick(true, 0.0, 0.0);
    }

    pub(crate) fn options(&self, q: Quality, codec: VideoCodec) -> Options {
        Options {
            audio: self.use_audio,
            stream: q.stream(self.bitrate_kbps),
            video_range: *self.video_range.lock().unwrap(),
            video_codec: codec,
            hdr_passthrough: crate::video::hdr::enabled(),
            video_controls: self.video_controls.clone(),
            ..Options::default()
        }
    }

    /// Sends this connection's decoded audio on to the sound output.
    pub(crate) fn attach_audio(&self, c: &Client) {
        if let (Some(out), Some(rx)) = (self.audio_out.clone(), c.take_audio()) {
            std::thread::spawn(move || {
                while let Ok(a) = rx.recv() {
                    if out.send(a).is_err() {
                        break;
                    }
                }
            });
        }
    }

    /// Hands what the console sends for the controller (trigger effects, light bar, rumble, haptics) to
    /// the local pad, until the client goes away.
    pub(crate) fn attach_pad(&self, c: &Client) {
        let mut rx = c.pad_feedback();
        let out = self.pad_out.clone();
        self.rt.spawn(async move {
            use psconnector::PadFeedback;
            use tokio::sync::broadcast::error::RecvError;
            let (mut rumbles, mut strongest, mut since) = (0u32, (0u8, 0u8), Instant::now());
            // trigger effects, and the modes seen (left, right)
            let (mut triggers, mut modes) = (0u32, std::collections::BTreeSet::new());
            loop {
                match rx.recv().await {
                    Ok(f) => {
                        match f {
                            PadFeedback::Rumble { left, right } => {
                                rumbles += 1;
                                strongest = (strongest.0.max(left), strongest.1.max(right));
                            }
                            PadFeedback::TriggerEffects { left_mode, right_mode, .. } => {
                                triggers += 1;
                                modes.insert((left_mode, right_mode));
                            }
                            PadFeedback::PadInfo { .. } => {}
                        }
                        if out.feedback(&f) && !matches!(f, PadFeedback::Rumble { .. }) {
                            log::debug!("pad feedback: {f:?}");
                        }
                    }
                    Err(RecvError::Lagged(n)) => log::debug!("pad feedback: {n} skipped"),
                    Err(RecvError::Closed) => break,
                }
                if rumbles + triggers > 0 && since.elapsed() >= Duration::from_secs(10) {
                    log::info!(
                        "pad feedback: {rumbles} rumble updates (strongest left {} right {}), {triggers} trigger \
                         effects (modes {modes:02x?}) in {:.0} s",
                        strongest.0,
                        strongest.1,
                        since.elapsed().as_secs_f64(),
                    );
                    (rumbles, strongest, since) = (0, (0, 0), Instant::now());
                    triggers = 0;
                    modes.clear();
                }
            }
        });
        if let Some(rx) = c.take_haptics() {
            let out = self.pad_out.clone();
            std::thread::Builder::new().name("haptics".into()).spawn(move || out.haptics(rx)).expect("haptics thread");
        }
    }

    /// Reconnects at another quality (no-op if already there).
    pub(crate) fn reconnect(self: &Arc<Self>, q: Quality, codec: VideoCodec) -> Result<(), String> {
        if *self.quality.lock().unwrap() == q && *self.video_codec.lock().unwrap() == codec {
            return Ok(());
        }
        // before the session in use is closed for it
        if !codec.available() {
            return Err(format!("{} cannot be decoded on this system", codec.name()));
        }
        self.restart(q, codec)
    }

    /// Ends the session and opens a new one at `q` / `codec` (falling back to the current ones).
    fn restart(self: &Arc<Self>, q: Quality, codec: VideoCodec) -> Result<(), String> {
        {
            let mut r = self.reconnecting.lock().unwrap();
            if r.as_deref().is_some_and(|n| n.starts_with("reconnecting")) {
                return Err("already reconnecting".into());
            }
            *r = Some(format!("reconnecting at {} / {}...", q.label(), codec.name()));
        }
        let sh = self.clone();
        self.rt.spawn(async move {
            sh.release_all();
            let old_q = *sh.quality.lock().unwrap();
            let old_codec = *sh.video_codec.lock().unwrap();
            sh.client().close().await;
            // Give the console time to release the old streaming slot. Reconnecting immediately can be accepted
            // while the previous stream is still draining, which produces long packet bursts and audio gaps.
            tokio::time::sleep(Duration::from_secs(3)).await;
            let note = |n: String| *sh.reconnecting.lock().unwrap() = Some(n);
            let never = AtomicBool::new(false);
            let result = match connect(&sh.host, sh.options(q, codec), &note, &never).await {
                Ok(c) => Ok((c, q, codec)),
                Err(e) => {
                    log::warn!(
                        "reconnect at {} / {} failed: {e:#}; going back to {} / {}",
                        q.label(),
                        codec.name(),
                        old_q.label(),
                        old_codec.name()
                    );
                    connect(&sh.host, sh.options(old_q, old_codec), &note, &never).await.map(|c| (c, old_q, old_codec))
                }
            };
            match result {
                Ok((c, got, got_codec)) => {
                    sh.attach_audio(&c);
                    sh.attach_pad(&c);
                    *sh.client.write().unwrap() = Arc::new(c);
                    *sh.quality.lock().unwrap() = got;
                    *sh.video_codec.lock().unwrap() = got_codec;
                    quality::save(got);
                    quality::save_codec(got_codec);
                    log::info!("connected at {} / {}", got.label(), got_codec.name());
                    *sh.reconnecting.lock().unwrap() = None;
                }
                Err(e) => *sh.reconnecting.lock().unwrap() = Some(format!("reconnect failed: {e:#}")),
            }
        });
        Ok(())
    }

    pub(crate) fn set_quality(self: &Arc<Self>, q: Quality) -> Result<(), String> {
        let codec = *self.video_codec.lock().unwrap();
        self.reconnect(q, codec)
    }

    pub(crate) fn set_video_codec(self: &Arc<Self>, codec: VideoCodec) -> Result<(), String> {
        let quality = *self.quality.lock().unwrap();
        self.reconnect(quality, codec)
    }
}

/// Everything that runs once a console is connected: sound, pad, command port, macros.
pub(crate) fn start_session(
    rt: &tokio::runtime::Handle,
    l: &Launch,
    out: &Outputs,
    host: String,
    client: Client,
) -> Result<(Arc<Shared>, Arc<Mutex<Runner>>)> {
    let client = Arc::new(client);
    let macro_sources = crate::folders::macro_sources();
    let added = crate::folders::added_macros();
    let mut runner = Runner::new(load_macros(&macro_sources, &added), macro_sources, l.port);
    runner.added = added;
    runner.restore();
    let runner = Arc::new(Mutex::new(runner));
    let (picture, video_range, picture_base) = presets::last();
    client.set_video_range(video_range);
    let shared = Arc::new(Shared {
        client: std::sync::RwLock::new(client.clone()),
        host,
        quality: Mutex::new(l.quality),
        video_codec: Mutex::new(client.video_codec()),
        video_range: Mutex::new(video_range),
        video_controls: l.video_controls.clone(),
        bitrate_kbps: l.bitrate_kbps,
        use_audio: l.use_audio,
        audio_out: out.audio.clone(),
        reconnecting: Mutex::new(None),
        rt: rt.clone(),
        runner: runner.clone(),
        osd: Mutex::new(String::new()),
        pads: out.pads.clone(),
        pad_out: out.pad_out.clone(),
        recorder: out.recorder.clone(),
        touch_ids: std::sync::atomic::AtomicU32::new(0),
        sound: out.audio.is_some(),
        muted: out.muted.clone(),
        playing: AtomicBool::new(false),
        stop_play: AtomicBool::new(false),
        gpu: std::sync::OnceLock::new(),
        ctx: std::sync::OnceLock::new(),
        leave: AtomicBool::new(false),
        ended: AtomicBool::new(false),
        serve_task: Mutex::new(None),
        picture: Mutex::new(picture),
        picture_base: Mutex::new(picture_base),
        picture_version: std::sync::atomic::AtomicU64::new(1),
        guide: Mutex::new(crate::guide::Guide::new(
            crate::guide::Profiles::load(),
            crate::platform::guide_view::AVAILABLE,
        )),
    });
    shared.attach_audio(&client);
    shared.attach_pad(&client);
    let listener = rt
        .block_on(TcpListener::bind(("127.0.0.1", l.port)))
        .with_context(|| format!("cannot open the command port {}", l.port))?;
    *shared.serve_task.lock().unwrap() = Some(rt.spawn(serve(listener, shared.clone())));
    spawn_supervisor(shared.clone(), rt.clone());
    println!("connected. command port {}. press Q in the window to quit", l.port);
    if let Some(name) = &l.autorun {
        let msg = runner.lock().unwrap().run_named(name, &l.run_opts, l.run_at.as_deref());
        match msg {
            Ok(m) => println!("--run {name}: {m}"),
            Err(e) => println!("--run {name}: {e}"),
        }
    }
    Ok((shared, runner))
}

/// Ends a session (Disconnect): stops its macro, frees the command port, and closes the connection.
pub(crate) fn end_session(rt: &tokio::runtime::Handle, sh: &Arc<Shared>) {
    sh.runner.lock().unwrap().shutdown();
    sh.guide.lock().unwrap().end_session();
    // a recording in progress is dropped with the connection it was recording
    sh.recorder.stop();
    sh.stop_play.store(true, Ordering::SeqCst);
    sh.release_all();
    // no trigger resistance or rumble left on the local pad
    sh.pad_out.reset();
    sh.ended.store(true, Ordering::SeqCst);
    if let Some(t) = sh.serve_task.lock().unwrap().take() {
        t.abort();
    }
    spawn_close(rt, sh.client());
    println!("disconnected");
}

/// Sessions still being ended with the console. Ending one takes about 2.5 s (the official app takes as long);
/// a program that exits meanwhile, or a new session asked for meanwhile, leaves the console holding the old
/// one and refusing new ones as in use for minutes.
static CLOSES: std::sync::LazyLock<tokio::sync::watch::Sender<usize>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::Sender::new(0));

/// Ends `client`'s session in the background; `closes_done` waits for it.
pub(crate) fn spawn_close(rt: &tokio::runtime::Handle, client: Arc<Client>) {
    CLOSES.send_modify(|n| *n += 1);
    rt.spawn(async move {
        client.close().await;
        CLOSES.send_modify(|n| *n -= 1);
    });
}

/// Waits (at most `limit`) until every session handed to `spawn_close` has ended.
pub(crate) async fn closes_done(limit: Duration) {
    let mut rx = CLOSES.subscribe();
    if *rx.borrow() == 0 {
        return;
    }
    log::info!("waiting for the previous session to end");
    let t0 = Instant::now();
    match tokio::time::timeout(limit, rx.wait_for(|n| *n == 0)).await {
        Ok(_) => log::info!("previous session ended after {} ms", t0.elapsed().as_millis()),
        Err(_) => log::warn!("previous session still ending after {} s", limit.as_secs()),
    }
}

/// Runs macros' schedules and time limits, and handles a quit signal, off the window thread:
/// macOS stops repainting a hidden or minimized window, and these must not wait for it.
pub(crate) fn spawn_supervisor(sh: Arc<Shared>, rt: tokio::runtime::Handle) {
    std::thread::Builder::new()
        .name("supervisor".into())
        .spawn(move || {
            let mut quit_since: Option<Instant> = None;
            let mut watch = PictureWatch::new(Instant::now());
            let mut client = sh.client();
            let mut frames = client.frames();
            let mut play_kept = Instant::now();
            while !sh.ended.load(Ordering::SeqCst) {
                let now = Instant::now();
                if now - play_kept >= PLAY_KEPT_EVERY {
                    play_kept = now;
                    sh.guide.lock().unwrap().keep_play();
                }
                let current = sh.client();
                if !Arc::ptr_eq(&current, &client) {
                    // a new session (quality change or restart): its first picture is still to come
                    client = current;
                    frames = client.frames();
                    watch.new_session(now);
                }
                if frames.has_changed().unwrap_or(false) {
                    frames.mark_unchanged();
                    if let Some(stopped) = watch.picture(now) {
                        log::info!("picture back {:.1} s after it stopped", stopped.as_secs_f32());
                    }
                }
                let waiting = sh.leave.load(Ordering::SeqCst)
                    || sh.reconnecting.lock().unwrap().is_some()
                    || !matches!(client.phase(), psconnector::Phase::Ready);
                if waiting {
                    watch.hold(now);
                } else if let Some(stall) = watch.stalled(now) {
                    let (q, codec) = (*sh.quality.lock().unwrap(), *sh.video_codec.lock().unwrap());
                    log::warn!(
                        "video stalled: no picture for {:.1} s ({} restart(s) in a row before this); \
                         restarting the session at {} / {}",
                        stall.as_secs_f32(),
                        watch.restarts - 1,
                        q.label(),
                        codec.name()
                    );
                    if let Err(e) = sh.restart(q, codec) {
                        log::warn!("video stalled: restart not started: {e}");
                    }
                }
                let ended = sh.runner.lock().unwrap().poll();
                if let Some(ended) = ended {
                    // however the macro ended, release any input left pressed
                    sh.release_all();
                    sh.stop_play.store(true, Ordering::SeqCst);
                    if ended.standby {
                        sh.client().standby();
                    }
                }
                if QUIT.load(Ordering::SeqCst)
                    && let Some(ctx) = sh.ctx.get()
                {
                    // the window closes on its next frame; make sure there is one
                    ctx.request_repaint();
                    // a window macOS keeps asleep may never draw it: close the session here instead
                    if quit_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(8) {
                        sh.runner.lock().unwrap().shutdown();
                        sh.guide.lock().unwrap().end_session();
                        sh.release_all();
                        sh.pad_out.reset();
                        rt.block_on(sh.client().close());
                        rt.block_on(closes_done(Duration::from_secs(10)));
                        keep_notes();
                        println!("closed");
                        std::process::exit(0);
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
        .expect("supervisor thread");
}

/// egui draws twice for `request_repaint`, and once for a request with any delay. Twice means that every video frame
/// goes to the display again, and the next one waits behind it.
const ONCE: Duration = Duration::from_nanos(1);

/// Wakes egui as soon as the decoder publishes a frame. The outer loop follows a replacement Client after
/// a quality change; the slow periodic repaint in Viewer remains for status text and other non-frame state.
pub(crate) fn spawn_frame_repaint(sh: Arc<Shared>) {
    std::thread::Builder::new()
        .name("frame-repaint".into())
        .spawn(move || {
            while !sh.ended.load(Ordering::SeqCst) {
                let client = sh.client();
                let mut frames = client.frames();
                while !sh.ended.load(Ordering::SeqCst) && sh.rt.block_on(frames.changed()).is_ok() {
                    if let Some(ctx) = sh.ctx.get() {
                        ctx.request_repaint_after(ONCE);
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })
        .expect("frame repaint thread");
}

/// Set by Ctrl+C / SIGTERM: close the window and end the session cleanly.
pub(crate) static QUIT: AtomicBool = AtomicBool::new(false);
/// Set once the window has closed and the main thread is ending the session.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// Ends the session for good (the program is ending): input released, nothing left running on the local
/// pad, closed with the console.
async fn end_for_exit(sh: &Shared) {
    sh.guide.lock().unwrap().end_session();
    sh.stop_play.store(true, Ordering::SeqCst);
    sh.release_all();
    // no trigger resistance or rumble left on the local pad (written by its thread meanwhile)
    sh.pad_out.reset();
    sh.client().close().await;
}

/// The window has closed: ends the session it had and waits for any still being ended.
pub(crate) async fn end_at_exit(session: &Mutex<Option<Arc<Shared>>>) {
    CLOSING.store(true, Ordering::SeqCst);
    let shared = session.lock().unwrap().take();
    if let Some(shared) = shared {
        let t0 = Instant::now();
        end_for_exit(&shared).await;
        log::info!("session closed in {} ms", t0.elapsed().as_millis());
        println!("closed");
    }
    // a session ended with Disconnect just before quitting is still being ended
    closes_done(Duration::from_secs(10)).await;
    keep_notes();
}

/// The last changes to the notes and the chat go to their disk before the program ends.
fn keep_notes() {
    #[cfg(feature = "ai-chat")]
    {
        crate::agent::quit(Duration::from_secs(10));
        crate::guide::shelf::flush(Duration::from_secs(10));
    }
}

/// Ctrl+C / SIGTERM: the window closes on its next frame (`wake` makes sure there is one). A window that is
/// not drawing (hidden, or the start screen waiting between attempts) may never get one, so the session is
/// closed and the program ends here if the window has not done it in a few seconds.
pub(crate) fn watch_quit_signal(
    rt: &tokio::runtime::Runtime,
    session: Arc<Mutex<Option<Arc<Shared>>>>,
    wake: impl Fn() + Send + 'static,
) {
    rt.spawn(async move {
        wait_for_quit_signal().await;
        QUIT.store(true, Ordering::SeqCst);
        wake();
        tokio::time::sleep(Duration::from_secs(3)).await;
        if CLOSING.load(Ordering::SeqCst) {
            // the window closed and its thread is ending the session: cutting that short leaves the console
            // holding the session, refusing new ones as in use
            return;
        }
        log::info!("quit: the window did not close, ending here");
        let shared = session.lock().unwrap().take();
        if let Some(shared) = shared {
            end_for_exit(&shared).await;
        }
        closes_done(Duration::from_secs(10)).await;
        keep_notes();
        std::process::exit(0);
    });
}

/// Waits for Ctrl+C (and SIGTERM where there is one).
pub(crate) async fn wait_for_quit_signal() {
    crate::platform::process::wait_for_quit_signal().await
}

/// How long to wait before asking again after a refusal. A PS5 refuses a new session ("another Remote Play
/// session is connected") for a while after the last one ended, and every refused request starts that
/// again: measured 2026-11, a request 4-30 s after a refusal was refused again (so retrying every 30 s kept
/// it refused for minutes), one 36 s or more after it was accepted. It also resets or refuses the TCP
/// connection during that time: in every log so far a reset first try was followed by a busy answer 3 s
/// later, so a reset waits as long too (the start screen has already waited for the console to say it is
/// on). Other passing errors (a console still waking up and slow to answer) are tried again after 3 s.
const BUSY_RETRY: Duration = Duration::from_secs(45);

/// The console is on but turning the session away: busy, or the TCP connection reset. (A refused connection
/// is not: the console refuses the second connection for a moment after init, see `net::session`.)
fn busy_like(e: &psconnector::Error) -> bool {
    match e {
        psconnector::Error::Busy => true,
        e => e.io_kind() == Some(std::io::ErrorKind::ConnectionReset),
    }
}

fn retry_delay(e: &psconnector::Error, seen_busy: bool) -> Duration {
    if seen_busy || busy_like(e) { BUSY_RETRY } else { Duration::from_secs(3) }
}

/// Sleeps `d`, or less if `cancel` is set meanwhile; false when cancelled.
async fn wait_unless(d: Duration, cancel: &AtomicBool) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        tokio::time::sleep((end - Instant::now()).min(Duration::from_millis(200))).await;
    }
    !cancel.load(Ordering::Relaxed)
}

/// Connects, trying again for up to 3 minutes while the console is still letting the previous session go or
/// still waking up, so a quality change does not fall back just before the console is ready. `note` gets a
/// line to show while it waits; setting `cancel` stops it between tries (a try under way is finished).
pub(crate) async fn connect(
    host: &str,
    opts: Options,
    note: &(dyn Fn(String) + Sync),
    cancel: &AtomicBool,
) -> Result<Client> {
    // a session still being ended counts as connected to the console
    closes_done(Duration::from_secs(10)).await;
    let t0 = Instant::now();
    let (mut attempt, mut seen_busy) = (0, false);
    loop {
        attempt += 1;
        if cancel.load(Ordering::Relaxed) {
            anyhow::bail!("cancelled");
        }
        match Client::connect(host, opts.clone()).await {
            Ok(c) => {
                log::info!("connected to {host} on attempt {attempt}, {:.0} s", t0.elapsed().as_secs_f64());
                return Ok(c);
            }
            Err(e) if t0.elapsed() < Duration::from_secs(180) && is_transient(&e) => {
                seen_busy |= busy_like(&e);
                let delay = retry_delay(&e, seen_busy);
                log::info!(
                    "connect to {host}: attempt {attempt} at {:.0} s: {e}; next in {} s",
                    t0.elapsed().as_secs_f64(),
                    delay.as_secs()
                );
                if seen_busy {
                    note(format!(
                        "the PS5 is still ending the last session (usually 1-2 min); trying again ({:.0} s)",
                        t0.elapsed().as_secs_f64()
                    ));
                }
                if !wait_unless(delay, cancel).await {
                    anyhow::bail!("cancelled");
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
}

pub(crate) fn is_transient(e: &psconnector::Error) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, ConnectionReset};
    match e {
        psconnector::Error::Busy => true,
        // a console that has just woken up can be slow to finish the session setup
        psconnector::Error::Timeout(_) | psconnector::Error::NoResponse { .. } => true,
        e => matches!(e.io_kind(), Some(ConnectionRefused | ConnectionReset | std::io::ErrorKind::TimedOut)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_wait_ends_early() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let cancel = AtomicBool::new(true);
        let t = Instant::now();
        assert!(!rt.block_on(wait_unless(Duration::from_secs(30), &cancel)));
        assert!(t.elapsed() < Duration::from_secs(1));
        cancel.store(false, Ordering::Relaxed);
        assert!(rt.block_on(wait_unless(Duration::from_millis(10), &cancel)));
    }

    #[test]
    fn busy_refusals_wait_longer_than_other_passing_errors() {
        let waking = psconnector::Error::Timeout("stream setup");
        assert_eq!(retry_delay(&psconnector::Error::Busy, false), Duration::from_secs(45));
        assert_eq!(retry_delay(&waking, false), Duration::from_secs(3));
        // a reset while the console is still busy waits as long as a refusal
        assert_eq!(retry_delay(&waking, true), Duration::from_secs(45));
        // the console turning the TCP connection away is followed by a busy answer
        let reset = psconnector::Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
        assert_eq!(retry_delay(&reset, false), Duration::from_secs(45));
        // the same with the setup step named
        let stage = "session auth (TCP 9295, second connection)";
        let named = psconnector::Error::Network { stage, source: std::io::ErrorKind::ConnectionReset.into() };
        assert_eq!(retry_delay(&named, false), Duration::from_secs(45));
        let refused = psconnector::Error::Network { stage, source: std::io::ErrorKind::ConnectionRefused.into() };
        assert!(is_transient(&refused));
        assert_eq!(retry_delay(&refused, false), Duration::from_secs(3));
        assert_eq!(refused.to_string(), format!("{stage}: connection refused"));
    }
}

/// How often the current play's length is written, so a crash loses at most this much of it.
const PLAY_KEPT_EVERY: Duration = Duration::from_secs(60);

/// How long the window may go without a new picture before the session is restarted. The console sends
/// pictures at the stream's frame rate even when nothing moves, so this is never an ordinary scene.
const STALL: Duration = Duration::from_secs(5);
/// A new session's first picture may take longer (key frame, decoder start).
const FIRST_PICTURE: Duration = Duration::from_secs(15);
/// The longest wait between restarts that bring no picture back.
const MAX_STALL: Duration = Duration::from_secs(300);

/// The top of video recovery, whatever the cause: when no picture comes for a while, the session is
/// restarted (a new session starts with new keys, a new decoder and a new key frame). Restarts that bring
/// no picture back wait twice as long each time, so a console that cannot stream is not hammered.
pub(crate) struct PictureWatch {
    /// When the wait for a picture began: the last picture, or the end of a hold
    since: Instant,
    /// The last picture before the restarts (for the log)
    last_picture: Option<Instant>,
    /// Whether this session has shown a picture yet
    seen: bool,
    /// Restarts since the last picture
    pub(crate) restarts: u32,
}

impl PictureWatch {
    pub(crate) fn new(now: Instant) -> Self {
        Self { since: now, last_picture: None, seen: false, restarts: 0 }
    }

    /// A new picture. Returns how long the picture had stopped, if a restart brought it back.
    pub(crate) fn picture(&mut self, now: Instant) -> Option<Duration> {
        let back = if self.restarts > 0 { self.last_picture.map(|at| now - at) } else { None };
        *self = Self { since: now, last_picture: Some(now), seen: true, restarts: 0 };
        back
    }

    /// A new session has started; it gets time for its first picture.
    pub(crate) fn new_session(&mut self, now: Instant) {
        self.seen = false;
        self.hold(now);
    }

    /// Nothing is expected now (connecting, leaving): the wait starts again afterwards.
    pub(crate) fn hold(&mut self, now: Instant) {
        self.since = now;
    }

    /// Whether to restart now; returns how long there has been no picture.
    pub(crate) fn stalled(&mut self, now: Instant) -> Option<Duration> {
        let base = if self.seen { STALL } else { FIRST_PICTURE };
        let wait = base.saturating_mul(1 << self.restarts.min(8)).min(MAX_STALL);
        (now - self.since >= wait).then(|| {
            self.restarts += 1;
            self.since = now;
            now - self.last_picture.unwrap_or(self.since)
        })
    }
}

#[cfg(test)]
mod picture_watch_tests {
    use super::*;

    #[test]
    fn steady_pictures_never_restart() {
        let t0 = Instant::now();
        let mut w = PictureWatch::new(t0);
        for i in 0..6000u64 {
            let now = t0 + Duration::from_millis(16 * i);
            assert_eq!(w.picture(now), None);
            assert_eq!(w.stalled(now + Duration::from_millis(15)), None);
        }
    }

    #[test]
    fn a_stall_restarts_and_backs_off_until_a_picture() {
        let t0 = Instant::now();
        let mut w = PictureWatch::new(t0);
        w.picture(t0);
        assert_eq!(w.stalled(t0 + Duration::from_millis(4900)), None);
        assert!(w.stalled(t0 + STALL).is_some());
        assert_eq!(w.restarts, 1);
        // the restart's new session: connecting holds the wait, then 15 s x 2 for its first picture
        let t1 = t0 + STALL + Duration::from_secs(4);
        w.new_session(t1);
        w.hold(t1);
        assert_eq!(w.stalled(t1 + Duration::from_secs(29)), None);
        assert!(w.stalled(t1 + Duration::from_secs(30)).is_some());
        assert_eq!(w.restarts, 2);
        // the waits keep growing but stop at the cap
        let mut t = t1 + Duration::from_secs(30);
        for _ in 0..10 {
            t += MAX_STALL;
            assert!(w.stalled(t).is_some());
        }
        // a picture: back to normal, and it says how long it was gone
        let back = w.picture(t + Duration::from_secs(1));
        assert_eq!(back, Some(t + Duration::from_secs(1) - t0));
        assert_eq!(w.restarts, 0);
        assert_eq!(w.stalled(t + Duration::from_secs(5)), None);
    }

    #[test]
    fn the_first_picture_gets_longer() {
        let t0 = Instant::now();
        let mut w = PictureWatch::new(t0);
        assert_eq!(w.stalled(t0 + Duration::from_secs(14)), None);
        assert!(w.stalled(t0 + FIRST_PICTURE).is_some());
    }

    #[test]
    fn a_video_frame_is_drawn_once() {
        let draws_after = |ask: fn(&egui::Context)| {
            let ctx = egui::Context::default();
            let draw = || {
                let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
                out.textures_delta.clear();
                out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
            };
            // the first ones settle
            for _ in 0..5 {
                draw();
            }
            ask(&ctx);
            (1..10).find(|_| draw() == Duration::MAX)
        };
        assert_eq!(draws_after(|c| c.request_repaint_after(ONCE)), Some(1));
        assert_eq!(draws_after(|c| c.request_repaint()), Some(2), "if egui no longer does this, ONCE can go");
    }
}

//! The window: the start screen until a console is connected, then the viewer.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use eframe::egui;
use psconnector::{Audio, Options, VideoRange};
use psconnector_protocol::{RunOptions, settings};

use crate::cli::Args;
use crate::input::dualsense::DualSense;
use crate::input::pad;
use crate::macros::{self, record};
use crate::quality::{self, Quality};
use crate::session::{Shared, end_session, spawn_frame_repaint, start_session};
use crate::ui::viewer::Viewer;
use crate::ui::{setup, theme};
use crate::video::gpu;
use crate::{session, sound};

/// System font with Korean glyphs (falls back to egui's default font if missing)
#[cfg(target_os = "macos")]
const FONT: &str = "/System/Library/Fonts/AppleSDGothicNeo.ttc";
#[cfg(target_os = "windows")]
const FONT: &str = "C:\\Windows\\Fonts\\malgun.ttf";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const FONT: &str = "/usr/share/fonts/truetype/nanum/NanumGothic.ttf";

/// Opens the window and runs until it is closed.
pub(crate) fn run(args: Args) -> Result<()> {
    let mut macro_sources = args.macro_sources;
    if macro_sources.is_empty() {
        macro_sources = macros::default_macro_sources();
    }
    let quality = args.quality.or_else(quality::saved).unwrap_or(Quality::Hd720);
    // Picture and range are deliberately session-scoped. Most games should always start untouched;
    // game-specific combinations live in named presets and are selected only when needed. The codec is
    // picked before connecting (quality::saved_codec).
    let video_range = VideoRange::Auto;
    for legacy_global in ["picture", "video_codec", "video_range"] {
        settings::remove(legacy_global);
    }
    // turned off when signing out of an account that came from pyremoteplay
    psconnector::profile::set_read_pyremoteplay(
        settings::get("read_pyremoteplay").and_then(|v| v.as_bool()) != Some(false),
    );
    let launch = Launch {
        port: args.port,
        macro_sources,
        autorun: args.autorun,
        run_opts: args.run_opts,
        run_at: args.run_at,
        use_pad: args.use_pad,
        use_audio: args.use_audio,
        start_muted: args.start_muted,
        quality,
        bitrate_kbps: args.bitrate_kbps,
        video_range,
    };
    let rt = tokio::runtime::Runtime::new()?;
    // an address given on the command line is connected to as it is; otherwise the start screen finds the
    // console used last time by its id (its address may have changed) and connects to it
    let host = args.host;
    crate::ui::drawables::install();
    if crate::ui::present_time::enabled() {
        crate::ui::present_time::install();
    }
    let options = eframe::NativeOptions {
        viewport: {
            let v = egui::ViewportBuilder::default().with_title("PsConnector").with_inner_size([1280.0, 760.0]);
            match app_icon() {
                Some(icon) => v.with_icon(icon),
                None => v,
            }
        },
        wgpu_options: {
            let mut w = eframe::egui_wgpu::WgpuConfiguration::default();
            w.surface.desired_maximum_frame_latency = Some(frame_latency());
            w.surface.hdr = crate::video::hdr::decide();
            if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut w.wgpu_setup {
                let base = setup.device_descriptor.clone();
                setup.device_descriptor = Arc::new(move |adapter| {
                    let mut d = base(adapter);
                    // HDR10 frames are 16-bit planes
                    d.required_features |= adapter.features() & eframe::wgpu::Features::TEXTURE_FORMAT_16BIT_NORM;
                    d
                });
            }
            w
        },
        ..Default::default()
    };
    let session: Arc<Mutex<Option<Arc<Shared>>>> = Arc::new(Mutex::new(None));
    // sound output and the local pad live for the whole program, across connections
    let muted = Arc::new(AtomicBool::new(launch.start_muted));
    let (audio_tx, audio_rx) = std::sync::mpsc::channel();
    let sound = launch.use_audio && sound::spawn(audio_rx, muted.clone());
    let (pad_name, recorder) = (Arc::new(Mutex::new(None)), Arc::new(record::Recorder::default()));
    let pad_out: Arc<dyn crate::input::PadOutput> = if launch.use_pad {
        let current = session.clone();
        pad::spawn(move || current.lock().unwrap().as_ref().map(|s| s.client()), pad_name.clone(), recorder.clone());
        let current = session.clone();
        DualSense::spawn(move || current.lock().unwrap().as_ref().map(|s| s.client()), recorder.clone())
    } else {
        Arc::new(crate::input::NoPad)
    };
    let outputs = Outputs { audio: sound.then_some(audio_tx), muted, pad: pad_name, pad_out, recorder };
    // Ctrl+C / SIGTERM: the window closes on its next frame. A window that is not drawing (hidden, or the start
    // screen waiting between attempts) may never get one, so the session is closed and the program ends here
    // if the window has not done it in a few seconds.
    let quit_session = session.clone();
    rt.spawn(async move {
        session::wait_for_quit_signal().await;
        QUIT.store(true, Ordering::SeqCst);
        if let Some(ctx) = UI_CTX.get() {
            ctx.request_repaint();
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        if CLOSING.load(Ordering::SeqCst) {
            // the window closed and its thread is ending the session: cutting that short leaves the console
            // holding the session, refusing new ones as in use
            return;
        }
        log::info!("quit: the window did not close, ending here");
        let shared = quit_session.lock().unwrap().take();
        if let Some(shared) = shared {
            shared.stop_play.store(true, Ordering::SeqCst);
            shared.release_all();
            shared.pad_out.reset();
            shared.client().close().await;
        }
        session::closes_done(std::time::Duration::from_secs(10)).await;
        std::process::exit(0);
    });
    let app_session = session.clone();
    let handle = rt.handle().clone();
    let result = eframe::run_native(
        "psconnector-view",
        options,
        Box::new(move |cc| {
            let _ = UI_CTX.set(cc.egui_ctx.clone());
            setup_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx);
            // a macro to run starts by itself; otherwise the start screen waits, so the stream can be picked
            let resume_last = launch.autorun.is_some();
            let setup = setup::Setup::new(handle.clone(), launch.options(launch.quality), host, resume_last);
            Ok(Box::new(App {
                rt: handle,
                launch,
                outputs,
                session: app_session,
                gpu_video: cc.wgpu_render_state.as_ref().map(gpu::GpuVideo::new),
                state: State::Setup(Box::new(setup)),
            }))
        }),
    );
    CLOSING.store(true, Ordering::SeqCst);
    let shared = session.lock().unwrap().take();
    if let Some(shared) = shared {
        let t0 = std::time::Instant::now();
        shared.stop_play.store(true, Ordering::SeqCst);
        shared.release_all();
        // no trigger resistance or rumble left on the local pad (written by its thread meanwhile)
        shared.pad_out.reset();
        rt.block_on(shared.client().close());
        log::info!("session closed in {} ms", t0.elapsed().as_millis());
        println!("closed");
    }
    // a session ended with Disconnect just before quitting is still being ended
    rt.block_on(session::closes_done(std::time::Duration::from_secs(10)));
    result.map_err(|e| anyhow!("window error: {e}"))
}

/// Frames the swap chain may hold ahead of the display. eframe's default is 2; each one more is a refresh
/// later on screen. Measured with PSCONNECTOR_MEASURE_PRESENT on a 60 Hz display (1080p60): decoded to on
/// screen p50 37-41 ms with 2, 21-28 ms with 1, both at a steady 60 fps. Showing frames without vsync
/// (Immediate) was worse on macOS: fewer frames shown and later. PSCONNECTOR_FRAME_LATENCY overrides it.
/// In full screen the layer keeps one drawable more (`ui::drawables`).
pub(crate) fn frame_latency() -> u32 {
    std::env::var("PSCONNECTOR_FRAME_LATENCY").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

/// Set by Ctrl+C / SIGTERM: close the window and end the session cleanly.
pub(crate) static QUIT: AtomicBool = AtomicBool::new(false);
/// Set once the window has closed and the main thread is ending the session.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// The window's context, so the quit signal can wake it.
static UI_CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

/// Command-line choices, kept until a console is connected.
pub(crate) struct Launch {
    pub(crate) port: u16,
    pub(crate) macro_sources: Vec<PathBuf>,
    pub(crate) autorun: Option<String>,
    pub(crate) run_opts: RunOptions,
    pub(crate) run_at: Option<String>,
    pub(crate) use_pad: bool,
    pub(crate) use_audio: bool,
    pub(crate) start_muted: bool,
    pub(crate) quality: Quality,
    pub(crate) bitrate_kbps: Option<u32>,
    pub(crate) video_range: VideoRange,
}

impl Launch {
    pub(crate) fn options(&self, q: Quality) -> Options {
        Options {
            audio: self.use_audio,
            stream: q.stream(self.bitrate_kbps),
            video_range: self.video_range,
            video_codec: quality::saved_codec(),
            hdr_passthrough: crate::video::hdr::enabled(),
            ..Options::default()
        }
    }
}

/// Sound output and local pad, shared by every connection
pub(crate) struct Outputs {
    pub(crate) audio: Option<std::sync::mpsc::Sender<Audio>>,
    pub(crate) muted: Arc<AtomicBool>,
    pub(crate) pad: Arc<Mutex<Option<String>>>,
    /// The local pad's output (trigger effects, light bar, rumble, haptics)
    pub(crate) pad_out: Arc<dyn crate::input::PadOutput>,
    /// Records what the local pad sends (Record in the bar)
    pub(crate) recorder: Arc<record::Recorder>,
}

enum State {
    /// Start screen: find, sign in, pair, wake, connect
    Setup(Box<setup::Setup>),
    Viewer(Box<Viewer>),
}

struct App {
    rt: tokio::runtime::Handle,
    launch: Launch,
    outputs: Outputs,
    /// The running session, also closed by main() after the window is gone
    session: Arc<Mutex<Option<Arc<Shared>>>>,
    gpu_video: Option<gpu::GpuVideo>,
    state: State,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // before this frame's paint, which configures the surface again after the resize that comes with it
        crate::ui::drawables::set_fullscreen(ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)));
        match &mut self.state {
            State::Viewer(v) => {
                v.ui(ui, frame);
                if v.shared.leave.load(Ordering::SeqCst) {
                    end_session(&self.rt, &v.shared);
                    *self.session.lock().unwrap() = None;
                    let opts = self.launch.options(*v.shared.quality.lock().unwrap());
                    self.state = State::Setup(Box::new(setup::Setup::after_disconnect(self.rt.clone(), opts)));
                }
            }
            State::Setup(s) => {
                if QUIT.load(Ordering::SeqCst) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if let Some((host, client)) = s.ui(ui) {
                    match start_session(&self.rt, &self.launch, &self.outputs, host, client) {
                        Ok((shared, runner)) => {
                            let _ = shared.ctx.set(ctx.clone());
                            spawn_frame_repaint(shared.clone());
                            *self.session.lock().unwrap() = Some(shared.clone());
                            self.state = State::Viewer(Box::new(Viewer::new(shared, self.gpu_video.clone(), runner)));
                        }
                        Err(e) => {
                            log::error!("{e:#}");
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                }
            }
        }
    }
}

/// The window and Dock / taskbar icon (drawn by `assets/appicon.swift`).
pub(crate) fn app_icon() -> Option<egui::IconData> {
    let decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!("../assets/icon.png")));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    (info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight).then(|| {
        buf.truncate(info.buffer_size());
        egui::IconData { rgba: buf, width: info.width, height: info.height }
    })
}

pub(crate) fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(data) = std::fs::read(FONT) {
        fonts.font_data.insert("korean".into(), Arc::new(egui::FontData::from_owned(data)));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().insert(0, "korean".into());
        }
    }
    theme::add_icon_font(&mut fonts);
    ctx.set_fonts(fonts);
}

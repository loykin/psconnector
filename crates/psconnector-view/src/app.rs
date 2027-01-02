//! The window: the start screen until a console is connected, then the viewer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use eframe::egui;
use psconnector::{Audio, Options};
use psconnector_protocol::{RunOptions, settings};

use crate::cli::Args;
use crate::macros::record;
use crate::quality::{self, Quality};
use crate::session::{Shared, end_session, spawn_frame_repaint, start_session};
use crate::ui::viewer::Viewer;
use crate::ui::{setup, theme};
use crate::video::gpu;
use crate::{session, sound};

/// Opens the window and runs until it is closed.
pub(crate) fn run(args: Args, only: &crate::instance::Only) -> Result<()> {
    crate::folders::set_macros_option(args.macro_sources);
    let quality = args.quality.or_else(quality::saved).unwrap_or(Quality::Hd720);
    // Left by old versions. The picture used last is under `presets::LAST_KEY`; the codec is picked before
    // connecting (quality::saved_codec).
    for legacy_global in ["picture", "video_codec", "video_range"] {
        settings::remove(legacy_global);
    }
    // turned off when signing out of an account that came from pyremoteplay
    psconnector::profile::set_read_pyremoteplay(
        settings::get("read_pyremoteplay").and_then(|v| v.as_bool()) != Some(false),
    );
    let launch = Launch {
        port: args.port,
        autorun: args.autorun,
        run_opts: args.run_opts,
        run_at: args.run_at,
        use_pad: args.use_pad,
        use_audio: args.use_audio,
        start_muted: args.start_muted || settings::get(sound::MUTED_KEY).and_then(|v| v.as_bool()) == Some(true),
        quality,
        bitrate_kbps: args.bitrate_kbps,
        video_controls: psconnector::VideoControls::default(),
    };
    let rt = tokio::runtime::Runtime::new()?;
    // an address given on the command line is connected to as it is; otherwise the start screen finds the
    // console used last time by its id (its address may have changed) and connects to it
    let host = args.host;
    crate::platform::features::log_missing();
    crate::platform::display::prepare();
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
                setup.native_adapter_selector = crate::video::native::window_adapter();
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
    let outputs = outputs(&launch, &session);
    session::watch_quit_signal(&rt, session.clone(), || {
        if let Some(ctx) = UI_CTX.get() {
            ctx.request_repaint();
        }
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
            let ctx = cc.egui_ctx.clone();
            crate::platform::outside_press::watch(move || theme::pressed_outside(&ctx));
            // a macro to run starts by itself; otherwise the start screen waits, so the stream can be picked
            let resume_last = launch.autorun.is_some();
            let setup = setup::Setup::new(handle.clone(), launch.stream_pick(launch.quality), host, resume_last);
            let controls = launch.video_controls.clone();
            let gpu_video = cc.wgpu_render_state.as_ref().map(|rs| gpu::GpuVideo::new(rs, controls));
            Ok(Box::new(App {
                rt: handle,
                launch,
                outputs,
                session: app_session,
                gpu_video,
                state: State::Setup(Box::new(setup)),
            }))
        }),
    );
    only.closing();
    rt.block_on(session::end_at_exit(&session));
    result.map_err(|e| anyhow!("window error: {e}"))
}

/// Sound output and the local pads: they live for the whole program, across connections, and follow the
/// current session.
fn outputs(launch: &Launch, session: &Arc<Mutex<Option<Arc<Shared>>>>) -> Outputs {
    let muted = Arc::new(AtomicBool::new(launch.start_muted));
    let (audio_tx, audio_rx) = std::sync::mpsc::channel();
    let sound = launch.use_audio && sound::spawn(audio_rx, muted.clone());
    let recorder = Arc::new(record::Recorder::default());
    let current = session.clone();
    let client: Arc<dyn Fn() -> Option<Arc<psconnector::Client>> + Send + Sync> =
        Arc::new(move || current.lock().unwrap().as_ref().map(|s| s.client()));
    let console = crate::input::pads::Console { client: client.clone(), recorder: recorder.clone() };
    let pads = Arc::new(crate::input::pads::Pads::new(console));
    let pad_out: Arc<dyn crate::input::PadOutput> = if launch.use_pad {
        crate::input::registry::start(&crate::input::DriverContext {
            client,
            pads: pads.clone(),
            recorder: recorder.clone(),
        })
    } else {
        Arc::new(crate::input::NoPad)
    };
    Outputs { audio: sound.then_some(audio_tx), muted, pads, pad_out, recorder }
}

/// Frames the swap chain may hold ahead of the display. eframe's default is 2; each one more is a refresh
/// later on screen. Measured with PSCONNECTOR_MEASURE_PRESENT on a 60 Hz display (1080p60): decoded to on
/// screen p50 37-41 ms with 2, 21-28 ms with 1, both at a steady 60 fps. Showing frames without vsync
/// (Immediate) was worse on macOS: fewer frames shown and later. PSCONNECTOR_FRAME_LATENCY overrides it.
/// A system may keep one more in full screen (`platform::display::set_fullscreen`).
pub(crate) fn frame_latency() -> u32 {
    std::env::var("PSCONNECTOR_FRAME_LATENCY").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

/// The window's context, so the quit signal can wake it.
static UI_CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

/// Someone started PsConnector again: this window is what they look for.
pub(crate) fn come_forward() {
    if let Some(ctx) = UI_CTX.get() {
        for command in [egui::ViewportCommand::Minimized(false), egui::ViewportCommand::Focus] {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Command-line choices, kept until a console is connected.
pub(crate) struct Launch {
    pub(crate) port: u16,
    pub(crate) autorun: Option<String>,
    pub(crate) run_opts: RunOptions,
    pub(crate) run_at: Option<String>,
    pub(crate) use_pad: bool,
    pub(crate) use_audio: bool,
    pub(crate) start_muted: bool,
    pub(crate) quality: Quality,
    pub(crate) bitrate_kbps: Option<u32>,
    /// The switches of the stages after decoding, shared by the window and every connection
    pub(crate) video_controls: psconnector::VideoControls,
}

impl Launch {
    pub(crate) fn stream_pick(&self, q: Quality) -> setup::StreamPick {
        setup::StreamPick { opts: self.options(q), quality: q, bitrate_kbps: self.bitrate_kbps }
    }

    pub(crate) fn options(&self, q: Quality) -> Options {
        Options {
            audio: self.use_audio,
            stream: q.stream(self.bitrate_kbps),
            video_range: crate::video::presets::last().1,
            video_codec: quality::saved_codec(),
            hdr_passthrough: crate::video::hdr::enabled(),
            video_controls: self.video_controls.clone(),
            ..Options::default()
        }
    }
}

/// Sound output and local pad, shared by every connection
pub(crate) struct Outputs {
    pub(crate) audio: Option<std::sync::mpsc::Sender<Audio>>,
    pub(crate) muted: Arc<AtomicBool>,
    /// The local pads' input, with the choice of buttons
    pub(crate) pads: Arc<crate::input::pads::Pads>,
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
        crate::platform::display::set_fullscreen(ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)));
        match &mut self.state {
            State::Viewer(v) => {
                v.ui(ui, frame);
                // left by the user, or lost: either way back to the start screen, saying why when it was lost
                let lost = v.shared.lost();
                if v.shared.leave.load(Ordering::SeqCst) || lost.is_some() {
                    if let Some(why) = &lost {
                        log::warn!("connection lost: {why}");
                    }
                    end_session(&self.rt, &v.shared);
                    *self.session.lock().unwrap() = None;
                    let pick = self.launch.stream_pick(*v.shared.quality.lock().unwrap());
                    self.state = State::Setup(Box::new(setup::Setup::after_disconnect(self.rt.clone(), pick, lost)));
                }
            }
            State::Setup(s) => {
                if session::QUIT.load(Ordering::SeqCst) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if let Some((host, client)) = s.ui(
                    ui,
                    self.gpu_video.as_ref(),
                    crate::ui::settings::Pad {
                        name: self.outputs.pads.shown(),
                        output: &*self.outputs.pad_out,
                        pads: &self.outputs.pads,
                    },
                ) {
                    // the stream may have been changed in the settings before connecting
                    self.launch.quality = s.quality();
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
        crate::platform::text_input::follow(&ctx);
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
    if let Ok(data) = std::fs::read(crate::platform::desktop::UI_FONT) {
        fonts.font_data.insert("korean".into(), Arc::new(egui::FontData::from_owned(data)));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.entry(family).or_default().insert(0, "korean".into());
        }
    }
    theme::add_icon_font(&mut fonts);
    theme::add_number_font(&mut fonts);
    theme::add_code_font(&mut fonts);
    ctx.set_fonts(fonts);
}

#[cfg(all(test, feature = "ai-chat"))]
#[test]
#[ignore = "Connects to the paired PS5 and sends one frame to a signed-in Codex account. Creates a note."]
fn live_screen_to_disk() -> Result<()> {
    use crate::guide::{Source, context::Fact, notes::tasks};
    use egui_kittest::{Harness, kittest::Queryable};
    use std::time::{Duration, Instant};
    let game = std::env::var("PSCONNECTOR_TEST_GAME")?;
    let host = settings::last_host().ok_or_else(|| anyhow!("No saved console"))?;
    let launch = Launch {
        port: 0,
        autorun: None,
        run_opts: Default::default(),
        run_at: None,
        use_pad: false,
        use_audio: false,
        start_muted: true,
        quality: Quality::Hd720,
        bitrate_kbps: None,
        video_controls: Default::default(),
    };
    let rt = tokio::runtime::Runtime::new()?;
    let out = outputs(&launch, &Arc::default());
    let status = rt.block_on(psconnector::ddp::status(&host))?;
    if !status.is_on() {
        anyhow::ensure!(std::env::var("PSCONNECTOR_TEST_WAKE").as_deref() == Ok("1"), "PS5 is not awake");
        let id = status.host_id().ok_or_else(|| anyhow!("Unknown console"))?;
        rt.block_on(setup::wake_up(&host, id)).map_err(|e| anyhow!(e))?;
        std::thread::sleep(Duration::from_secs(3));
    }
    let client = rt.block_on(psconnector::Client::connect(&host, launch.options(launch.quality)))?;
    let (shared, runner) = start_session(rt.handle(), &launch, &out, host, client)?;
    struct Close<'a>(&'a tokio::runtime::Runtime, &'a Arc<Shared>);
    impl Drop for Close<'_> {
        fn drop(&mut self) {
            end_session(self.0.handle(), self.1);
            self.0.block_on(session::closes_done(Duration::from_secs(10)));
        }
    }
    let _close = Close(&rt, &shared);
    {
        let mut g = shared.guide.lock().unwrap();
        g.context.set_game(Fact::new(&game, Source::Player, 1., Instant::now()));
        g.profile().ok_or_else(|| anyhow!("Choose an existing game"))?;
    }
    let shelf = shared.guide.lock().unwrap().shelf().ok_or_else(|| anyhow!("No guest"))?;
    shelf.wait().map_err(|e| anyhow!(e))?;
    let docs = crate::guide::docs::Docs::on(shelf);
    let before = docs.list();
    let mut view = Viewer::new(shared.clone(), None, runner);
    view.guide_open = true;
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .with_accessibility_check(false)
        .with_context_setup(|ctx| {
            setup_fonts(ctx);
            theme::apply(ctx);
        })
        .build_ui_state(|ui, v: &mut Viewer| v.guide_panel(ui), view);
    h.run_steps(4);
    h.get_by_label("AI Chat").click();
    h.run_steps(3);
    for _ in 0..100 {
        if h.query_by_label_contains("Opening chat").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        h.run_steps(2);
    }
    let role = egui::accesskit::Role::MultilineTextInput;
    h.get_by_role(role).click();
    h.run_steps(2);
    h.get_by_role(role).type_text("현재 PS5 화면을 확인하고, 화면에 보이는 글자와 위치를 기준으로 지금 할 수 있는 일 3개를 한국어 Markdown 체크리스트로 만들어 노트에 저장해 줘. 첫 줄은 제목으로 써 줘. 개인정보는 제외하고 조작하지 마.");
    h.run_steps(3);
    h.get_by_label("Send").click();
    h.run_steps(3);
    assert!(h.query_by_label("is answering…").is_some());
    let start = Instant::now();
    while h.query_by_label("is answering…").is_some() && start.elapsed() < Duration::from_secs(160) {
        std::thread::sleep(Duration::from_millis(150));
        h.run_steps(2);
    }
    assert!(h.query_by_label_contains("Looked at the PS5 screen").is_some());
    let after = docs.list();
    assert_eq!(after.len(), before.len() + 1);
    let saved = after.iter().find(|n| !before.contains(n)).unwrap();
    let count = tasks(&docs.read(saved).map_err(|e| anyhow!(e))?).count();
    assert_eq!(count, 3);
    h.get_by_label("Notes").click();
    h.run_steps(3);
    assert!(h.get_all_by_label_contains(saved).next().is_some());
    crate::guide::shelf::flush(Duration::from_secs(15));
    eprintln!("{saved} saved, {count} tasks");
    Ok(())
}

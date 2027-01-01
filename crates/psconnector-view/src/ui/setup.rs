//! The start screen: find consoles on the network, sign in to PSN, pair with a PS5 (PIN), wake it from rest
//! mode, and connect. Everything slow runs on the tokio runtime and reports back through a channel.

mod first_pairing;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use psconnector::{Client, Options, VideoCodec, ddp, profile, psn, register};

use crate::platform::desktop::open_url;
use crate::platform::network;
use crate::quality::Quality;
use crate::ui::theme::icon;
use crate::ui::{settings, theme};
use crate::video::gpu::GpuVideo;

/// The stream the start screen connects with, as the launch left it.
pub struct StreamPick {
    pub opts: Options,
    pub quality: Quality,
    /// A bit rate from the command line, kept when the quality is changed
    pub bitrate_kbps: Option<u32>,
}

struct Console {
    addr: String,
    name: String,
    host_id: Option<String>,
    on: bool,
    registered: bool,
}

enum Msg {
    Found(Vec<ddp::Found>),
    /// A console typed in by address answered (or not)
    Status(String, Result<ddp::Status, String>),
    /// An unpaired console in rest mode was asked again (None: no answer)
    Watched(String, Option<ddp::Status>),
    LoggedIn(Result<String, String>),
    /// The sign-in window finished: the redirect address, or why not
    SignInWindow(Result<String, String>),
    Paired(String, Result<(), String>),
    Note(String),
    Connected(Result<(String, Client), String>),
}

/// Something a button asked for, run after drawing (so drawing can borrow the screen's state)
type Action = Box<dyn FnOnce(&mut Setup)>;

pub struct Setup {
    rt: tokio::runtime::Handle,
    opts: Options,
    /// The stream asked for (`opts.stream` follows it); `bitrate_kbps` from the command line overrides its rate
    quality: Quality,
    bitrate_kbps: Option<u32>,
    /// The settings panel is open, at this section
    settings_open: bool,
    settings_section: settings::Section,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    consoles: Vec<Console>,
    searching: bool,
    /// When the consoles waiting to be turned on for pairing were last asked
    watched: Instant,
    manual: String,
    /// Signed-in account, and whether it comes from pyremoteplay's file
    account: Option<(profile::User, bool)>,
    confirm: Option<Confirm>,
    /// Showing the "paste the address" step of the PSN sign-in
    login: Option<String>,
    /// Pairing with this console: (address, PIN typed so far)
    pair: Option<(String, String)>,
    busy: Option<String>,
    /// Set to stop the connection under way (Cancel on the start screen)
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Starting up: connect to the console with this id once the search finds it, else to this address
    resume: Option<(Option<String>, Option<String>)>,
    /// Id of the console being connected to, saved with its address once connected
    connecting_id: Option<String>,
    /// No PS5 is paired with this computer: the screen goes through pairing one step at a time (`first_pairing`)
    first_pairing: bool,
    /// A search has ended, so finding nothing means something
    searched: bool,
    error: Option<String>,
}

/// Sends the wake-up packet and waits until the console reports that it is on.
pub(crate) async fn wake_up(addr: &str, host_id: &str) -> Result<(), String> {
    let reg = profile::load_any(None, host_id).map_err(|e| e.to_string())?;
    ddp::wakeup(addr, &reg.regist_key).await.map_err(|e| e.to_string())?;
    for i in 0..45 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        match ddp::status(addr).await {
            Ok(s) if s.is_on() => return Ok(()),
            // a console still shutting down or starting up misses the packet: send it again
            Err(_) if i % 5 == 4 => ddp::wakeup(addr, &reg.regist_key).await.map_err(|e| e.to_string())?,
            _ => {}
        }
    }
    Err("the PS5 did not wake up within 90 s".into())
}

fn registered(host_id: Option<&str>) -> bool {
    host_id.is_some_and(|id| profile::load_any(None, id).is_ok())
}

/// Whether any console is paired with this computer.
fn any_registered() -> bool {
    let has_host = |path| profile::users(&path).iter().any(|u| !u.hosts.is_empty());
    has_host(profile::default_path()) || (profile::read_pyremoteplay() && has_host(profile::pyremoteplay_path()))
}

/// The signed-in account: ours first, else one signed in earlier with pyremoteplay (`true`).
fn first_account() -> Option<(profile::User, bool)> {
    let ours = profile::users(&profile::default_path()).into_iter().next().map(|u| (u, false));
    ours.or_else(|| {
        profile::read_pyremoteplay()
            .then(|| profile::users(&profile::pyremoteplay_path()).into_iter().next().map(|u| (u, true)))
            .flatten()
    })
}

/// Stops reading pyremoteplay's registrations (its file itself is left alone).
fn stop_reading_pyremoteplay() {
    profile::set_read_pyremoteplay(false);
    psconnector_protocol::settings::set("read_pyremoteplay", false.into());
}

/// A step that needs a second click.
enum Confirm {
    SignOut,
    Forget { host_id: String, name: String },
}

/// Opens a web page in the default browser, or a page of the system's settings.
fn open_page(url: &str) {
    if let Err(e) = open_url(url) {
        log::warn!("cannot open {}: {e}", url.split('?').next().unwrap_or(url));
    }
}

impl Setup {
    /// `host`: an address from the command line, connected to right away. Without one, the network is
    /// searched and the consoles listed, so the stream can be picked before connecting; with `resume_last`
    /// (a macro to run unattended) the console used last time is connected to at the address it has now
    /// (found by its id), and only if the search does not find it is its saved address tried.
    pub fn new(rt: tokio::runtime::Handle, stream: StreamPick, host: Option<String>, resume_last: bool) -> Self {
        let mut s = Self::idle(rt, stream);
        let saved = (psconnector_protocol::settings::last_host_id(), psconnector_protocol::settings::last_host());
        match host {
            Some(h) => s.connect(h),
            None => {
                if resume_last && (saved.0.is_some() || saved.1.is_some()) {
                    s.busy = Some("looking for the PS5 used last time...".into());
                    s.resume = Some(saved);
                }
                s.search();
            }
        }
        s
    }

    /// Back from a session, left by the user or `lost` (why): lists the consoles but does not connect by
    /// itself (the console is still letting that session go). Why it was lost stays on screen until the next
    /// connect.
    pub fn after_disconnect(rt: tokio::runtime::Handle, stream: StreamPick, lost: Option<String>) -> Self {
        let mut s = Self::idle(rt, stream);
        s.error = lost.map(|why| format!("{LOST}{why}"));
        s.search();
        s
    }

    fn idle(rt: tokio::runtime::Handle, stream: StreamPick) -> Self {
        let (tx, rx) = channel();
        Self {
            rt,
            opts: stream.opts,
            quality: stream.quality,
            bitrate_kbps: stream.bitrate_kbps,
            settings_open: false,
            settings_section: Default::default(),
            tx,
            rx,
            consoles: Vec::new(),
            searching: false,
            watched: Instant::now(),
            manual: String::new(),
            account: first_account(),
            confirm: None,
            login: None,
            pair: None,
            busy: None,
            cancel: None,
            resume: None,
            connecting_id: None,
            first_pairing: !any_registered(),
            searched: false,
            error: None,
        }
    }

    fn search(&mut self) {
        self.searching = true;
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let found = ddp::discover(Duration::from_secs(3)).await.unwrap_or_default();
            let _ = tx.send(Msg::Found(found));
        });
    }

    /// Asks unpaired consoles in rest mode again now and then, so Pair becomes available once one is turned on.
    fn watch_unpaired(&mut self) {
        if self.watched.elapsed() < WATCH_EVERY {
            return;
        }
        self.watched = Instant::now();
        if self.first_pairing && self.consoles.is_empty() && !self.searching {
            self.search();
        }
        for c in self.consoles.iter().filter(|c| !c.registered && !c.on) {
            let (tx, addr) = (self.tx.clone(), c.addr.clone());
            self.rt.spawn(async move {
                let status = ddp::status(&addr).await.ok();
                let _ = tx.send(Msg::Watched(addr, status));
            });
        }
    }

    fn add_status(&mut self, addr: &str, st: &ddp::Status, name: Option<&str>) {
        let host_id = st.host_id().map(str::to_string);
        let c = Console {
            addr: addr.to_string(),
            name: name.or(st.fields.get("host-name").map(String::as_str)).unwrap_or("PS5").to_string(),
            registered: registered(host_id.as_deref()),
            host_id,
            on: st.is_on(),
        };
        match self.consoles.iter_mut().find(|x| x.addr == c.addr || (x.host_id.is_some() && x.host_id == c.host_id)) {
            Some(x) => *x = c,
            None => self.consoles.push(c),
        }
    }

    /// Checks the console and connects, waking it first if it is in rest mode (one button, like the
    /// official app). An unpaired console stops here and the screen shows what to do.
    fn connect(&mut self, addr: String) {
        self.error = None;
        self.busy = Some(format!("connecting to {addr}..."));
        let (tx, opts) = (self.tx.clone(), self.opts.clone());
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        let cancelled = move || cancel.load(std::sync::atomic::Ordering::Relaxed);
        // the console known at this address, for waking it when it does not answer
        let known_id = self.consoles.iter().find(|c| c.addr == addr).and_then(|c| c.host_id.clone()).or_else(|| {
            (psconnector_protocol::settings::last_host().as_deref() == Some(addr.as_str()))
                .then(psconnector_protocol::settings::last_host_id)
                .flatten()
        });
        self.rt.spawn(async move {
            let (on, host_id) = match ddp::status(&addr).await {
                Ok(st) => {
                    let (on, host_id) = (st.is_on(), st.host_id().map(str::to_string));
                    let paired = registered(host_id.as_deref());
                    let _ = tx.send(Msg::Status(addr.clone(), Ok(st)));
                    if !paired {
                        return;
                    }
                    (on, host_id)
                }
                // no answer at all: a paired console may be shutting down or starting up (e.g. right after a
                // restart) and answers again once it is in rest mode, so it is sent the wake-up packet anyway
                Err(e) if registered(known_id.as_deref()) => {
                    log::info!("{addr} does not answer ({e}); waking it anyway");
                    (false, known_id)
                }
                Err(e) => {
                    let _ = tx.send(Msg::Status(addr, Err(e.to_string())));
                    return;
                }
            };
            if !on {
                let _ = tx.send(Msg::Note(format!("waking {addr} from rest mode...")));
                if let Err(e) = wake_up(&addr, &host_id.unwrap_or_default()).await {
                    let _ = tx.send(Msg::Connected(Err(e)));
                    return;
                }
                // the console boots for 20-30 s; connect only once it reports itself on (as the official app
                // does), not after a fixed wait, and give it a moment more to start its Remote Play service
                let t0 = std::time::Instant::now();
                let mut last = 0;
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if cancelled() {
                        return;
                    }
                    let code = ddp::status(&addr).await.map(|s| s.code).unwrap_or(0);
                    if code != last {
                        log::info!("after wake-up: status {code} at {:.0} s", t0.elapsed().as_secs_f64());
                        last = code;
                    }
                    if code == 200 {
                        break;
                    }
                    if t0.elapsed() > Duration::from_secs(90) {
                        let _ =
                            tx.send(Msg::Connected(Err(format!("{addr} did not come on within 90 s of waking it"))));
                        return;
                    }
                    let _ = tx.send(Msg::Note(format!(
                        "waking {addr} from rest mode... {:.0} s",
                        t0.elapsed().as_secs_f64()
                    )));
                }
                let _ = tx.send(Msg::Note(format!("PS5 is on; connecting to {addr}...")));
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            let note_tx = tx.clone();
            let note = move |n: String| {
                let _ = note_tx.send(Msg::Note(n));
            };
            let flag = std::sync::atomic::AtomicBool::new(false);
            let watch = async {
                while !cancelled() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                std::future::pending::<()>().await;
            };
            let r = tokio::select! {
                r = crate::session::connect(&addr, opts, &note, &flag) => r,
                _ = watch => unreachable!("watch never ends"),
            };
            if cancelled() {
                // cancelled while a try was under way and it got through: end that session properly
                if let Ok(c) = r {
                    crate::session::spawn_close(&tokio::runtime::Handle::current(), std::sync::Arc::new(c));
                }
                return;
            }
            let _ = tx.send(Msg::Connected(r.map(|c| (addr, c)).map_err(|e| format!("{e:#}"))));
        });
    }

    /// Stops the connection under way (a try already sent is finished and, if it got through, ended).
    fn cancel_connect(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.store(true, std::sync::atomic::Ordering::Relaxed);
            log::info!("connect cancelled");
        }
        self.busy = None;
        self.error = None;
    }

    /// Signs in through the in-app window; falls back to the browser if it cannot open.
    fn sign_in(&mut self) {
        self.error = None;
        self.login = None;
        self.busy = Some("sign in to PSN in the window that opened...".into());
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let _ = tx.send(Msg::SignInWindow(crate::ui::login_window::sign_in()));
        });
    }

    fn sign_in_with_browser(&mut self) {
        open_page(&psn::login_url());
        self.login = Some(String::new());
    }

    fn finish_login(&mut self, redirect: String) {
        self.error = None;
        self.busy = Some("signing in...".into());
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let r = async {
                let acc = psn::account_from_redirect(&redirect).await.map_err(|e| e.to_string())?;
                profile::save_account(&profile::default_path(), &acc.online_id, &acc.account_id)
                    .map_err(|e| e.to_string())?;
                Ok(acc.online_id)
            }
            .await;
            let _ = tx.send(Msg::LoggedIn(r));
        });
    }

    fn refresh_pairing(&mut self) {
        self.account = first_account();
        self.first_pairing = !any_registered();
        for c in &mut self.consoles {
            c.registered = registered(c.host_id.as_deref());
        }
    }

    fn sign_out(&mut self) {
        if let Some((acc, from_pyremoteplay)) = self.account.take() {
            if from_pyremoteplay {
                stop_reading_pyremoteplay();
            } else if let Err(e) = profile::remove_account(&profile::default_path(), &acc.online_id) {
                self.error = Some(format!("cannot sign out: {e}"));
            }
        }
        self.refresh_pairing();
    }

    fn forget(&mut self, host_id: &str) {
        if let Err(e) = profile::remove_host(&profile::default_path(), host_id) {
            self.error = Some(format!("cannot forget the console: {e}"));
        }
        // still paired through pyremoteplay's file: stop reading that file
        if registered(Some(host_id)) {
            stop_reading_pyremoteplay();
        }
        self.refresh_pairing();
    }

    fn pair_with(&mut self, addr: String, pin: String) {
        let Some((acc, _)) = self.account.clone() else { return };
        self.error = None;
        self.busy = Some(format!("pairing with {addr}..."));
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let r = async {
                let st = ddp::status(&addr).await.map_err(|e| e.to_string())?;
                let host_id = st.host_id().ok_or("the console sent no host-id")?.to_string();
                let data = register::register(&addr, &acc.account_id, &pin).await.map_err(|e| e.to_string())?;
                profile::save_registration(&profile::default_path(), &acc.online_id, &acc.account_id, &host_id, &data)
                    .map_err(|e| e.to_string())
            }
            .await;
            let _ = tx.send(Msg::Paired(addr, r));
        });
    }

    fn handle(&mut self, msg: Msg) -> Option<(String, Client)> {
        match msg {
            Msg::Found(found) => {
                self.searching = false;
                self.searched = true;
                for f in &found {
                    self.add_status(&f.addr.to_string(), &f.status, Some(f.name()));
                }
                if let Some((id, addr)) = self.resume.take() {
                    // the console used last time, wherever it is now; its old address only if not found
                    let here = id.and_then(|id| {
                        found.iter().find(|f| f.status.host_id() == Some(id.as_str())).map(|f| f.addr.to_string())
                    });
                    match here.or(addr) {
                        Some(a) => self.connect(a),
                        None => self.busy = None,
                    }
                }
            }
            Msg::Status(addr, Ok(st)) => {
                let (on, reg) = (st.is_on(), registered(st.host_id()));
                self.connecting_id = st.host_id().map(str::to_string);
                self.add_status(&addr, &st, None);
                // a paired console in rest mode is being woken by connect()
                if !reg {
                    self.busy = None;
                    self.error = if self.first_pairing {
                        // the steps on screen say what to do
                        self.pair = on.then(|| (addr, String::new()));
                        None
                    } else if !on {
                        Some(format!(
                            "{addr} is not paired with this computer yet. Turn the PS5 on (power button or its controller), then press Pair"
                        ))
                    } else {
                        Some(format!("{addr} is not paired with this computer yet: press Pair"))
                    };
                    if self.consoles.len() == 1 {
                        self.search(); // also look for others
                    }
                }
            }
            Msg::Watched(addr, Some(st)) => self.add_status(&addr, &st, None),
            // it does not answer while it starts
            Msg::Watched(_, None) => {}
            Msg::Status(addr, Err(e)) => {
                self.busy = None;
                self.error = Some(format!("{addr}: {e}"));
                if self.consoles.is_empty() && !self.searching {
                    self.search();
                }
            }
            Msg::SignInWindow(Ok(url)) => self.finish_login(url),
            Msg::SignInWindow(Err(e)) => {
                self.busy = None;
                if e != "sign-in window closed" {
                    log::warn!("{e}");
                    self.sign_in_with_browser();
                }
            }
            Msg::LoggedIn(r) => {
                self.busy = None;
                match r {
                    Ok(name) => {
                        self.login = None;
                        self.refresh_pairing();
                        self.error = None;
                        log::info!("signed in as {name}");
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Msg::Paired(addr, r) => {
                self.busy = None;
                match r {
                    Ok(()) => {
                        self.pair = None;
                        self.refresh_pairing();
                        self.connect(addr);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Msg::Note(n) => self.busy = Some(n),
            Msg::Connected(Ok(c)) => {
                self.cancel = None;
                psconnector_protocol::settings::save_host(&c.0);
                if let Some(id) = &self.connecting_id {
                    psconnector_protocol::settings::save_host_id(id);
                }
                return Some(c);
            }
            Msg::Connected(Err(e)) => {
                self.busy = None;
                self.cancel = None;
                self.error = Some(e);
            }
        }
        None
    }

    /// Draws the screen. Returns the connection once a console is connected.
    pub fn ui(&mut self, ui: &mut egui::Ui, gpu: Option<&GpuVideo>, pad: settings::Pad) -> Option<(String, Client)> {
        while let Ok(msg) = self.rx.try_recv() {
            if let Some(done) = self.handle(msg) {
                return Some(done);
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        let idle = self.busy.is_none();
        if idle {
            self.watch_unpaired();
        }
        let mut action: Option<Action> = None;

        if self.settings_open {
            self.settings_panel(ui, idle, gpu, pad);
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // one centered column, like a shadcn page
                let width = ui.available_width().min(580.0);
                let pad = ((ui.available_width() - width) / 2.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        self.draw(ui, idle, &mut action);
                    });
                });
            });
        });
        if let Some(a) = action {
            a(self);
        }
        None
    }

    /// The settings panel (`ui::settings`), the same as in the viewer.
    fn settings_panel(&mut self, ui: &mut egui::Ui, idle: bool, gpu: Option<&GpuVideo>, pad: settings::Pad) {
        let stream = settings::StreamState {
            current: settings::Stream { quality: self.quality, codec: self.opts.video_codec },
            enabled: idle,
            live: false,
        };
        let (closed, picked) = settings::panel(ui, &mut self.settings_section, &stream, gpu, pad, None, None);
        if let Some(s) = picked {
            self.set_stream(s);
        }
        if closed {
            self.settings_open = false;
        }
    }

    /// Asks for this stream at the next connection, and remembers it.
    fn set_stream(&mut self, s: settings::Stream) {
        self.quality = s.quality;
        self.opts.stream = s.quality.stream(self.bitrate_kbps);
        self.opts.video_codec = s.codec;
        crate::quality::save(s.quality);
        crate::quality::save_codec(s.codec);
    }

    /// The stream quality the next connection asks for.
    pub fn quality(&self) -> Quality {
        self.quality
    }

    /// Signing in: the buttons, or the steps in the web browser.
    fn sign_in_form(&mut self, ui: &mut egui::Ui, idle: bool, action: &mut Option<Action>) {
        if self.login.is_none() {
            ui.horizontal(|ui| {
                if theme::primary(ui, idle, "Sign in to PSN").clicked() {
                    *action = Some(Box::new(|s: &mut Self| s.sign_in()));
                }
                if theme::ghost(ui, idle, "Use the browser")
                    .on_hover_text("Sign in in your web browser and paste the address back")
                    .clicked()
                {
                    *action = Some(Box::new(|s: &mut Self| s.sign_in_with_browser()));
                }
            });
        }
        if let Some(text) = &mut self.login {
            ui.label("1. Sign in on Sony's page that opened in your browser. The password goes only to Sony.");
            ui.horizontal(|ui| {
                if theme::ghost(ui, true, "Copy the sign-in link").clicked() {
                    ui.ctx().copy_text(psn::login_url());
                }
                ui.label(theme::caption(ui, "if no browser opened"));
            });
            ui.label("2. Paste the address of the page you land on (…/remoteplay/redirect?code=…):");
            let mut submit = false;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 160.0).max(160.0);
                let r = ui.add(
                    theme::field(text, theme::size::FORM)
                        .desired_width(w)
                        .hint_text("https://remoteplay.dl.playstation.net/remoteplay/redirect?code=..."),
                );
                submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                submit |= theme::primary(ui, idle && !text.trim().is_empty(), "OK").clicked();
                if theme::ghost(ui, true, "Cancel").clicked() {
                    *action = Some(Box::new(|s: &mut Self| s.login = None));
                }
            });
            if submit && !text.trim().is_empty() {
                let url = text.trim().to_string();
                *action = Some(Box::new(move |s: &mut Self| s.finish_login(url)));
            }
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, idle: bool, action: &mut Option<Action>) {
        let t = theme::tokens(ui);
        ui.add_space(40.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("PsConnector").strong().size(theme::size::HEADING));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // the same place as in the viewer's bar
                let open = self.settings_open;
                if theme::icon_toggle(ui, icon::GEAR, "Settings: stream, display, controller", open).clicked() {
                    self.settings_open = !self.settings_open;
                }
            });
        });
        let summary = format!(
            "Remote Play to a PS5 on this network. Stream: {} {}.",
            self.quality.label(),
            match self.opts.video_codec {
                VideoCodec::H264 => "H.264",
                VideoCodec::H265 => "H.265",
                VideoCodec::H265Hdr => "HDR",
            }
        );
        ui.label(theme::muted(ui, summary));
        ui.add_space(16.0);

        // ---- account: a card only while it needs doing; once signed in it is a line at the bottom
        if self.first_pairing {
            self.first_pairing_steps(ui, idle, action);
            ui.add_space(4.0);
        } else if self.account.is_none() || self.login.is_some() {
            let desc = match &self.account {
                Some((a, _)) => format!("Signed in as {}", a.online_id),
                None => "Needed once, to pair this computer with a PS5.".to_string(),
            };
            theme::card(ui, "PSN account", Some(&desc), |ui| self.sign_in_form(ui, idle, action));
            ui.add_space(12.0);
        }

        // ---- consoles: one card each
        if !self.first_pairing && self.consoles.is_empty() {
            no_console(ui, self.searching);
        }
        for c in self.consoles.iter().filter(|_| !self.first_pairing) {
            egui::Frame::new()
                .fill(t.surface)
                .stroke(egui::Stroke::new(1.0, t.border))
                .corner_radius(egui::CornerRadius::same(theme::size::PANEL_RADIUS))
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        egui::Frame::new()
                            .fill(t.raised)
                            .stroke(egui::Stroke::new(1.0, t.border))
                            .corner_radius(egui::CornerRadius::same(theme::size::PANEL_RADIUS))
                            .inner_margin(egui::Margin::same(10))
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(theme::icon::CONSOLE).size(22.0).color(t.muted))
                            });
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&c.name).strong().size(theme::size::TITLE));
                                if c.on {
                                    theme::badge(ui, "On", theme::Tone::Success);
                                } else {
                                    theme::badge(ui, "Rest mode", theme::Tone::Neutral);
                                }
                            });
                            let paired = if c.registered { "paired" } else { "not paired" };
                            ui.label(theme::caption(ui, format!("{} · {paired}", c.addr)));
                            if !c.registered
                                && let Some(first) = before_pairing(self.account.is_some(), c.on)
                            {
                                ui.label(theme::caption(ui, first));
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if c.registered
                                && let Some(id) = c.host_id.clone()
                            {
                                let name = c.name.clone();
                                let button = egui::Button::new(egui::RichText::new(theme::icon::MORE).size(16.0))
                                    .frame_when_inactive(false)
                                    .min_size(egui::vec2(theme::size::FORM, theme::size::FORM));
                                egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                                    if ui
                                        .add_enabled(
                                            idle,
                                            egui::Button::new(format!("{}  Forget this PS5", theme::icon::TRASH)),
                                        )
                                        .on_hover_text("Remove this console's pairing from this computer")
                                        .clicked()
                                    {
                                        *action = Some(Box::new(move |s: &mut Self| {
                                            s.confirm = Some(Confirm::Forget { host_id: id, name })
                                        }));
                                    }
                                });
                            }
                            let addr = c.addr.clone();
                            if !c.registered {
                                let first = before_pairing(self.account.is_some(), c.on);
                                let can = idle && first.is_none();
                                if theme::primary(ui, can, "Pair")
                                    .on_disabled_hover_text(first.unwrap_or("Busy with another step"))
                                    .clicked()
                                {
                                    *action = Some(Box::new(move |s: &mut Self| s.pair = Some((addr, String::new()))));
                                }
                            } else if theme::primary(ui, idle, "Connect")
                                .on_hover_text(if c.on {
                                    "Start Remote Play"
                                } else {
                                    "Wake the PS5 from rest mode and start Remote Play"
                                })
                                .clicked()
                            {
                                *action = Some(Box::new(move |s: &mut Self| s.connect(addr)));
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }

        // ---- what is happening right now
        if let Some(b) = &self.busy {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.spinner();
                ui.label(theme::muted(ui, b));
                if self.cancel.is_some() && theme::ghost(ui, true, "Cancel").clicked() {
                    *action = Some(Box::new(|s: &mut Setup| s.cancel_connect()));
                }
            });
        }
        ui.add_space(8.0);

        // ---- another console by address
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 200.0).max(160.0);
            let r = ui.add(
                theme::field(&mut self.manual, theme::size::FORM)
                    .desired_width(w)
                    .hint_text("Other PS5: its IP address"),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let can = idle && !self.manual.trim().is_empty();
            if theme::secondary(ui, can, "Connect").clicked() || (enter && can) {
                let addr = self.manual.trim().to_string();
                *action = Some(Box::new(move |s: &mut Self| s.connect(addr)));
            }
            // while pairing for the first time it goes on searching by itself
            if self.searching || (self.first_pairing && self.consoles.is_empty()) {
                ui.spinner();
            } else if theme::ghost(ui, idle, "Search again").clicked() {
                *action = Some(Box::new(|s: &mut Self| s.search()));
            }
        });

        // ---- pairing
        if let Some((addr, pin)) = self.pair.as_mut().filter(|_| !self.first_pairing) {
            ui.add_space(12.0);
            theme::card(
                ui,
                &format!("Pair with {addr}"),
                Some(
                    "On the PS5: Settings → System → Remote Play → Pair Device, then type the 8-digit number it shows.",
                ),
                |ui| pin_form(ui, idle, (addr, pin), true, action),
            );
        }

        // ---- second click for things that cannot be undone here
        if let Some(c) = &self.confirm {
            ui.add_space(12.0);
            let (title, text, yes) = match c {
                Confirm::SignOut => (
                    "Sign out?".to_string(),
                    "Consoles paired with this account on this computer will need pairing again.".to_string(),
                    "Sign out",
                ),
                Confirm::Forget { name, .. } => (
                    format!("Forget {name}?"),
                    "This computer will need pairing again. The PS5 still lists it under Settings → System → Remote Play → Paired Devices; remove it there too if you like.".to_string(),
                    "Forget",
                ),
            };
            theme::card(ui, &title, Some(&text), |ui| {
                ui.horizontal(|ui| {
                    if theme::destructive(ui, true, yes).clicked() {
                        *action = Some(Box::new(|s: &mut Self| match s.confirm.take() {
                            Some(Confirm::SignOut) => s.sign_out(),
                            Some(Confirm::Forget { host_id, .. }) => s.forget(&host_id),
                            None => {}
                        }));
                    }
                    if theme::ghost(ui, true, "Cancel").clicked() {
                        *action = Some(Box::new(|s: &mut Self| s.confirm = None));
                    }
                });
            });
        }

        if let Some(e) = &self.error {
            ui.add_space(12.0);
            let (title, body) = explain_error(e);
            theme::banner(ui, title.as_deref(), &body);
        }

        // ---- signed-in account, out of the way
        if let Some((a, _)) = &self.account
            && self.login.is_none()
        {
            ui.add_space(24.0);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(theme::caption(ui, format!("{}  Signed in to PSN as {}", theme::icon::USER, a.online_id)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::ghost(ui, idle, "Sign out").clicked() {
                        *action = Some(Box::new(|s: &mut Self| s.confirm = Some(Confirm::SignOut)));
                    }
                    if theme::ghost(ui, idle, "Sign in again").clicked() {
                        *action = Some(Box::new(|s: &mut Self| s.sign_in()));
                    }
                });
            });
        }
    }
}

/// The number the PS5 shows, typed in: `pair` is the console's address and the number so far.
fn pin_form(
    ui: &mut egui::Ui,
    idle: bool,
    (addr, pin): (&str, &mut String),
    can_cancel: bool,
    action: &mut Option<Action>,
) {
    ui.horizontal(|ui| {
        let r = ui.add(theme::field(pin, theme::size::FORM).desired_width(120.0).char_limit(8).hint_text("12345678"));
        pin.retain(|c| c.is_ascii_digit());
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let can = idle && pin.len() == 8;
        let (a, p) = (addr.to_string(), pin.clone());
        if theme::primary(ui, can, "Pair").clicked() || (enter && can) {
            *action = Some(Box::new(move |s: &mut Setup| s.pair_with(a, p)));
        }
        if can_cancel && theme::ghost(ui, true, "Cancel").clicked() {
            *action = Some(Box::new(|s: &mut Setup| s.pair = None));
        }
    });
}

/// How often a console that has to be turned on is asked whether it is. Longer than one round of asking takes.
const WATCH_EVERY: Duration = Duration::from_secs(5);

/// What the player has to do before an unpaired console can be paired (None: nothing).
fn before_pairing(signed_in: bool, on: bool) -> Option<&'static str> {
    match (signed_in, on) {
        (true, true) => None,
        (true, false) => Some("Turn the PS5 on to pair. It cannot be paired in rest mode."),
        (false, true) => Some("Sign in to PSN to pair."),
        (false, false) => Some("Sign in to PSN and turn the PS5 on to pair."),
    }
}

/// What stands in the list's place without a console. A system that blocks the local network does not tell the
/// app, so a search that found nothing also says where that is allowed.
fn no_console(ui: &mut egui::Ui, searching: bool) {
    let check = "Check that it is on (or in rest mode with Remote Play enabled) and on this network, or type its address below.";
    theme::card(ui, if searching { "Searching…" } else { "No PS5 found" }, None, |ui| {
        if searching {
            ui.label(theme::muted(ui, check));
        } else {
            no_console_advice(ui, check, ", then search again");
        }
    });
}

/// What to do when a search found nothing: `check`, and where the system allows the local network, followed by
/// `then`.
fn no_console_advice(ui: &mut egui::Ui, check: &str, then: &str) {
    ui.label(theme::muted(ui, check));
    if let Some(permission) = network::PERMISSION {
        ui.add_space(4.0);
        ui.label(theme::muted(ui, format!("If it is, {}{then}.", permission.advice)));
        ui.add_space(4.0);
        if theme::secondary(ui, true, permission.button).clicked() {
            open_page(permission.page);
        }
    }
}

/// How an error from a lost session starts (`after_disconnect`).
const LOST: &str = "Disconnected: ";

/// Turns errors the user can fix into a title and what to do; others are shown as they are.
fn explain_error(e: &str) -> (Option<String>, String) {
    if let Some(why) = e.strip_prefix(LOST) {
        let (title, body) = explain_error(why);
        return (title.or_else(|| Some("Disconnected".into())), body);
    }
    let addr = e.split(':').next().unwrap_or("").trim();
    if network::unreachable(e) {
        let title = if addr.is_empty() || addr.contains(' ') {
            "Cannot reach the PS5".into()
        } else {
            format!("Cannot reach {addr}")
        };
        let permission = network::PERMISSION.map(|p| format!(" {}.", p.advice)).unwrap_or_default();
        return (
            Some(title),
            format!(
                "Direct connections to the PS5 are blocked or routed elsewhere ({}). A VPN that covers this network \
                 does this.{permission}",
                e.rsplit(':').next().unwrap_or(e).trim()
            ),
        );
    }
    (None, e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_session_is_titled_and_keeps_the_network_advice() {
        let (title, body) = explain_error(&format!("{LOST}console disconnected: Client Shutdown"));
        assert_eq!(title.as_deref(), Some("Disconnected"));
        assert_eq!(body, "console disconnected: Client Shutdown");
        // the system's own error, with its number and its words
        let no_route = std::io::Error::from_raw_os_error(network::NO_ROUTE);
        let (title, _) = explain_error(&format!("{LOST}UDP receive failed repeatedly: {no_route}"));
        assert_eq!(title.as_deref(), Some("Cannot reach the PS5"));
    }

    #[test]
    fn pairing_says_what_it_waits_for() {
        assert_eq!(before_pairing(true, true), None);
        assert!(before_pairing(true, false).unwrap().contains("Turn the PS5 on"));
        assert!(before_pairing(false, true).unwrap().contains("Sign in"));
    }

    /// An unpaired console in rest mode that answers as on is one that can be paired.
    #[test]
    fn a_console_turned_on_is_noticed() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let stream = StreamPick { opts: Options::default(), quality: Quality::Hd720, bitrate_kbps: None };
        let mut s = Setup::idle(rt.handle().clone(), stream);
        let answer = |code| ddp::Status { code, fields: [("host-id".to_string(), "test-only".to_string())].into() };
        s.add_status("192.0.2.1", &answer(620), None);
        assert!(!s.consoles[0].on);
        s.handle(Msg::Watched("192.0.2.1".into(), None));
        assert!(!s.consoles[0].on);
        s.handle(Msg::Watched("192.0.2.1".into(), Some(answer(200))));
        assert!(s.consoles[0].on);
        assert_eq!(s.consoles.len(), 1);
    }

    fn network_button() -> &'static str {
        network::PERMISSION.map_or("Open System Settings", |p| p.button)
    }

    /// Only a search that is over and found nothing points at the permission, where the system has one.
    #[test]
    fn finding_nothing_points_at_the_local_network_permission() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut h =
            Harness::builder().with_size(egui::vec2(520.0, 220.0)).with_accessibility_check(false).build_ui_state(
                |ui, searching: &mut bool| {
                    crate::app::setup_fonts(ui.ctx());
                    theme::apply(ui.ctx());
                    no_console(ui, *searching);
                },
                true,
            );
        h.run_steps(3);
        assert!(h.query_by_label(network_button()).is_none());
        *h.state_mut() = false;
        h.run_steps(3);
        assert_eq!(h.query_by_label(network_button()).is_some(), network::PERMISSION.is_some());
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT_NO_CONSOLE") {
            h.render().unwrap().save(to).unwrap();
        }
    }
}

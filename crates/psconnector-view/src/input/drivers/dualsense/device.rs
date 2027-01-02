//! The DualSense's own HID connection: one thread per pad reads its input reports (buttons, touch, motion), another
//! writes its output reports when the console changed what the pad should do. Writing over Bluetooth takes 15 ms and
//! more on macOS, so it must not hold up the input.
//!
//! With several connected, the first one plays what the console sends; the others are only read.

use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use psconnector::Client;

use super::{Block, Link, OutputState, battery, buttons, motion, report, touch};

const SONY: u16 = 0x054C;
/// DualSense and DualSense Edge
pub(crate) const IDS: [(u16, u16); 2] = [(SONY, DUALSENSE), (SONY, EDGE)];
const DUALSENSE: u16 = 0x0CE6;
const EDGE: u16 = 0x0DF2;

/// Motion is sent at most this often (the pad reports up to 250 times a second; the orientation is still
/// kept from every report).
const MOTION_EVERY: Duration = Duration::from_millis(8);

/// One Bluetooth haptics report holds 32 frames at 3000 Hz.
const HAPTICS_EVERY: Duration = Duration::from_micros(10_667);

/// How often new pads are looked for
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// How long things took, for the log.
#[derive(Default)]
struct Times(Vec<Duration>);

impl Times {
    /// Says the usual and the longest, and how many were late enough to feel; starts over.
    fn take(&mut self) -> String {
        let mut all = std::mem::take(&mut self.0);
        all.sort_unstable();
        let ms = |i: usize| all.get(i).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        let over = |ms| all.iter().filter(|d| **d > Duration::from_millis(ms)).count();
        format!(
            "p50 {:.1}, p95 {:.1}, max {:.1} ms; {} over 30 ms, {} over 60 ms",
            ms(all.len() / 2),
            ms(all.len() * 95 / 100),
            ms(all.len().saturating_sub(1)),
            over(30),
            over(60)
        )
    }
}

/// Starts the thread that looks for pads. Runs for the whole program.
pub(super) fn spawn(
    client: impl Fn() -> Option<Arc<Client>> + Send + Sync + 'static,
    pads: Arc<crate::input::pads::Pads>,
    recorder: Arc<crate::macros::record::Recorder>,
    out: Arc<OutputState>,
) {
    let reading = Arc::new(Reading { client: Box::new(client), pads, recorder, out, open: Mutex::default() });
    std::thread::Builder::new().name("dualsense".into()).spawn(move || look(&reading)).expect("dualsense thread");
}

fn look(reading: &Arc<Reading>) {
    let listing = crate::platform::hid::one_at_a_time();
    let mut api = match hidapi::HidApi::new() {
        Ok(a) => a,
        Err(e) => {
            log::warn!("DualSense input unavailable: {e}");
            return;
        }
    };
    crate::platform::hid::share_devices(&mut api);
    drop(listing);
    loop {
        if !reading.pads.may_be_new() {
            std::thread::sleep(LOOK_EVERY);
            continue;
        }
        let listing = crate::platform::hid::one_at_a_time();
        let found = api.refresh_devices().ok().and_then(|_| {
            let mut open = reading.open.lock().unwrap();
            let info = api.device_list().find(|d| {
                IDS.contains(&(d.vendor_id(), d.product_id()))
                    && open.iter().all(|(path, _)| path.as_c_str() != d.path())
            })?;
            let first = open.iter().all(|(_, first)| !first);
            let dev = info.open_device(&api).ok()?;
            // a handle of its own for the writer
            let writer = if first { Some(info.open_device(&api).ok()?) } else { None };
            open.push((info.path().to_owned(), first));
            Some((info.path().to_owned(), dev, writer, info.product_id() == EDGE))
        });
        drop(listing);
        if let Some((path, dev, writer, edge)) = found {
            let (r, p) = (reading.clone(), path.clone());
            let started = std::thread::Builder::new().name("dualsense-in".into()).spawn(move || {
                r.read(&dev, writer, edge);
                drop(dev);
                r.open.lock().unwrap().retain(|(path, _)| *path != p);
            });
            if let Err(e) = started {
                log::warn!("dualsense: {e}");
                reading.open.lock().unwrap().retain(|(open, _)| *open != path);
            }
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

/// What the threads of all pads share.
struct Reading {
    client: Box<dyn Fn() -> Option<Arc<Client>> + Send + Sync>,
    pads: Arc<crate::input::pads::Pads>,
    recorder: Arc<crate::macros::record::Recorder>,
    out: Arc<OutputState>,
    /// The pads that are read, and which one is the first
    open: Mutex<Vec<(CString, bool)>>,
}

impl Reading {
    /// Reads a pad until it is gone. The first one has a `write_dev` and plays what the console sends.
    fn read(&self, dev: &hidapi::HidDevice, write_dev: Option<hidapi::HidDevice>, edge: bool) {
        let first = write_dev.is_some();
        // Over Bluetooth the pad sends a short report until its calibration is read once
        let mut feature = [0u8; 41];
        feature[0] = 0x05;
        let got = dev.get_feature_report(&mut feature);
        log::info!("dualsense: reading input");
        // the same read gives the motion sensors' calibration
        let calibration = got.ok().and_then(|n| motion::Calibration::parse(&feature[..n]));
        if calibration.is_none() {
            log::warn!("motion: no calibration from the pad; using nominal values");
        }
        let mut firmware = [0u8; report::FIRMWARE_REPORT.1];
        firmware[0] = report::FIRMWARE_REPORT.0;
        let firmware =
            dev.get_feature_report(&mut firmware).ok().and_then(|n| report::firmware_version(&firmware[..n]));
        let vibration_v2 = report::has_vibration_v2(edge, firmware);
        log::info!(
            "dualsense: firmware {}, {} motors",
            firmware.map_or("unknown".into(), |v| format!("{}.{}", v >> 8, v & 0xFF)),
            if vibration_v2 { "new" } else { "old" }
        );
        let mut motion = motion::Tracker::new(calibration.unwrap_or_default());
        let mut motion_sent: Option<Instant> = None;
        let mut tracker = touch::Tracker::default();
        let mut buttons = buttons::Tracker::default();
        let name = if edge { "DualSense Edge" } else { "DualSense" };
        self.pads.connected(name, crate::input::labels::Kind::Ps5);
        let mut buf = [0u8; 128];
        let (mut seen, mut touched) = (false, false);
        let mut charge = None;
        // how the pad is connected, known from its input
        let mut bluetooth = None::<bool>;
        let gone = Arc::new(AtomicBool::new(false));
        let mut writer = write_dev;
        let mut writer_thread = None;
        // the time between two reports of a Bluetooth pad, for the log
        let (mut last_input, mut gaps, mut since) = (Instant::now(), Times::default(), Instant::now());
        let send = |events: Vec<(u8, bool, u16, u16)>| {
            if events.is_empty() {
                return;
            }
            let c = (self.client)();
            let plays = self.pads.plays(name);
            for (id, down, x, y) in events.into_iter().filter(|(_, down, ..)| plays || !down) {
                if let Some(c) = &c {
                    c.touch(id, down, x, y);
                }
                self.recorder.touch(id, down, x, y);
            }
        };
        loop {
            // the first one went away: this one is opened again in its place
            let moves_up = !first && self.open.lock().unwrap().iter().all(|(_, first)| !first);
            if bluetooth == Some(true) && since.elapsed() >= Duration::from_secs(10) {
                log::info!(
                    "pad input over Bluetooth: {:.0} reports/s, between them {}",
                    gaps.0.len() as f64 / since.elapsed().as_secs_f64(),
                    gaps.take()
                );
                since = Instant::now();
            }
            match if moves_up { Ok(None) } else { dev.read_timeout(&mut buf, 50).map(Some) } {
                Ok(Some(0)) => continue,
                Ok(Some(n)) => {
                    if bluetooth == Some(true) {
                        gaps.0.push(last_input.elapsed());
                    }
                    last_input = Instant::now();
                    // USB input is report 0x01 of 64 bytes; Bluetooth is 0x31, or a short 0x01
                    if bluetooth.is_none() {
                        let bt = buf[0] == 0x31 || n < 64;
                        bluetooth = Some(bt);
                        if let Some(dev) = writer.take() {
                            self.out.set_link(if bt { Link::Bluetooth } else { Link::Usb });
                            // this pad has not been told anything yet
                            self.out.resend();
                            let (out, gone) = (self.out.clone(), gone.clone());
                            let wire = report::Wire { bluetooth: bt, vibration_v2 };
                            writer_thread = std::thread::Builder::new()
                                .name("dualsense-out".into())
                                .spawn(move || write_reports(&dev, wire, &out, &gone))
                                .ok();
                        }
                    }
                    // motion goes out at most every MOTION_EVERY (the stream sends the newest)
                    if let Some(raw) = motion::parse(&buf[..n]) {
                        let now = Instant::now();
                        let m = motion.update(raw, now);
                        if motion_sent.is_none_or(|t| now.duration_since(t) >= MOTION_EVERY)
                            && self.pads.plays(name)
                            && let Some(c) = (self.client)()
                        {
                            c.motion(m);
                            motion_sent = Some(now);
                        }
                    }
                    let now = battery::parse(&buf[..n]);
                    if first && now != charge {
                        charge = now;
                        *self.out.battery.lock().unwrap() = now;
                    }
                    if let Some(state) = buttons::parse(&buf[..n]) {
                        self.pads.apply(name, buttons.update(state));
                    }
                    let parsed = touch::parse(&buf[..n]);
                    if !seen {
                        seen = true;
                        let kind = if parsed.is_some() { "with touch data" } else { "without touch data" };
                        log::info!("touchpad: report {:#04x}, {n} bytes, {kind}", buf[0]);
                    }
                    if let Some(points) = parsed {
                        let events = tracker.update(points, Instant::now());
                        if !events.is_empty() && !touched {
                            touched = true;
                            log::info!("touchpad: first finger {:?}", events[0]);
                        }
                        send(events);
                    }
                }
                ended => {
                    if let Err(e) = ended {
                        log::info!("dualsense: pad gone ({e})");
                    }
                    if first {
                        self.out.set_link(Link::None);
                        *self.out.battery.lock().unwrap() = None;
                        gone.store(true, Ordering::Relaxed);
                        self.out.wake();
                        if let Some(t) = writer_thread.take() {
                            let _ = t.join();
                        }
                    }
                    send(tracker.lift_all());
                    self.pads.apply(name, buttons.release_all());
                    self.pads.gone(name);
                    break;
                }
            }
        }
    }
}

/// Writes what the console wants the pad to do until the pad is gone: the output report when something
/// changed, and over Bluetooth a haptics report for every 10.67 ms that can be felt (if the waveform goes
/// there). What changed goes first.
fn write_reports(dev: &hidapi::HidDevice, wire: report::Wire, out: &OutputState, gone: &AtomicBool) {
    let bluetooth = wire.bluetooth;
    let mut seq = 0u8;
    if let Err(e) = dev.write(&report::init_report(bluetooth, seq)) {
        log::warn!("pad output: light bar setup: {e}");
    }
    let mut wrote = false;
    let (mut haptics_seq, mut haptics_counter, mut next_haptics) = (0u8, 0u8, Instant::now());
    // how the writes go, for the log
    let (mut reports, mut busy, mut slowest, mut since) = (0u32, Duration::ZERO, Duration::ZERO, Instant::now());
    let (mut changes, mut waited) = (Times::default(), Times::default());
    while !gone.load(Ordering::Relaxed) {
        if let Some((o, wanted)) = out.take() {
            seq = seq.wrapping_add(1);
            let report = report::report(wire, seq, &o);
            let started = Instant::now();
            let written = dev.write(&report);
            if bluetooth {
                changes.0.push(started.elapsed());
                waited.0.push(wanted.elapsed());
            }
            match written {
                Ok(_) if !wrote => {
                    wrote = true;
                    let kind = if bluetooth { "Bluetooth" } else { "USB" };
                    log::info!("pad output: {kind} report written ({} bytes)", report.len());
                }
                Ok(_) => {}
                Err(e) => log::warn!("pad output: {e}"),
            }
        }
        let mut wait = Duration::from_millis(100);
        if bluetooth {
            if Instant::now() >= next_haptics {
                match out.take_bt_haptics() {
                    Some(block) => {
                        if let Block::Loud(frames) = block {
                            let r = report::bt_haptics_report(haptics_seq, haptics_counter, &frames);
                            (haptics_seq, haptics_counter) =
                                (haptics_seq.wrapping_add(1), haptics_counter.wrapping_add(1));
                            let started = Instant::now();
                            if let Err(e) = dev.write(&r) {
                                log::warn!("haptics: Bluetooth report: {e}");
                            }
                            let took = started.elapsed();
                            reports += 1;
                            busy += took;
                            slowest = slowest.max(took);
                        }
                        // on schedule, unless far behind
                        next_haptics += HAPTICS_EVERY;
                        if Instant::now() > next_haptics + 4 * HAPTICS_EVERY {
                            next_haptics = Instant::now();
                        }
                    }
                    None => next_haptics = Instant::now() + HAPTICS_EVERY,
                }
            }
            wait = next_haptics.saturating_duration_since(Instant::now());
            if since.elapsed() >= Duration::from_secs(10) {
                let s = out.take_haptic_stats();
                if s.samples > 0 {
                    log::info!(
                        "haptics over Bluetooth in 10 s: {:.1} s received, {:.1} s of it silent (not sent), {reports} \
                         reports (write {:.1} ms on average, {:.1} ms at most), {} starts + {} short, {} ms dropped",
                        s.samples as f64 / 6000.0,
                        f64::from(s.silent) * HAPTICS_EVERY.as_secs_f64(),
                        busy.as_secs_f64() * 1000.0 / f64::from(reports.max(1)),
                        slowest.as_secs_f64() * 1000.0,
                        s.starts,
                        s.short_starts,
                        s.dropped / 6,
                    );
                }
                if !changes.0.is_empty() {
                    log::info!(
                        "pad output over Bluetooth in 10 s: {} reports, from wanted to written {}; the write alone {}; {} \
                         changes waited",
                        changes.0.len(),
                        waited.take(),
                        changes.take(),
                        out.take_held(),
                    );
                }
                (reports, busy, slowest, since) = (0, Duration::ZERO, Duration::ZERO, Instant::now());
            }
        }
        if !wait.is_zero() {
            out.wait(wait);
        }
    }
}

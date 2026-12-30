//! The DualSense's own HID connection: one thread reads its input reports (touch, motion, and on Bluetooth
//! the buttons), another writes its output reports when the console changed what the pad should do. Writing
//! over Bluetooth takes 15 ms and more on macOS, so it must not hold up the input. They share the pad with
//! gilrs, which reads the buttons on USB.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use psconnector::Client;

use super::{Block, Link, OutputState, battery, buttons, motion, report, touch};

const SONY: u16 = 0x054C;
/// DualSense and DualSense Edge
const PADS: [u16; 2] = [DUALSENSE, EDGE];
const DUALSENSE: u16 = 0x0CE6;
const EDGE: u16 = 0x0DF2;

/// The name of the pad with these ids, if it is one of these. The system's own name can be any pad's (Windows
/// says "HID-compliant game controller").
pub(crate) fn model(vendor: u16, product: u16) -> Option<&'static str> {
    match (vendor, product) {
        (SONY, EDGE) => Some("DualSense Edge"),
        (SONY, DUALSENSE) => Some("DualSense"),
        _ => None,
    }
}

/// Motion is sent at most this often (the pad reports up to 250 times a second; the orientation is still
/// kept from every report).
const MOTION_EVERY: Duration = Duration::from_millis(8);

/// One Bluetooth haptics report holds 32 frames at 3000 Hz.
const HAPTICS_EVERY: Duration = Duration::from_micros(10_667);

/// Starts the pad thread. Runs for the whole program; a pad that is connected later is picked up.
pub(super) fn spawn(
    client: impl Fn() -> Option<Arc<Client>> + Send + 'static,
    recorder: Arc<crate::macros::record::Recorder>,
    out: Arc<OutputState>,
) {
    std::thread::Builder::new()
        .name("dualsense".into())
        .spawn(move || {
            let mut api = match hidapi::HidApi::new() {
                Ok(a) => a,
                Err(e) => {
                    log::warn!("touchpad input unavailable: {e}");
                    return;
                }
            };
            crate::platform::hid::share_devices(&mut api);
            loop {
                let dev = api.refresh_devices().ok().and_then(|_| {
                    let info = api.device_list().find(|d| d.vendor_id() == SONY && PADS.contains(&d.product_id()))?;
                    // a handle of its own for the writer
                    Some((info.open_device(&api).ok()?, info.open_device(&api).ok()?, info.product_id() == EDGE))
                });
                let Some((dev, write_dev, edge)) = dev else {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                };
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
                // on Bluetooth the buttons come from the full report (see buttons)
                let mut buttons = buttons::Tracker::default();
                let apply = |changes: Vec<buttons::Change>| {
                    use buttons::Change;
                    let c = client();
                    for ch in changes {
                        match ch {
                            Change::Button(b, down) => {
                                if let Some(c) = &c {
                                    if down { c.press(b) } else { c.release(b) }
                                }
                                recorder.button(b, down);
                            }
                            Change::Stick { right, x, y } => {
                                if let Some(c) = &c {
                                    c.stick(right, x, y);
                                }
                                recorder.stick(right, x, y);
                            }
                            Change::Trigger { right, value } => {
                                if let Some(c) = &c {
                                    c.trigger(right, value);
                                }
                            }
                        }
                    }
                };
                let mut buf = [0u8; 128];
                let (mut seen, mut touched) = (false, false);
                let mut charge = None;
                // how the pad is connected, known from its input
                let mut bluetooth = None::<bool>;
                let gone = Arc::new(AtomicBool::new(false));
                let mut writer = Some(write_dev);
                let mut writer_thread = None;
                // the longest the buttons of a Bluetooth pad went unread (it reports every few ms), for the log
                let (mut last_input, mut longest, mut inputs, mut since) =
                    (Instant::now(), Duration::ZERO, 0u32, Instant::now());
                let send = |events: Vec<(u8, bool, u16, u16)>| {
                    if events.is_empty() {
                        return;
                    }
                    let c = client();
                    for (id, down, x, y) in events {
                        if let Some(c) = &c {
                            c.touch(id, down, x, y);
                        }
                        recorder.touch(id, down, x, y);
                    }
                };
                loop {
                    if bluetooth == Some(true) && since.elapsed() >= Duration::from_secs(10) {
                        log::info!(
                            "pad input over Bluetooth: {:.0} reports/s, longest gap {:.1} ms in 10 s",
                            f64::from(inputs) / since.elapsed().as_secs_f64(),
                            longest.as_secs_f64() * 1000.0
                        );
                        (longest, inputs, since) = (Duration::ZERO, 0, Instant::now());
                    }
                    match dev.read_timeout(&mut buf, 50) {
                        Ok(0) => continue,
                        Ok(n) => {
                            longest = longest.max(last_input.elapsed());
                            last_input = Instant::now();
                            inputs += 1;
                            // USB input is report 0x01 of 64 bytes; Bluetooth is 0x31, or a short 0x01
                            if bluetooth.is_none() {
                                let bt = buf[0] == 0x31 || n < 64;
                                bluetooth = Some(bt);
                                out.set_link(if bt { Link::Bluetooth } else { Link::Usb });
                                // this pad has not been told anything yet
                                out.resend();
                                if let Some(dev) = writer.take() {
                                    let (out, gone) = (out.clone(), gone.clone());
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
                                    && let Some(c) = client()
                                {
                                    c.motion(m);
                                    motion_sent = Some(now);
                                }
                            }
                            let now = battery::parse(&buf[..n]);
                            if now != charge {
                                charge = now;
                                *out.battery.lock().unwrap() = now;
                            }
                            if bluetooth == Some(true)
                                && let Some(state) = buttons::parse(&buf[..n])
                            {
                                apply(buttons.update(state));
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
                        Err(e) => {
                            log::info!("dualsense: pad gone ({e})");
                            out.set_link(Link::None);
                            *out.battery.lock().unwrap() = None;
                            gone.store(true, Ordering::Relaxed);
                            out.wake();
                            if let Some(t) = writer_thread.take() {
                                let _ = t.join();
                            }
                            send(tracker.lift_all());
                            if bluetooth == Some(true) {
                                apply(buttons.release_all());
                            }
                            break;
                        }
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        })
        .expect("dualsense thread");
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
    let mut changes = (0u32, Duration::ZERO, Duration::ZERO);
    while !gone.load(Ordering::Relaxed) {
        if let Some(o) = out.take() {
            seq = seq.wrapping_add(1);
            let report = report::report(wire, seq, &o);
            let started = Instant::now();
            let written = dev.write(&report);
            let took = started.elapsed();
            changes = (changes.0 + 1, changes.1 + took, changes.2.max(took));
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
                if changes.0 > 0 {
                    log::info!(
                        "pad output over Bluetooth in 10 s: {} reports (write {:.1} ms on average, {:.1} ms at most)",
                        changes.0,
                        changes.1.as_secs_f64() * 1000.0 / f64::from(changes.0),
                        changes.2.as_secs_f64() * 1000.0,
                    );
                }
                changes = (0, Duration::ZERO, Duration::ZERO);
                (reports, busy, slowest, since) = (0, Duration::ZERO, Duration::ZERO, Instant::now());
            }
        }
        if !wait.is_zero() {
            out.wait(wait);
        }
    }
}

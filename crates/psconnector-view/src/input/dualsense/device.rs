//! The DualSense's own HID connection: one thread reads its input reports (touch, motion, and on Bluetooth
//! the buttons) and writes its output report when the console changed what the pad should do. It shares
//! the pad with gilrs, which reads the buttons on USB.

use std::sync::Arc;
use std::time::{Duration, Instant};

use psconnector::Client;

use super::{Link, OutputState, buttons, motion, report, touch};

const SONY: u16 = 0x054C;
/// DualSense and DualSense Edge
const PADS: [u16; 2] = [0x0CE6, 0x0DF2];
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
            #[cfg(target_os = "macos")]
            api.set_open_exclusive(false);
            loop {
                let dev = api.refresh_devices().ok().and_then(|_| {
                    let info = api.device_list().find(|d| d.vendor_id() == SONY && PADS.contains(&d.product_id()))?;
                    info.open_device(&api).ok()
                });
                let Some(dev) = dev else {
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
                // the console's trigger effects and light bar go out between input reads (which come every
                // few ms); the report format depends on how the pad is connected, known from its input
                let (mut bluetooth, mut out_seq, mut wrote) = (None::<bool>, 0u8, false);
                // Bluetooth haptics: a report every 10.67 ms while there are samples
                let (mut haptics_seq, mut haptics_counter, mut next_haptics) = (0u8, 0u8, Instant::now());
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
                    if let Some(bt) = bluetooth
                        && let Some(o) = out.take()
                    {
                        let report = report::report(bt, out_seq, &o);
                        out_seq = out_seq.wrapping_add(1);
                        match dev.write(&report) {
                            Ok(_) if !wrote => {
                                wrote = true;
                                log::info!(
                                    "pad output: {} report written ({} bytes)",
                                    if bt { "Bluetooth" } else { "USB" },
                                    report.len()
                                );
                            }
                            Ok(_) => {}
                            Err(e) => log::warn!("pad output: {e}"),
                        }
                    }
                    if bluetooth == Some(true) && Instant::now() >= next_haptics {
                        match out.take_bt_haptics() {
                            Some(frames) => {
                                let r = report::bt_haptics_report(haptics_seq, haptics_counter, &frames);
                                (haptics_seq, haptics_counter) =
                                    (haptics_seq.wrapping_add(1), haptics_counter.wrapping_add(1));
                                if let Err(e) = dev.write(&r) {
                                    log::warn!("haptics: Bluetooth report: {e}");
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
                    // input comes every few ms anyway; while haptics play, wake up in time for the next report
                    let wait = if bluetooth == Some(true) { 4 } else { 50 };
                    match dev.read_timeout(&mut buf, wait) {
                        Ok(0) => continue,
                        Ok(n) => {
                            // USB input is report 0x01 of 64 bytes; Bluetooth is 0x31, or a short 0x01
                            if bluetooth.is_none() {
                                let bt = buf[0] == 0x31 || n < 64;
                                bluetooth = Some(bt);
                                out.set_link(if bt { Link::Bluetooth } else { Link::Usb });
                                let init = report::init_report(bt, out_seq);
                                out_seq = out_seq.wrapping_add(1);
                                if let Err(e) = dev.write(&init) {
                                    log::warn!("pad output: light bar setup: {e}");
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

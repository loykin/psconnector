//! Nintendo's Switch 2 Pro Controller on a cable. It says nothing until it is told to start, on a USB interface
//! beside its HID one; from then on its reports are read here. The commands and the report are as SDL has them
//! (`SDL_hidapi_switch2.c`); its release 3.4 cannot open this pad on macOS, and elsewhere only with libusb.
//!
//! `generic` sees it connected and hands it over ([`take`]). Once SDL can read it, this can go.

mod report;

use std::sync::Arc;

use crate::input::labels::Kind;
use crate::input::pads::Pads;
use crate::platform;

const NINTENDO: u16 = 0x057E;
const PRO: u16 = 0x2069;
const NAME: &str = "Switch 2 Pro";

/// The USB interface that takes commands
const COMMANDS: u8 = 1;
/// Reports as the Pro Controller's own (9)
const REPORT_FORMAT: [u8; 12] = [0x03, 0x91, 0, 0x0A, 0, 4, 0, 0, report::ID, 0, 0, 0];
const START: [u8; 16] = [0x03, 0x91, 0, 0x0D, 0, 8, 0, 0, 1, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];

pub(crate) fn is(vendor: u16, product: u16) -> bool {
    (vendor, product) == (NINTENDO, PRO)
}

/// Reads the pad that was just connected until it is gone.
pub(crate) fn take(pads: Arc<Pads>) {
    let started = std::thread::Builder::new().name("switch2".into()).spawn(move || {
        log::info!("game controller: {NAME}");
        pads.connected(NAME, Kind::Switch);
        pads.has(NAME, report::extra_buttons());
        if let Err(e) = run(&pads) {
            log::warn!("{NAME}: {e}");
        }
        pads.gone(NAME);
    });
    if let Err(e) = started {
        log::warn!("{NAME}: {e}");
    }
}

fn run(pads: &Pads) -> Result<(), hidapi::HidError> {
    // the sticks' middle and travel: from the factory, then as the player set them on a console
    let reads = [0x1_3080, 0x1_30C0, 0x1F_C040, 0x1F_C080].map(report::read_memory);
    let commands: Vec<&[u8]> = reads.iter().map(|c| c.as_slice()).chain([&REPORT_FORMAT[..], &START]).collect();
    let sticks = match platform::usb_pad::exchange(NINTENDO, PRO, COMMANDS, &commands) {
        Some(replies) => {
            log::info!("{NAME}: started");
            report::Calibration::of(&replies)
        }
        None => {
            // another program may have started it
            log::warn!("{NAME}: it could not be told to start");
            Default::default()
        }
    };
    let dev = {
        let _one = platform::hid::one_at_a_time();
        let mut api = hidapi::HidApi::new()?;
        platform::hid::share_devices(&mut api);
        api.open(NINTENDO, PRO)?
    };
    let mut tracker = report::Tracker::new(sticks);
    let mut buf = [0u8; 64];
    let mut seen = false;
    loop {
        let n = match dev.read_timeout(&mut buf, 1000) {
            Ok(n) => n,
            Err(e) => {
                log::info!("{NAME}: gone ({e})");
                return Ok(());
            }
        };
        if n > 0 && !std::mem::replace(&mut seen, true) {
            log::info!("{NAME}: report {:#04x}, {n} bytes", buf[0]);
        }
        pads.apply(NAME, tracker.update(&buf[..n]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a pad connected by cable: it starts, and sends reports that are understood.
    #[test]
    #[ignore = "requires a Switch 2 Pro Controller on a cable"]
    fn a_connected_pad_starts_and_reports() {
        let commands = [&report::read_memory(0x1_3080)[..], &REPORT_FORMAT, &START];
        let replies = platform::usb_pad::exchange(NINTENDO, PRO, COMMANDS, &commands).expect("its commands are taken");
        eprintln!("replies of {:?} bytes", replies.iter().map(Vec::len).collect::<Vec<_>>());
        assert!(replies[0].len() >= 0x50, "the calibration is read");
        let dev = hidapi::HidApi::new().unwrap().open(NINTENDO, PRO).unwrap();
        let mut buf = [0; 64];
        for _ in 0..5 {
            let n = dev.read_timeout(&mut buf, 1000).unwrap();
            eprintln!("{n} bytes: {:02x?}", &buf[..12]);
            assert!(n >= 12 && buf[0] == report::ID);
        }
    }
}

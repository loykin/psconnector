//! The paddles of an Xbox Elite Series 2 on Bluetooth. The system's gamepad interfaces leave them out; the pad sends
//! them on a Bluetooth LE characteristic of its own, which older firmware (classic Bluetooth) does not have.
//!
//! The characteristic and its report are as PadForge's SDL has them (`SDL_xinput_paddle_gatt.cpp`, zlib licence).
//! The only thing written to the pad is the standard switch for the characteristic's notifications.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Weak};
use std::time::Duration;

use windows::Devices::Bluetooth::BluetoothConnectionStatus;
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattClientCharacteristicConfigurationDescriptorValue as Notifications, GattCommunicationStatus,
    GattDeviceService, GattValueChangedEventArgs,
};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::E_FAIL;
use windows_core::{GUID, Ref, Result};

const SERVICE: GUID = GUID::from_u128(0x00000001_5f60_4c4f_9c83_a7953298d40d);
const REPORTS: GUID = GUID::from_u128(0x00000005_5f60_4c4f_9c83_a7953298d40d);

/// The system can list what a pad has a while after the pad itself. One without the characteristic by then has none.
const LOOK: [Duration; 5] =
    [Duration::ZERO, Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8)];
/// Once it was there, it is looked for again this long after it was lost, as long as the pad is connected.
const AGAIN: Duration = Duration::from_secs(5);
/// How often the reading thread sees whether it is still wanted
const CHECK: Duration = Duration::from_millis(500);

/// Reads the paddles on a thread of its own until it is dropped.
pub(crate) struct PaddleReader {
    events: Receiver<[bool; 4]>,
    _wanted: Arc<()>,
}

impl PaddleReader {
    pub(crate) fn start() -> Option<Self> {
        let (to, events) = channel();
        let wanted = Arc::new(());
        let still = Arc::downgrade(&wanted);
        let started = std::thread::Builder::new().name("paddles".into()).spawn(move || run(&to, &still));
        if let Err(e) = started {
            log::warn!("Xbox Elite paddles: {e}");
            return None;
        }
        Some(Self { events, _wanted: wanted })
    }

    pub(crate) fn next(&self) -> Option<[bool; 4]> {
        self.events.try_recv().ok()
    }
}

fn run(to: &Sender<[bool; 4]>, wanted: &Weak<()>) {
    let (mut tries, mut seen) = (LOOK.iter(), false);
    loop {
        let after = match tries.next() {
            Some(after) => *after,
            None if seen => AGAIN,
            None => {
                log::info!("Xbox Elite paddles: not to be read: older firmware, or another program reads them");
                return;
            }
        };
        std::thread::sleep(after);
        if wanted.strong_count() == 0 {
            return;
        }
        match find() {
            Ok(Some(service)) => {
                seen = true;
                if let Err(e) = read(&service, to, wanted) {
                    log::warn!("Xbox Elite paddles: {e}");
                }
                // what was held would stay down
                let _ = to.send([false; 4]);
                let _ = service.Close();
            }
            Ok(None) => {}
            Err(e) => log::warn!("Xbox Elite paddles: {e}"),
        }
    }
}

/// The paddles' service of a pad that is connected.
fn find() -> Result<Option<GattDeviceService>> {
    let having = GattDeviceService::GetDeviceSelectorFromUuid(SERVICE)?;
    for device in DeviceInformation::FindAllAsyncAqsFilter(&having)?.join()? {
        // paired pads that are switched off are in the list too
        let service = match GattDeviceService::FromIdAsync(&device.Id()?)?.join() {
            Ok(service) => service,
            // nothing, and no error: another program has it open
            Err(e) if e.code().is_ok() => continue,
            Err(e) => return Err(e),
        };
        if connected(&service)? {
            return Ok(Some(service));
        }
        service.Close()?;
    }
    Ok(None)
}

fn connected(service: &GattDeviceService) -> Result<bool> {
    Ok(service.Device()?.ConnectionStatus()? == BluetoothConnectionStatus::Connected)
}

/// Passes the reports on until the pad is gone or nobody wants them.
fn read(service: &GattDeviceService, to: &Sender<[bool; 4]>, wanted: &Weak<()>) -> Result<()> {
    let found = service.GetCharacteristicsForUuidAsync(REPORTS)?.join()?;
    done(found.Status()?)?;
    let reports = found.Characteristics()?.GetAt(0)?;
    let held_to = to.clone();
    let handler = TypedEventHandler::new(move |_: Ref<GattCharacteristic>, args: Ref<GattValueChangedEventArgs>| {
        if let Some(held) = parse(&bytes(args.ok()?)?) {
            let _ = held_to.send(held);
        }
        Ok(())
    });
    let token = reports.ValueChanged(&handler)?;
    let result = switch_on(&reports).and_then(|()| {
        log::info!("Xbox Elite paddles: reading them");
        let _ = to.send([false; 4]);
        while wanted.strong_count() > 0 && connected(service)? {
            std::thread::sleep(CHECK);
        }
        Ok(())
    });
    let _ = reports.RemoveValueChanged(token);
    result
}

fn switch_on(reports: &GattCharacteristic) -> Result<()> {
    let now = reports.ReadClientCharacteristicConfigurationDescriptorAsync()?.join()?;
    done(now.Status()?)?;
    // the system keeps the last value, and does not send the same one to the pad again
    if now.ClientCharacteristicConfigurationDescriptor()? == Notifications::Notify {
        done(reports.WriteClientCharacteristicConfigurationDescriptorAsync(Notifications::None)?.join()?)?;
    }
    done(reports.WriteClientCharacteristicConfigurationDescriptorAsync(Notifications::Notify)?.join()?)
}

fn done(status: GattCommunicationStatus) -> Result<()> {
    if status == GattCommunicationStatus::Success {
        return Ok(());
    }
    Err(windows_core::Error::new(E_FAIL, format!("the pad did not answer (status {})", status.0)))
}

fn bytes(args: &GattValueChangedEventArgs) -> Result<Vec<u8>> {
    let value = args.CharacteristicValue()?;
    let mut bytes = vec![0; value.Length()? as usize];
    DataReader::FromBuffer(&value)?.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

/// Paddles 1 to 4; None if it is not a report that is known.
fn parse(report: &[u8]) -> Option<[bool; 4]> {
    const LENGTH: usize = 17;
    const PADDLES: usize = 14;
    const PROFILE: usize = 15;
    if report.len() != LENGTH {
        return None;
    }
    // with a profile on they press that profile's buttons, which come from the system: not both (SDL does the same)
    let on = report[PROFILE] == 0;
    Some([1, 2, 4, 8].map(|bit| on && report[PADDLES] & bit != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paddles_count_while_no_profile_is_on() {
        let mut report = [0; 17];
        report[14] = 0b1001;
        assert_eq!(parse(&report), Some([true, false, false, true]));
        report[15] = 1;
        assert_eq!(parse(&report), Some([false; 4]));
        assert_eq!(parse(&report[..16]), None);
    }

    /// The system's calls work, whether or not a pad is there.
    #[test]
    fn looking_for_a_pad_does_not_fail() {
        find().unwrap();
    }

    /// Says which paddles are pressed for a while.
    #[test]
    #[ignore = "needs an Xbox Elite with newer firmware on Bluetooth"]
    fn connected_paddles() {
        let _ = env_logger::builder().filter_level(log::LevelFilter::Info).try_init();
        let reader = PaddleReader::start().unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(40);
        while std::time::Instant::now() < until {
            match reader.next() {
                Some(held) => println!("{held:?}"),
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }
}

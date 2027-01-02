//! The permission to read keyboards (Input Monitoring).

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOHIDCheckAccess(request: u32) -> u32;
    fn IOHIDRequestAccess(request: u32) -> bool;
}

/// `kIOHIDRequestTypeListenEvent`
const LISTEN: u32 = 1;
/// `kIOHIDAccessTypeGranted`
const GRANTED: u32 = 0;

pub(in super::super) fn may_read_keyboards() -> bool {
    // SAFETY: takes a number and answers with one
    unsafe { IOHIDCheckAccess(LISTEN) == GRANTED }
}

pub(in super::super) fn ask_to_read_keyboards() {
    // on a thread of its own, should it wait for the answer
    let asking = std::thread::Builder::new().name("ask".into()).spawn(|| {
        // SAFETY: as above
        let allowed = unsafe { IOHIDRequestAccess(LISTEN) };
        log::info!("asked macOS for Input Monitoring: {}", if allowed { "allowed" } else { "not allowed yet" });
    });
    drop(asking);
}

//! The decode thread's scheduling class. Under load macOS gives the CPU first to threads of a higher QoS
//! class; the decode thread produces every frame the user sees, so it asks for the class of user-interactive
//! work. `PSCONNECTOR_DECODE_QOS=0` leaves the default class, to compare the two.

use log::{info, warn};

/// `QOS_CLASS_USER_INTERACTIVE` from `<sys/qos.h>`
const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;

unsafe extern "C" {
    /// `<pthread/qos.h>`: sets the calling thread's QoS class; 0 on success, an errno otherwise.
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
}

/// Called once by the runtime on the decode thread, before the first unit.
pub(crate) fn decode_thread_started() {
    if std::env::var("PSCONNECTOR_DECODE_QOS").is_ok_and(|v| v == "0") {
        info!("decode thread: default QoS class (PSCONNECTOR_DECODE_QOS=0)");
        return;
    }
    // SAFETY: changes only the calling thread's scheduling class; takes and returns plain integers.
    match unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) } {
        0 => info!("decode thread: QoS class user-interactive"),
        e => warn!("decode thread: could not set QoS class user-interactive (errno {e})"),
    }
}

//! Presses of a mouse button that winit does not report: on the window's title bar, on the menu bar and in other
//! apps.

use std::ptr::null_mut;

use block2::RcBlock;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, rc::Retained};
use objc2_foundation::{NSPoint, NSRect, NSString};

/// NSEventMaskLeftMouseDown, Right and Other
const DOWN: u64 = 1 << 1 | 1 << 3 | 1 << 25;

/// Calls `pressed` at each of them, on the main thread, from now on.
pub(crate) fn watch_outside_presses(pressed: impl Fn() + Send + Sync + 'static) {
    let pressed: &'static _ = Box::leak(Box::new(pressed));
    let (Some(events), Some(center)) = (AnyClass::get(c"NSEvent"), AnyClass::get(c"NSNotificationCenter")) else {
        return;
    };
    let own = RcBlock::new(move |event: *mut AnyObject| -> *mut AnyObject {
        // SAFETY: AppKit passes the event, which is alive during the call
        if unsafe { beside_content(event) } {
            pressed();
        }
        event
    });
    let others = RcBlock::new(move |_: *mut AnyObject| pressed());
    let menu = RcBlock::new(move |_: *mut AnyObject| pressed());
    let name = NSString::from_str("NSMenuDidBeginTrackingNotification");
    // SAFETY: plain AppKit calls with blocks of the signatures they ask for. What they return ends the watching when
    // given back, so it is kept for good.
    unsafe {
        let own: Option<Retained<AnyObject>> =
            msg_send![events, addLocalMonitorForEventsMatchingMask: DOWN, handler: &*own];
        let others: Option<Retained<AnyObject>> =
            msg_send![events, addGlobalMonitorForEventsMatchingMask: DOWN, handler: &*others];
        let center: *mut AnyObject = msg_send![center, defaultCenter];
        let none: *mut AnyObject = null_mut();
        let menu: Option<Retained<AnyObject>> =
            msg_send![center, addObserverForName: &*name, object: none, queue: none, usingBlock: &*menu];
        std::mem::forget((own, others, menu));
    }
}

/// Whether an event of this app is on no window, or on a window's frame.
unsafe fn beside_content(event: *mut AnyObject) -> bool {
    unsafe {
        let window: *mut AnyObject = msg_send![event, window];
        if window.is_null() {
            return true;
        }
        let at: NSPoint = msg_send![event, locationInWindow];
        let content: NSRect = msg_send![window, contentLayoutRect];
        at.x < content.origin.x
            || at.y < content.origin.y
            || at.x > content.origin.x + content.size.width
            || at.y > content.origin.y + content.size.height
    }
}

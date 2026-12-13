//! The guide's own window on macOS: finding a window of the app (eframe does not hand out a second
//! viewport's handle) and moving the guide's web view into it.

use std::ffi::{CStr, c_char};

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject};
use wry::WebViewExtMacOS as _;
use wry::raw_window_handle::RawWindowHandle;

/// An NSWindow of this app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeWindow(*mut AnyObject);

/// The app's window with this title, if it is open.
pub(crate) fn window_named(title: &str) -> Option<NativeWindow> {
    let class = AnyClass::get(c"NSApplication")?;
    // SAFETY: AppKit reads on the main thread (eframe runs every viewport there)
    unsafe {
        let app: *mut AnyObject = msg_send![class, sharedApplication];
        if app.is_null() {
            return None;
        }
        let windows: *mut AnyObject = msg_send![app, windows];
        if windows.is_null() {
            return None;
        }
        let count: usize = msg_send![windows, count];
        for i in 0..count {
            let w: *mut AnyObject = msg_send![windows, objectAtIndex: i];
            if w.is_null() {
                continue;
            }
            let t: *mut AnyObject = msg_send![w, title];
            if t.is_null() {
                continue;
            }
            let utf8: *const c_char = msg_send![t, UTF8String];
            if !utf8.is_null() && CStr::from_ptr(utf8).to_str() == Ok(title) {
                return Some(NativeWindow(w));
            }
        }
    }
    None
}

/// The NSWindow holding a view (the main window, from eframe's handle).
pub(crate) fn window_of(handle: RawWindowHandle) -> Option<NativeWindow> {
    let RawWindowHandle::AppKit(h) = handle else { return None };
    // SAFETY: the handle's view is alive while eframe's frame is
    let w: *mut AnyObject = unsafe { msg_send![h.ns_view.as_ptr().cast::<AnyObject>(), window] };
    (!w.is_null()).then_some(NativeWindow(w))
}

/// Moves the web view into `window`'s content view.
pub(crate) fn reparent(view: &wry::WebView, window: NativeWindow) -> bool {
    view.reparent(window.0.cast()).is_ok()
}

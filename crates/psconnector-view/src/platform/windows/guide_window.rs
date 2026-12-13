//! The guide's own window on Windows: finding a window of the app (eframe does not hand out a second
//! viewport's handle) and moving the guide's web view (WebView2) into it.

use wry::WebViewExtWindows as _;
use wry::raw_window_handle::RawWindowHandle;

/// A window (HWND) of this app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeWindow(isize);

type Hwnd = isize;
type EnumProc = unsafe extern "system" fn(Hwnd, isize) -> i32;

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumThreadWindows(thread: u32, each: EnumProc, param: isize) -> i32;
    fn GetWindowTextW(hwnd: Hwnd, text: *mut u16, max: i32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

struct Search<'a> {
    title: &'a [u16],
    found: Option<Hwnd>,
}

unsafe extern "system" fn each(hwnd: Hwnd, param: isize) -> i32 {
    // SAFETY: `param` is the `Search` passed to EnumThreadWindows below, alive for the call
    let search = unsafe { &mut *(param as *mut Search<'_>) };
    let mut text = [0u16; 256];
    // SAFETY: the buffer's length is given
    let n = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
    if n > 0 && &text[..n as usize] == search.title {
        search.found = Some(hwnd);
        return 0;
    }
    1
}

/// The app's window with this title, if it is open. eframe makes its windows on the main thread, which is
/// the thread calling this.
pub(crate) fn window_named(title: &str) -> Option<NativeWindow> {
    let title: Vec<u16> = title.encode_utf16().collect();
    let mut search = Search { title: &title, found: None };
    // SAFETY: plain Win32 enumeration of this thread's top-level windows
    unsafe { EnumThreadWindows(GetCurrentThreadId(), each, &mut search as *mut Search<'_> as isize) };
    search.found.map(NativeWindow)
}

/// The window behind eframe's handle (the main window).
pub(crate) fn window_of(handle: RawWindowHandle) -> Option<NativeWindow> {
    let RawWindowHandle::Win32(h) = handle else { return None };
    Some(NativeWindow(h.hwnd.get()))
}

/// Makes the web view a child of `window`.
pub(crate) fn reparent(view: &wry::WebView, window: NativeWindow) -> bool {
    view.reparent(window.0).is_ok()
}

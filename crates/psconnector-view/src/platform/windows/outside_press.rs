//! Presses of a mouse button that winit does not report: on the window's title bar and frame. One in another app
//! takes the focus, which winit reports.

use std::sync::OnceLock;

type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(kind: i32, each: HookProc, module: isize, thread: u32) -> isize;
    fn CallNextHookEx(hook: isize, code: i32, message: usize, about: isize) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

const WH_MOUSE: i32 = 7;
/// WM_NCLBUTTONDOWN, WM_NCRBUTTONDOWN and WM_NCMBUTTONDOWN
const DOWN: [usize; 3] = [0xA1, 0xA4, 0xA7];

static PRESSED: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Calls `pressed` at each of them, on the window's thread, from now on. Called on that thread.
pub(crate) fn watch_outside_presses(pressed: impl Fn() + Send + Sync + 'static) {
    if PRESSED.set(Box::new(pressed)).is_ok() {
        // SAFETY: a hook for this thread alone, with a function that lives as long as the program
        unsafe { SetWindowsHookExW(WH_MOUSE, each, 0, GetCurrentThreadId()) };
    }
}

unsafe extern "system" fn each(code: i32, message: usize, about: isize) -> isize {
    if code >= 0
        && DOWN.contains(&message)
        && let Some(pressed) = PRESSED.get()
    {
        pressed();
    }
    // SAFETY: what Windows passed, handed on
    unsafe { CallNextHookEx(0, code, message, about) }
}

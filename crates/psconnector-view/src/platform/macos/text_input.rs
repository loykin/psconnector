//! Text input on macOS: keeps the system's input method connected to the window while a text field has the
//! keyboard, and only then.
//!
//! winit leaves the view's `NSTextInputContext` to AppKit, which is not enough for the Korean input method:
//!
//! - After the guide's page had the keyboard, no context was active when it came back to the window. The keys
//!   did not reach the input method, and every letter came out as a separate jamo (ㅇㅓㄹㅁㅏ). So the context
//!   is checked when a field takes the keyboard and before each key, and connected again
//!   (as in herdrdev/herdr-app#1134).
//! - AppKit tells input methods that the text already typed can be replaced (TSM document access), which winit's
//!   view cannot do. The Korean one then inserted the first jamo after a change of input source by itself
//!   (ㅇㅓㄹ; ghostty-org/ghostty#13235). Without that property it composes from the first key.
//! - The first key after the context is activated can come before the input method is ready, with the same
//!   result. Given the key again, it starts the syllable. The first try leaves nothing behind: winit's view
//!   ignores inserted text while it has no marked text.
//! - winit forgets a syllable in progress when a field loses the keyboard, but the input method does not, and
//!   put it into the next field. It is told to drop it.
//! - Enter on a syllable in progress ends it, and winit keeps the key to itself: right for Japanese and Chinese,
//!   where it picks a candidate, but in Korean the same key also is the Enter. The view gets it again.
//!
//! With no field focused the context is off, as in Chromium: macOS has no place in the window for the input
//! source's label.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel};

type KeyDown = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);

static ORIGINAL: OnceLock<Imp> = OnceLock::new();
/// A text field of the app has the keyboard
static WANTED: AtomicBool = AtomicBool::new(false);
/// A syllable was in progress after the last key
static COMPOSING: AtomicBool = AtomicBool::new(false);

/// The input method has started a syllable since the context was last activated
static READY: AtomicBool = AtomicBool::new(false);

/// `kTSMDocumentSupportDocumentAccessPropertyTag`
const DOCUMENT_ACCESS: u32 = u32::from_be_bytes(*b"dapy");

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TSMGetActiveDocument() -> *mut c_void;
    fn TSMGetDocumentProperty(document: *mut c_void, tag: u32, size: u32, actual: *mut u32, value: *mut c_void) -> i32;
    fn TSMRemoveDocumentProperty(document: *mut c_void, tag: u32) -> i32;
}

/// Tells whether a text field has the keyboard (each frame, main thread).
pub(crate) fn set_text_input(on: bool) {
    install();
    let was = WANTED.swap(on, Ordering::Relaxed);
    // SAFETY: AppKit calls on the main thread; a window's first responder and a context's client are alive
    unsafe {
        if on && !was {
            let view = focused_view();
            if is_window_view(view) {
                connect(msg_send![view, inputContext]);
            }
        } else if !on {
            let context = current_context();
            if !context.is_null() && is_window_view(msg_send![context, client]) {
                remove_document_access();
                let _: () = msg_send![context, discardMarkedText];
                let _: () = msg_send![context, deactivate];
            }
        }
    }
}

/// The active text input context, or null.
unsafe fn current_context() -> *mut AnyObject {
    match AnyClass::get(c"NSTextInputContext") {
        Some(class) => unsafe { msg_send![class, currentInputContext] },
        None => std::ptr::null_mut(),
    }
}

/// What has the keyboard in the window in front, or null.
unsafe fn focused_view() -> *mut AnyObject {
    let Some(class) = AnyClass::get(c"NSApplication") else { return std::ptr::null_mut() };
    unsafe {
        let app: *mut AnyObject = msg_send![class, sharedApplication];
        let window: *mut AnyObject = msg_send![app, keyWindow];
        if window.is_null() { window } else { msg_send![window, firstResponder] }
    }
}

/// Whether it is the view winit draws in (not the guide's page).
unsafe fn is_window_view(view: *mut AnyObject) -> bool {
    let Some(class) = AnyClass::get(c"WinitView") else { return false };
    !view.is_null() && unsafe { msg_send![view, isKindOfClass: class] }
}

/// Connects the input method to `context` if it is not. A connected one is left alone: activating it again
/// would end a syllable in progress.
unsafe fn connect(context: *mut AnyObject) {
    if context.is_null() {
        return;
    }
    unsafe {
        if current_context() != context || TSMGetActiveDocument().is_null() {
            reactivate(context);
        }
        if remove_document_access() {
            // an input method reads the property when the context is activated
            reactivate(context);
        }
    }
}

unsafe fn reactivate(context: *mut AnyObject) {
    READY.store(false, Ordering::Relaxed);
    unsafe {
        let _: () = msg_send![context, deactivate];
        let _: () = msg_send![context, activate];
    }
}

/// Takes document access off the active context. True when it was there.
unsafe fn remove_document_access() -> bool {
    unsafe {
        let document = TSMGetActiveDocument();
        if document.is_null() {
            return false;
        }
        let (mut size, mut value) = (0_u32, 0_u32);
        let there = TSMGetDocumentProperty(document, DOCUMENT_ACCESS, 4, &mut size, (&raw mut value).cast()) == 0;
        there && TSMRemoveDocumentProperty(document, DOCUMENT_ACCESS) == 0
    }
}

/// Gives the key to the input method ahead of winit. True when it started a syllable: the view has reported
/// it, and the key is used up. If not, winit gives it again.
unsafe fn start_syllable(view: *mut AnyObject, event: *mut AnyObject) -> bool {
    const COMMAND_OR_CONTROL: usize = 1 << 20 | 1 << 18;
    let (Some(array), true) = (AnyClass::get(c"NSArray"), !event.is_null()) else { return false };
    unsafe {
        let modifiers: usize = msg_send![event, modifierFlags];
        if modifiers & COMMAND_OR_CONTROL != 0 {
            return false;
        }
        let events: *mut AnyObject = msg_send![array, arrayWithObject: event];
        let _: () = msg_send![view, interpretKeyEvents: events];
        msg_send![view, hasMarkedText]
    }
}

/// Return or the keypad's Enter, typed with a Korean input method.
unsafe fn is_korean_enter(view: *mut AnyObject, event: *mut AnyObject) -> bool {
    if event.is_null() {
        return false;
    }
    unsafe {
        let key: u16 = msg_send![event, keyCode];
        let context: *mut AnyObject = msg_send![view, inputContext];
        if !matches!(key, 36 | 76) || context.is_null() {
            return false;
        }
        let source: *mut AnyObject = msg_send![context, selectedKeyboardInputSource];
        if source.is_null() {
            return false;
        }
        let name: *const std::ffi::c_char = msg_send![source, UTF8String];
        !name.is_null() && std::ffi::CStr::from_ptr(name).to_string_lossy().contains("Korean")
    }
}

unsafe extern "C-unwind" fn key_down(view: *mut AnyObject, cmd: Sel, event: *mut AnyObject) {
    // SAFETY: AppKit calls this with the view and its event; the original has this signature
    unsafe {
        let original: KeyDown = std::mem::transmute(*ORIGINAL.get().expect("installed"));
        // the guide's page passes on keys it has no use for: the keyboard, and the input method, stay with it
        if !WANTED.load(Ordering::Relaxed) || focused_view() != view {
            return original(view, cmd, event);
        }
        let marked: bool = msg_send![view, hasMarkedText];
        if !marked {
            let context: *mut AnyObject = msg_send![view, inputContext];
            connect(context);
            if COMPOSING.load(Ordering::Relaxed) && !context.is_null() {
                let _: () = msg_send![context, discardMarkedText];
            }
        }
        let started = !marked && !READY.load(Ordering::Relaxed) && start_syllable(view, event);
        if !started {
            original(view, cmd, event);
            let ended: bool = msg_send![view, hasMarkedText];
            if marked && !ended && is_korean_enter(view, event) {
                original(view, cmd, event);
            }
        }
        let marked: bool = msg_send![view, hasMarkedText];
        COMPOSING.store(marked, Ordering::Relaxed);
        READY.fetch_or(marked, Ordering::Relaxed);
    }
}

/// Wraps winit's `keyDown:` (once; the class is there from the first window on).
fn install() {
    if ORIGINAL.get().is_some() {
        return;
    }
    let Some(method) = AnyClass::get(c"WinitView").and_then(|c| c.instance_method(sel!(keyDown:))) else { return };
    // the original first: the replacement may run as soon as it is in place
    let _ = ORIGINAL.set(method.implementation());
    let hook: KeyDown = key_down;
    // SAFETY: the replacement has the method's signature and calls the original
    unsafe { method.set_implementation(std::mem::transmute::<KeyDown, Imp>(hook)) };
}

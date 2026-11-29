//! macOS additions to the sign-in window: an Edit menu, and a WebCrypto key so the keychain is not asked.

pub(crate) fn run() -> ! {
    // macOS only routes ⌘C / ⌘V / ⌘A to the web view through the app menu, so give the window one
    super::super::web_view::run(edit_menu, webcrypto_key::provide)
}

/// Sony's page uses WebCrypto, and by default WebKit then reads (or makes) a "WebCrypto Master Key" in the
/// login keychain. For an app without a stable signature, macOS asks for permission every time. WebKit
/// skips the keychain when the navigation delegate hands over a key itself (`_webCryptoMasterKeyForWebView:`),
/// so the sign-in window gives it a random key of its own. The session is private and keeps nothing, so
/// a new key each run is fine.
mod webcrypto_key {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::OnceLock;

    use block2::DynBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{msg_send, sel};
    use objc2_foundation::NSData;
    use wry::WebViewExtMacOS;

    fn key() -> &'static [u8; 16] {
        static KEY: OnceLock<[u8; 16]> = OnceLock::new();
        KEY.get_or_init(|| {
            // RandomState is seeded from the OS random source
            let mut k = [0u8; 16];
            for half in k.chunks_mut(8) {
                let mut h = std::collections::hash_map::RandomState::new().build_hasher();
                h.write_u64(std::process::id().into());
                half.copy_from_slice(&h.finish().to_le_bytes());
            }
            k
        })
    }

    extern "C-unwind" fn key_sync(_this: *mut AnyObject, _cmd: Sel, _webview: *mut AnyObject) -> *mut NSData {
        Retained::autorelease_return(NSData::with_bytes(key()))
    }

    extern "C-unwind" fn key_async(
        _this: *mut AnyObject,
        _cmd: Sel,
        _webview: *mut AnyObject,
        done: &DynBlock<dyn Fn(*mut NSData)>,
    ) {
        let data = NSData::with_bytes(key());
        done.call((Retained::as_ptr(&data) as *mut NSData,));
    }

    pub fn provide(webview: &wry::WebView) {
        let wk = webview.webview();
        unsafe {
            let delegate: *mut AnyObject = msg_send![&*wk, navigationDelegate];
            if delegate.is_null() {
                return;
            }
            let cls = (*delegate).class() as *const _ as *mut objc2::runtime::AnyClass;
            let add = |name: Sel, imp: Imp, types: &std::ffi::CStr| {
                objc2::ffi::class_addMethod(cls, name, imp, types.as_ptr());
            };
            add(
                sel!(_webCryptoMasterKeyForWebView:),
                std::mem::transmute::<*const (), Imp>(key_sync as *const ()),
                c"@@:@",
            );
            add(
                sel!(_webCryptoMasterKeyForWebView:completionHandler:),
                std::mem::transmute::<*const (), Imp>(key_async as *const ()),
                c"v@:@@?",
            );
            // WebKit checks which delegate methods exist when the delegate is set, so set it again
            let _: () = msg_send![&*wk, setNavigationDelegate: delegate];
        }
    }
}

/// App menu + Edit menu (undo, cut, copy, paste, select all). Must stay alive while the window is open.
fn edit_menu() -> Option<muda::Menu> {
    use muda::{Menu, PredefinedMenuItem as P, Submenu};
    let app = Submenu::with_items("PsConnector", true, &[&P::close_window(None), &P::quit(None)]).ok()?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &P::undo(None),
            &P::redo(None),
            &P::separator(),
            &P::cut(None),
            &P::copy(None),
            &P::paste(None),
            &P::select_all(None),
        ],
    )
    .ok()?;
    let menu = Menu::with_items(&[&app, &edit]).ok()?;
    menu.init_for_nsapp();
    Some(menu)
}

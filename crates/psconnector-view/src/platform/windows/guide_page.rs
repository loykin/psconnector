//! What the guide's page needs from Windows: the browser it presents itself as. WebView2 handles the editing
//! shortcuts itself.

use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;
use webview2_com::{WebResourceRequestedEventHandler, take_pwstr};
use windows_core::{HSTRING, PWSTR, Result};
use wry::{WebView, WebViewBuilder, WebViewExtWindows as _};

/// Which browser each address is asked for as (None: the one the view was made with).
pub(crate) struct Page {
    agent_for: fn(&str) -> Option<&'static str>,
}

impl Page {
    pub(crate) fn new(agent_for: fn(&str) -> Option<&'static str>) -> Self {
        Self { agent_for }
    }

    /// What the view is made with: nothing more here.
    pub(crate) fn build<'a>(&self, builder: WebViewBuilder<'a>) -> WebViewBuilder<'a> {
        builder
    }

    /// Once the view is there: writes the browser into each request for a page. The view's own setting is no
    /// use for this: changed when a navigation starts, it applies to the one after it.
    pub(crate) fn ready(self, view: &WebView) {
        if let Err(e) = self.watch_requests(view) {
            log::warn!("guide: every site gets its page for a phone: {e}");
        }
    }

    fn watch_requests(self, view: &WebView) -> Result<()> {
        let requested = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            // SAFETY: WebView2 calls this with a request that is there until it returns
            unsafe {
                let request = args.Request()?;
                let mut address = PWSTR::null();
                request.Uri(&mut address)?;
                if let Some(agent) = (self.agent_for)(&take_pwstr(address)) {
                    request.Headers()?.SetHeader(&HSTRING::from("User-Agent"), &HSTRING::from(agent))?;
                }
            }
            Ok(())
        }));
        let view = view.webview();
        let mut token = 0;
        // SAFETY: the view is alive, on the thread it was made on
        unsafe {
            view.AddWebResourceRequestedFilter(&HSTRING::from("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT)?;
            view.add_WebResourceRequested(&requested, &mut token)
        }
    }
}

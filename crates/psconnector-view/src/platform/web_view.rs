//! The sign-in window with the system web view (tao + wry), for the systems that have one (macOS: WebKit,
//! Windows: WebView2). What a system adds to it is passed in.

/// Shows the sign-in page in a window of its own and prints `REDIRECT <address>` once signed in.
/// `prepare` runs before the web view is made (what it returns lives as long as the window), `ready`
/// once it is there: the system's own additions.
pub(super) fn run<G>(prepare: fn() -> G, ready: fn(&wry::WebView)) -> ! {
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::WindowBuilder;
    use wry::WebViewBuilder;

    const REDIRECT: &str = "https://remoteplay.dl.playstation.net/remoteplay/redirect";
    /// Marks every input field (also ones added later) as not for autofill.
    const NO_AUTOFILL: &str = r#"(() => {
        const off = root => root.querySelectorAll && root.querySelectorAll('input').forEach(i => {
            i.setAttribute('autocomplete', i.type === 'password' ? 'new-password' : 'off');
        });
        const watch = () => {
            off(document);
            new MutationObserver(ms => ms.forEach(m => m.addedNodes.forEach(n => { off(n); if (n.tagName === 'INPUT') off(n.parentNode); })))
                .observe(document.documentElement, { childList: true, subtree: true });
        };
        if (document.documentElement) watch(); else document.addEventListener('DOMContentLoaded', watch);
    })();"#;

    let event_loop = EventLoopBuilder::<String>::with_user_event().build();
    let window = match WindowBuilder::new()
        .with_title("Sign in to PSN")
        .with_inner_size(tao::dpi::LogicalSize::new(520.0, 720.0))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(e) => {
            eprintln!("cannot open the sign-in window: {e}");
            std::process::exit(2);
        }
    };
    let _kept = prepare();
    let proxy = event_loop.create_proxy();
    let webview = WebViewBuilder::new()
        .with_url(psconnector::psn::login_url())
        // a fresh session each time: nothing from the sign-in is kept on disk
        .with_incognito(true)
        // ask WebKit not to offer saved passwords: each lookup makes macOS ask for keychain access again
        .with_initialization_script_for_main_only(NO_AUTOFILL, false)
        .with_navigation_handler(move |url| {
            if url.starts_with(REDIRECT) {
                let _ = proxy.send_event(url);
                return false; // the redirect page itself is not needed
            }
            true
        })
        .build(&window);
    let _webview = match webview {
        Ok(w) => w,
        Err(e) => {
            eprintln!("cannot open the web view: {e}");
            std::process::exit(2);
        }
    };
    ready(&_webview);

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(url) => {
                println!("REDIRECT {url}");
                std::process::exit(0);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => std::process::exit(1),
            _ => {}
        }
    })
}

/// The guide panel's page: a system web view inside the main window (`build_as_child`), placed over the
/// panel's area by the window. It keeps its site data (cookies, a site's consent or sign-in) in the system's
/// default store, unlike the sign-in window.
pub(crate) struct GuideView {
    view: wry::WebView,
    events: std::sync::mpsc::Sender<super::guide_view::Event>,
    bounds: Option<[f32; 4]>,
    visible: bool,
    /// Scroll there once this address has loaded
    scroll_to: Option<(String, f32)>,
    /// The page last loaded. Kept here because wry's `url()` panics on a view with no page yet.
    page: Option<String>,
}

/// The guide view says it is Safari on an iPhone: the panel is about 400 points wide, and sites serve their
/// narrow layout to a phone (a desktop layout is cut off on the right).
const PHONE_USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 \
    (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

/// Reports how far down the page is read, 0..1.
const SCROLL_FRACTION: &str = "(() => { const h = document.documentElement.scrollHeight - window.innerHeight; \
    return h > 0 ? window.scrollY / h : 0; })()";

impl GuideView {
    pub(crate) fn new(
        parent: &impl wry::raw_window_handle::HasWindowHandle,
        events: std::sync::mpsc::Sender<super::guide_view::Event>,
    ) -> Option<Self> {
        use super::guide_view::Event;
        let (loaded, titled, opened) = (events.clone(), events.clone(), events.clone());
        let view = wry::WebViewBuilder::new()
            .with_visible(false)
            .with_user_agent(PHONE_USER_AGENT)
            .with_on_page_load_handler(move |event, url| {
                let _ = loaded.send(match event {
                    wry::PageLoadEvent::Started => Event::Started(url),
                    wry::PageLoadEvent::Finished => Event::Loaded(url),
                });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = titled.send(Event::Title(title));
            })
            // a link meant for a new window opens in this view instead
            .with_new_window_req_handler(move |url, _| {
                let _ = opened.send(Event::Open(url));
                wry::NewWindowResponse::Deny
            })
            .build_as_child(parent);
        match view {
            Ok(view) => Some(Self { view, events, bounds: None, visible: false, scroll_to: None, page: None }),
            Err(e) => {
                log::warn!("guide: no web view ({e}); pages open in the default browser");
                None
            }
        }
    }

    /// Loads a page; `scroll` (0..1) is where to go once it has loaded.
    pub(crate) fn load(&mut self, url: &str, scroll: f32) {
        self.remember_scroll();
        self.scroll_to = (scroll > 0.0).then(|| (url.to_string(), scroll));
        if let Err(e) = self.view.load_url(url) {
            log::warn!("guide: cannot load {url}: {e}");
        }
    }

    /// A page finished loading: scroll it to where it was left, if it is the one asked for.
    pub(crate) fn loaded(&mut self, url: &str) {
        self.page = Some(url.to_string());
        if let Some((want, f)) = self.scroll_to.take() {
            if want == url {
                let js =
                    format!("window.scrollTo(0, {f} * (document.documentElement.scrollHeight - window.innerHeight))");
                let _ = self.view.evaluate_script(&js);
            } else {
                self.scroll_to = Some((want, f));
            }
        }
    }

    /// Places the view over `[x, y, width, height]` in the window's points.
    pub(crate) fn place(&mut self, rect: [f32; 4]) {
        if self.bounds == Some(rect) {
            return;
        }
        self.bounds = Some(rect);
        let [x, y, w, h] = rect;
        let _ = self.view.set_bounds(wry::Rect {
            position: wry::dpi::LogicalPosition::new(f64::from(x), f64::from(y)).into(),
            size: wry::dpi::LogicalSize::new(f64::from(w.max(1.0)), f64::from(h.max(1.0))).into(),
        });
    }

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible == visible {
            return;
        }
        if !visible {
            self.remember_scroll();
            // the keyboard goes back to the window with the page
            let _ = self.view.focus_parent();
        }
        self.visible = visible;
        let _ = self.view.set_visible(visible);
    }

    /// Back, forward or reload, in the page's own history.
    pub(crate) fn navigate(&mut self, to: super::guide_view::Nav) {
        use super::guide_view::Nav;
        self.remember_scroll();
        let _ = match to {
            Nav::Back => self.view.go_back(),
            // wry has no call for it; the page's history does the same
            Nav::Forward => self.view.evaluate_script("history.forward()"),
            Nav::Reload => self.view.reload(),
        };
    }

    /// Gives the keyboard back to the window (a click on the video).
    pub(crate) fn release_keyboard(&self) {
        if self.visible {
            let _ = self.view.focus_parent();
        }
    }

    /// Asks the page how far down it is read; the answer comes as an event.
    fn remember_scroll(&self) {
        let Some(url) = self.page.clone().filter(|u| !u.is_empty() && u != "about:blank") else { return };
        let events = self.events.clone();
        let _ = self.view.evaluate_script_with_callback(SCROLL_FRACTION, move |v| {
            if let Ok(f) = v.trim().parse::<f32>() {
                let _ = events.send(super::guide_view::Event::Scroll(url.clone(), f.clamp(0.0, 1.0)));
            }
        });
    }
}

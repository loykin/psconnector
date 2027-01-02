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
    /// The window the view is in, once it has been moved (None: the one it was made in)
    host: Option<super::imp::NativeWindow>,
}

// SAFETY: the view is made and used on the main thread only: eframe runs the main window and every other
// viewport (the guide's own window) there. `Send` only lets the panel's state sit behind a lock that a
// viewport's callback can reach; `assert_main` checks the thread where the view is touched.
unsafe impl Send for GuideView {}

/// The guide view says it is Safari on an iPhone: the panel is about 400 points wide, and sites serve their
/// narrow layout to a phone (a desktop layout is cut off on the right).
const PHONE_USER_AGENT: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 \
    (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

/// What it says to a search on Google, whose page for a computer fits the panel too. The one for a phone moves
/// the search box to the top when it is clicked and covers the page with suggestions.
const COMPUTER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
    (KHTML, like Gecko) Version/18.5 Safari/605.1.15";

/// Which of the two an address gets. None: leave it as it is, since the address may be of a frame in the page
/// (Google puts its own there, and other sites put its sign-in and checks in theirs). On macOS a
/// frame of another site does switch a search page to the phone; the page stays as it is, and the next search
/// switches back.
fn user_agent_for(url: &str) -> Option<&'static str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let path = path.split(['?', '#']).next().unwrap_or("");
    let host = host.strip_prefix("www.").unwrap_or(host);
    if host.starts_with("google.") {
        return matches!(path, "" | "/" | "/search" | "/webhp").then_some(COMPUTER_USER_AGENT);
    }
    let googles = host.contains(".google.") || host.ends_with(".gstatic.com");
    (!googles).then_some(PHONE_USER_AGENT)
}

/// Added to every page: drops a double click's second press where the page has moved its search box away.
const PAGE_SCRIPT: &str = include_str!("guide_page.js");

/// The guide view is touched on the main thread only (see `unsafe impl Send`).
fn assert_main() {
    debug_assert_eq!(std::thread::current().name(), Some("main"), "the guide view is used on the main thread only");
}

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
        let page = super::imp::Page::new(user_agent_for);
        let view = page
            .build(wry::WebViewBuilder::new())
            .with_visible(false)
            // else it takes the keyboard on Windows, hidden as it is, and the window's own fields get no keys
            .with_focused(false)
            .with_user_agent(PHONE_USER_AGENT)
            .with_initialization_script(PAGE_SCRIPT)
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
            Ok(view) => {
                page.ready(&view);
                Some(Self { view, events, bounds: None, visible: false, scroll_to: None, page: None, host: None })
            }
            Err(e) => {
                log::warn!("guide: no web view ({e}); pages open in the default browser");
                None
            }
        }
    }

    /// A fresh channel per click lets the panel drop a late answer on navigation or cancellation.
    #[cfg(feature = "ai-chat")]
    pub(crate) fn excerpt(&self) -> Option<std::sync::mpsc::Receiver<String>> {
        assert_main();
        let (tx, rx) = std::sync::mpsc::channel();
        self.view
            .evaluate_script_with_callback(include_str!("guide_excerpt.js"), move |json| {
                let _ = tx.send(json);
            })
            .ok()?;
        Some(rx)
    }

    /// Loads a page; `scroll` (0..1) is where to go once it has loaded.
    pub(crate) fn load(&mut self, url: &str, scroll: f32) {
        assert_main();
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

    /// Moves the view into the app's window titled `title` (the guide's own window). False while that
    /// window is not open yet.
    pub(crate) fn move_to_window_named(&mut self, title: &str) -> bool {
        match super::imp::window_named(title) {
            Some(w) => self.move_to(w),
            None => false,
        }
    }

    /// Moves the view back into the window behind `parent` (the main window).
    pub(crate) fn move_to_window_of(&mut self, parent: &impl wry::raw_window_handle::HasWindowHandle) -> bool {
        match parent.window_handle().ok().and_then(|h| super::imp::window_of(h.as_raw())) {
            Some(w) => self.move_to(w),
            None => false,
        }
    }

    fn move_to(&mut self, window: super::imp::NativeWindow) -> bool {
        assert_main();
        if self.host == Some(window) {
            return true;
        }
        if !super::imp::reparent_guide(&self.view, window) {
            return false;
        }
        self.host = Some(window);
        // placed again in the new window's points
        self.bounds = None;
        true
    }

    /// Places the view over `[x, y, width, height]` in the window's points.
    pub(crate) fn place(&mut self, rect: [f32; 4]) {
        assert_main();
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

    /// Gives the keyboard back to the window (a press beside the page).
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Only Google's search gets the page for a computer; the addresses of frames change nothing.
    #[test]
    fn a_search_gets_the_page_for_a_computer() {
        for url in ["https://www.google.com/search?q=map", "https://www.google.co.kr/", "https://google.com"] {
            assert_eq!(user_agent_for(url), Some(COMPUTER_USER_AGENT), "{url}");
        }
        for url in ["https://namu.wiki/w/a", "https://www.inven.co.kr/search?q=google.com", "http://notgoogle.com/"] {
            assert_eq!(user_agent_for(url), Some(PHONE_USER_AGENT), "{url}");
        }
        for url in ["about:blank", "https://ogs.google.com/widget", "https://www.google.com/recaptcha/api2/anchor"] {
            assert_eq!(user_agent_for(url), None, "{url}");
        }
    }

    /// A real view gets each page as the browser meant for it, already in the request for that page, whether the
    /// app or the page before opens it. Not on macOS, where a view needs the process's main thread.
    #[cfg(target_os = "windows")]
    #[test]
    fn each_page_is_asked_for_as_its_browser() {
        // the view checks that it is on the thread of this name
        std::thread::Builder::new().name("main".into()).spawn(visit_pages).unwrap().join().unwrap();
    }

    #[cfg(target_os = "windows")]
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetFocus(window: isize) -> isize;
        fn GetFocus() -> isize;
    }

    #[cfg(target_os = "windows")]
    fn visit_pages() {
        use std::io::{BufRead as _, BufReader, Write as _};
        use std::sync::mpsc::channel;
        use std::time::{Duration, Instant};
        use tao::event_loop::{ControlFlow, EventLoopBuilder};
        use tao::platform::run_return::EventLoopExtRunReturn as _;
        use tao::platform::windows::EventLoopBuilderExtWindows as _;

        // answers every page and reports its path and whether a phone asked
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let (asked, requests) = channel();
        std::thread::spawn(move || {
            for mut stream in server.incoming().flatten() {
                let asked = asked.clone();
                // a browser also opens connections it sends nothing on
                std::thread::spawn(move || {
                    let head: Vec<String> = BufReader::new(stream.try_clone().unwrap())
                        .lines()
                        .map_while(Result::ok)
                        .take_while(|l| !l.is_empty())
                        .collect();
                    let Some(path) = head.first().and_then(|l| l.split(' ').nth(1)) else { return };
                    if !path.starts_with("/favicon") {
                        let phone =
                            head.iter().any(|l| l.to_lowercase().starts_with("user-agent:") && l.contains("iPhone"));
                        let _ = asked.send((path.to_string(), phone));
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    );
                });
            }
        });
        // a name under localhost is this computer; its first part is what marks it as Google's
        let site = |n: u32| format!("http://127.0.0.1:{port}/site?{n}");
        let search = |n: u32| format!("http://google.localhost:{port}/search?q={n}");

        let mut event_loop = EventLoopBuilder::<()>::with_user_event().with_any_thread(true).build();
        let window = tao::window::WindowBuilder::new().with_visible(false).build(&event_loop).unwrap();
        // the keyboard stays with the window, for its own text fields, when the view is made and loads pages
        let keyboard = tao::platform::windows::WindowExtWindows::hwnd(&window);
        unsafe { SetFocus(keyboard) };
        assert_eq!(unsafe { GetFocus() }, keyboard);
        let (events, happened) = channel();
        let mut guide = GuideView::new(&window, events).expect("a web view");
        guide.load(&site(1), 0.0);
        let (mut loaded, end) = (0, Instant::now() + Duration::from_secs(60));
        event_loop.run_return(|_, _, flow| {
            *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50));
            while let Ok(event) = happened.try_recv() {
                if !matches!(event, crate::platform::guide_view::Event::Loaded(_)) {
                    continue;
                }
                loaded += 1;
                match loaded {
                    1 => guide.load(&search(1), 0.0),
                    2 => guide.view.evaluate_script(&format!("location.href = '{}'", site(2))).unwrap(),
                    3 => guide.view.evaluate_script(&format!("location.href = '{}'", search(2))).unwrap(),
                    _ => {}
                }
            }
            if loaded >= 4 || Instant::now() > end {
                *flow = ControlFlow::Exit;
            }
        });
        assert_eq!(unsafe { GetFocus() }, keyboard);
        let requests: Vec<(String, bool)> = requests.try_iter().collect();
        let expected = [("/site?1", true), ("/search?q=1", false), ("/site?2", true), ("/search?q=2", false)];
        assert_eq!(requests, expected.map(|(path, phone)| (path.to_string(), phone)));
    }
}

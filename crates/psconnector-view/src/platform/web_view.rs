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

//! PSN sign-in inside the app: a small window with the system web view (WebKit on macOS, WebView2 on
//! Windows) showing Sony's sign-in page. When the page sends the browser to the Remote Play redirect
//! address, its code is caught here, so nothing has to be copied by hand.
//!
//! It runs as its own process (`psconnector-view --login-window`), because a second native event loop
//! cannot share the main window's. It prints `REDIRECT <address>` on stdout and exits.

/// Runs the sign-in window (this process is `psconnector-view --login-window`); where the system has no web
/// view it says so and exits.
pub fn run() -> ! {
    crate::platform::web_login::run()
}

/// Opens the sign-in window and waits for it. Ok(address) once signed in; Err when the window could not
/// open (use the browser instead) or was closed without signing in.
pub fn sign_in() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = std::process::Command::new(exe)
        .arg("--login-window")
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("cannot start the sign-in window: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    match text.lines().find_map(|l| l.strip_prefix("REDIRECT ")) {
        Some(url) => Ok(url.trim().to_string()),
        None if out.status.code() == Some(1) => Err("sign-in window closed".into()),
        None => Err("the sign-in window did not work; use the browser instead".into()),
    }
}

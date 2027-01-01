//! Signing a program in and out, on its own disk. Its page may show a one-time code, which goes to the program's
//! standard input only, or ask for one the program gives.
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use pocketbox::Machine;

use super::{Cli, LoginPage, not_opened};
use crate::agent::QUITTING;
use crate::agent::ai::Account;
use crate::agent::login::State;

/// Signs in with what a sign-in needs, or out without it.
pub(super) fn change(cli: &Cli, sign_in: Option<(&Sender<State>, &Receiver<String>)>) -> (Result<(), String>, Account) {
    let _one = cli.lock_free();
    let vm = match cli.online().start() {
        Ok(vm) => vm,
        Err(e) => return (Err(not_opened(&e)), Err(not_opened(&e))),
    };
    let result = match sign_in {
        Some((page, codes)) => authorize(&vm, cli, page, codes),
        None => sign_out(&vm, cli),
    };
    let now = cli.account(&vm);
    let result = match (result, sign_in.is_none(), &now) {
        (Ok(()), _, Err(why)) => Err(*why),
        (Ok(()), false, Ok(None)) => Err("The sign-in did not work. Try again."),
        (Ok(()), true, Ok(Some(_))) => Err("Still signed in. Try again."),
        (result, ..) => result,
    };
    let result = vm.stop().map_err(|_| "Cannot close the agent disk.").and(result);
    (result.map_err(Into::into), now.map_err(Into::into))
}

fn sign_out(vm: &Machine, cli: &Cli) -> Result<(), &'static str> {
    match cli.command(vm, cli.program.logout()).timeout(Duration::from_secs(30)).output() {
        Ok(out) if out.code == 0 => Ok(()),
        _ => Err("Cannot sign out. Try again."),
    }
}

fn authorize(vm: &Machine, cli: &Cli, page: &Sender<State>, codes: &Receiver<String>) -> Result<(), &'static str> {
    let script = r#"
        umask 077
        mkdir -p .psconnector
        rm -f .psconnector/login.pipe
        mkfifo .psconnector/login.pipe
        exec 3<>.psconnector/login.pipe
        exec "$@" <&3
    "#;
    let command: Vec<&str> =
        ["sh", "-ec", script, "login"].into_iter().chain(cli.program.login().iter().copied()).collect();
    let process = cli.command(vm, &command).spawn().map_err(|_| "Cannot start the sign-in.")?;
    let start = Instant::now();
    let mut opened = false;
    loop {
        if let Some(out) = process.wait_timeout(Duration::from_millis(150)).map_err(|_| "The sign-in stopped.")? {
            return if out.code == 0 { mark(vm) } else { Err("The sign-in did not work. Try again.") };
        }
        if QUITTING.load(Ordering::SeqCst) {
            process.kill();
            return Err("Login cancelled.");
        }
        // a code to enter in the browser is good for 15 minutes
        if start.elapsed() > Duration::from_secs(if opened { 900 } else { 30 }) {
            process.kill();
            return Err("The sign-in took too long. Try again.");
        }
        if !opened && let Some(LoginPage { url, code }) = login_page(cli, &(process.text() + &process.errors())) {
            page.send(State::Browser(url, code)).map_err(|_| "Login cancelled.")?;
            opened = true;
        }
        match codes.try_recv() {
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                process.kill();
                return Err("Login cancelled.");
            }
            Ok(code) => {
                let out = vm
                    .command(["sh", "-ec", "cat > .psconnector/login.pipe"])
                    .input(format!("{}\n", code.trim()).into_bytes())
                    .timeout(Duration::from_secs(4))
                    .output()
                    .map_err(|_| "The code did not arrive.")?;
                if out.code != 0 {
                    return Err("The code did not arrive.");
                }
            }
        }
    }
}

/// Marks a new sign-in, so sessions of the one before are not gone on with.
fn mark(vm: &Machine) -> Result<(), &'static str> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let out = vm
        .command(["sh", "-ec", "cat > .psconnector/account; sync"])
        .input(now.as_micros().to_string().into_bytes())
        .timeout(Duration::from_secs(8))
        .output();
    if out.is_ok_and(|o| o.code == 0) { Ok(()) } else { Err("Cannot keep the sign-in.") }
}

/// The page a sign-in asks to open, once it is written out.
fn login_page(cli: &Cli, output: &str) -> Option<LoginPage> {
    let plain = without_colors(output);
    // a line still being written may hold half an address
    cli.program.login_page(&plain[..plain.rfind('\n')? + 1])
}

fn without_colors(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            chars.by_ref().find(|c| c.is_ascii_alphabetic());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Provider;
    use crate::agent::cli::tests::cli;
    use crate::agent::login::Login;

    #[test]
    fn a_page_is_read_from_whole_lines_without_colours() {
        let cli = &Cli::new(&crate::agent::providers::codex::Codex);
        let printed = "\u{1b}[90mCODEX-CLI\u{1b}[0m\n1. Open\n   \u{1b}[94mhttps://auth.openai.com/codex/device\u{1b}[0m\n\n2. Enter this one-time code\n   \u{1b}[94mAB12-CDE34\u{1b}[0m";
        assert_eq!(login_page(cli, printed), None, "the code's line is not whole yet");
        let found = login_page(cli, &format!("{printed}\n")).unwrap();
        assert_eq!(found.url, "https://auth.openai.com/codex/device");
        assert_eq!(found.code.as_deref(), Some("AB12-CDE34"));
    }

    /// Starts a sign-in and cancels it: no account changes.
    #[test]
    #[ignore = "requires a disposable agent disk"]
    fn browser_flow() {
        let provider = cli();
        assert!(!provider.disk().starts_with(psconnector_protocol::settings::dir()), "this is the player's disk");
        let l = Login::start(Provider::new(provider));
        match l.events.recv_timeout(Duration::from_secs(40)).unwrap() {
            State::Browser(url, _) => assert!(url.starts_with("https://")),
            State::Done(e, _) => panic!("login failed {e:?}"),
        }
        drop(l.input);
        let State::Done(result, now) = l.events.recv_timeout(Duration::from_secs(20)).unwrap() else { panic!() };
        assert_eq!(result, Err("Login cancelled.".into()));
        eprintln!("signed in after cancelling: {}", now.unwrap().is_some());
    }

    /// Only for a disk that is signed out: signing out for real ends the account's session.
    #[test]
    #[ignore = "requires a signed-out disposable agent disk"]
    fn signing_out_leaves_no_account() {
        let provider = cli();
        {
            let _one = provider.lock_free();
            let vm = provider.online().start().unwrap();
            let now = provider.account(&vm).unwrap();
            vm.stop().unwrap();
            assert_eq!(now, None, "this disk is signed in");
        }
        let l = Login::sign_out(Provider::new(provider));
        let State::Done(result, now) = l.events.recv_timeout(Duration::from_secs(60)).unwrap() else { panic!() };
        assert_eq!((result, now), (Ok(()), Ok(None)));
    }
}

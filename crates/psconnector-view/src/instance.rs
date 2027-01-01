//! One PsConnector at a time: two would write over each other's notes and chats and want the same console, disks
//! and command port. The system's lock on a file says which one runs; it goes with the process, also after a
//! crash. A second one brings the first one's window to the front and ends.

use std::fs::{File, TryLockError};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A PsConnector that was just closed still ends its session with the console and closes its disks.
const CLOSING: Duration = Duration::from_secs(40);
const HELLO: &[u8] = b"psconnector";

/// Held while the program runs.
pub(crate) struct Only {
    _file: Option<File>,
    closing: Arc<AtomicBool>,
}

impl Only {
    /// The window closed: one started now waits for this one to end.
    pub(crate) fn closing(&self) {
        self.closing.store(true, Ordering::SeqCst);
    }
}

/// None when one runs already, whose window came to the front. `show` brings this one's there.
pub(crate) fn only(show: impl Fn() + Send + 'static) -> anyhow::Result<Option<Only>> {
    only_in(&psconnector_protocol::settings::dir(), CLOSING, show)
}

fn only_in(dir: &Path, wait: Duration, show: impl Fn() + Send + 'static) -> anyhow::Result<Option<Only>> {
    let closing = Arc::new(AtomicBool::new(false));
    let open = || {
        std::fs::create_dir_all(dir)?;
        File::options().create(true).truncate(false).write(true).open(dir.join("app.lock"))
    };
    let file = match open() {
        Ok(file) => file,
        Err(e) => {
            log::warn!("cannot see whether PsConnector runs already: {e}");
            return Ok(Some(Only { _file: None, closing }));
        }
    };
    // beside the lock: a locked file cannot be read by others on Windows
    let port = dir.join("app.port");
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {
                if call(&port).is_some() {
                    return Ok(None);
                }
                anyhow::ensure!(start.elapsed() < wait, "PsConnector is running already, but does not answer.");
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(e)) => {
                log::warn!("cannot see whether PsConnector runs already: {e}");
                return Ok(Some(Only { _file: None, closing }));
            }
        }
    }
    let listen = || {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        std::fs::write(&port, listener.local_addr()?.port().to_string())?;
        std::io::Result::Ok(listener)
    };
    match listen() {
        Ok(listener) => {
            let closing = closing.clone();
            std::thread::spawn(move || {
                for mut other in listener.incoming().flatten() {
                    let ending = closing.load(Ordering::SeqCst) || crate::session::QUIT.load(Ordering::SeqCst);
                    if !ending && other.write_all(HELLO).is_ok() {
                        show();
                    }
                }
            });
        }
        Err(e) => log::warn!("a second PsConnector will not find this one's window: {e}"),
    }
    Ok(Some(Only { _file: Some(file), closing }))
}

/// Asks the one that runs to show its window. None when it does not answer: it is starting, closing or stuck.
fn call(port: &Path) -> Option<()> {
    let port: u16 = std::fs::read_to_string(port).ok()?.trim().parse().ok()?;
    let limit = Duration::from_secs(1);
    let mut stream = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), limit).ok()?;
    stream.set_read_timeout(Some(limit)).ok()?;
    let mut said = [0; HELLO.len()];
    stream.read_exact(&mut said).ok()?;
    // the port may be another program's by now
    (said == HELLO).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_second_one_shows_the_first_and_ends() {
        let dir = std::env::temp_dir().join(format!("ps-only-{}", std::process::id()));
        let shown = Arc::new(AtomicUsize::new(0));
        let start = |wait: u64| {
            let shown = shown.clone();
            only_in(&dir, Duration::from_millis(wait), move || {
                shown.fetch_add(1, Ordering::SeqCst);
            })
        };
        let first = start(0).unwrap().unwrap();
        assert!(start(0).unwrap().is_none());
        assert!(start(0).unwrap().is_none());
        let t0 = Instant::now();
        while shown.load(Ordering::SeqCst) < 2 {
            assert!(t0.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        // closing: one started now waits, and runs once the first is gone
        first.closing();
        assert!(start(300).is_err());
        std::thread::scope(|scope| {
            let next = scope.spawn(|| start(10_000).unwrap().is_some());
            std::thread::sleep(Duration::from_millis(300));
            drop(first);
            assert!(next.join().unwrap());
        });
        assert_eq!(shown.load(Ordering::SeqCst), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

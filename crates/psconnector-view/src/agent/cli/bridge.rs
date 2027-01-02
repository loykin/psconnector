//! Carries the panel's tools to a program in the guest: an MCP server there whose requests come out through one
//! published port. The host dials the guest, never the other way round.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Result, ensure};
use pocketbox::{ErrorKind, Machine};

use crate::agent::tools::Tools;

pub(super) const PORT: u16 = 9875;

/// The command that is the server in the guest, for a program's settings.
pub(in crate::agent) fn relay() -> [&'static str; 4] {
    ["/usr/bin/nc", "-l", "-p", "9875"]
}

/// Lets go of the program in the guest, which may stay connected after its answer.
#[derive(Default)]
pub(super) struct Line(Mutex<State>);

#[derive(Default)]
struct State {
    ended: bool,
    socket: Option<TcpStream>,
}

impl Line {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn end(&self) {
        let mut state = self.state();
        state.ended = true;
        if let Some(socket) = &state.socket {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

/// Answers the program's requests until it or the `line` ends.
pub(super) fn serve(tools: &mut Tools, vm: &Machine, line: &Line) -> Result<()> {
    let mut left = 25;
    while let Err(e) = vm.wait_for_port(PORT, Duration::from_secs(1)) {
        if line.state().ended {
            return Ok(());
        }
        left -= 1;
        if left == 0 || e.kind() != ErrorKind::TimedOut {
            return Err(e.into());
        }
    }
    let socket = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, vm.port(PORT)?).into(), Duration::from_secs(3))?;
    {
        let mut state = line.state();
        if state.ended {
            return Ok(());
        }
        state.socket = Some(socket.try_clone()?);
    }
    // waits for the next request as long as the answer takes: the line ends with it
    socket.set_write_timeout(Some(Duration::from_secs(15)))?;
    let mut reader = BufReader::new(socket);
    loop {
        let mut request = Vec::new();
        if reader.by_ref().take(128 * 1024).read_until(b'\n', &mut request)? == 0 {
            break;
        }
        ensure!(request.ends_with(b"\n"), "Oversize MCP request");
        if let Some(response) = tools.respond(serde_json::from_slice(&request)?) {
            let mut bytes = serde_json::to_vec(&response)?;
            bytes.push(b'\n');
            reader.get_mut().write_all(&bytes)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_guest_listens_where_the_host_dials() {
        assert_eq!(super::relay()[3], super::PORT.to_string());
    }
}

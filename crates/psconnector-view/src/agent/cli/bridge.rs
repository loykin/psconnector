//! Carries the panel's tools to a program in the guest: an MCP server there whose requests come out through one
//! published port. The host dials the guest, never the other way round.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

use anyhow::{Result, ensure};
use pocketbox::Machine;

use crate::agent::tools::Tools;

pub(super) const PORT: u16 = 9875;

/// The command that is the server in the guest, for a program's settings.
pub(in crate::agent) fn relay() -> [&'static str; 4] {
    ["/usr/bin/nc", "-l", "-p", "9875"]
}

pub(super) fn serve(tools: &mut Tools, vm: &Machine) -> Result<()> {
    vm.wait_for_port(PORT, Duration::from_secs(25))?;
    let socket = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, vm.port(PORT)?).into(), Duration::from_secs(3))?;
    socket.set_read_timeout(Some(Duration::from_secs(125)))?;
    socket.set_write_timeout(Some(Duration::from_secs(15)))?;
    let mut reader = BufReader::new(socket);
    loop {
        let mut line = Vec::new();
        if reader.by_ref().take(128 * 1024).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        ensure!(line.ends_with(b"\n"), "Oversize MCP request");
        if let Some(response) = tools.respond(serde_json::from_slice(&line)?) {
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

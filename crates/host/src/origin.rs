//! Who made a uinput device: this host, or a server.
//!
//! The kernel gives a server's virtual keyboard, mouse or controller to the host's desktop like any other. The udev
//! rules keep it away, so they must know before the desktop hears of the device. udev waits for `ask`. Its own sandbox
//! may not look into other processes' files, so `answer` does that in a service.
use crate::pad;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::MetadataExt, net::UnixStream},
    time::Duration,
};

pub const SOCKET: &str = "/run/adularia/origin.sock";
const HOST: &str = "host";
const SERVER: &str = "server";

fn processes() -> Result<impl Iterator<Item = i32>> {
    Ok(fs::read_dir("/proc")?.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok()))
}

/// Whether a process belongs to a server: it runs as gamer's host account or with a server's SELinux label.
fn server(pid: i32, gamer: u32) -> bool {
    fs::metadata(format!("/proc/{pid}")).is_ok_and(|meta| meta.uid() == gamer)
        || pad::level(&fs::read_to_string(format!("/proc/{pid}/attr/current")).unwrap_or_default())
            .is_some()
}

fn find(input: &str) -> Result<&'static str> {
    let uinput = fs::metadata("/dev/uinput")?;
    let gamer = uinput.uid();
    if gamer == 0 || !processes()?.any(|pid| server(pid, gamer)) {
        return Ok(HOST);
    }
    let mut stream = UnixStream::connect(SOCKET).with_context(|| format!("connecting {SOCKET}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    writeln!(stream, "{input}")?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(if reply.trim() == HOST { HOST } else { SERVER })
}

/// For udev. A device whose maker is unclear while a server runs counts as the server's.
pub fn ask(input: &str) -> Result<()> {
    println!(
        "{}",
        find(input).unwrap_or_else(|err| {
            eprintln!("{input}: {err:#}");
            SERVER
        })
    );
    Ok(())
}

/// For the socket's service. Look for the maker on the host, not in the servers: a server can hide the open file.
pub fn answer() -> Result<()> {
    let mut line = String::new();
    std::io::stdin().take(32).read_to_string(&mut line)?;
    let input = line.trim();
    ensure!(
        pad::numbered(input, "input"),
        "expected an input device name"
    );
    let uinput = fs::metadata("/dev/uinput")?;
    let host = processes()?
        .any(|pid| !server(pid, uinput.uid()) && pad::created(pid, uinput.rdev(), input));
    let origin = if host { HOST } else { SERVER };
    println!("{origin}");
    eprintln!("{input}: {origin}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn servers_run_as_gamer() {
        let pid = std::process::id() as i32;
        let uid = fs::metadata(format!("/proc/{pid}")).unwrap().uid();
        assert!(server(pid, uid));
        assert!(!server(pid, uid + 1));
    }
}

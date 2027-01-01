//! Update the root-owned host files without sudo.
//!
//! Root must not run a file that the user can write. So the user's CLI sends the new helper to a socket, and the
//! installed helper takes it only if Adularia's release key signed it and it is newer. Released CLIs of every age talk
//! to this socket: keep the format.
use crate::{install, setup};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, prelude::BASE64_STANDARD};
use p256::{
    ecdsa::{Signature, VerifyingKey, signature::Verifier},
    pkcs8::DecodePublicKey,
};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::{fd::AsFd, unix::net::UnixStream},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub const SOCKET: &str = "/run/adularia/update.sock";
const DIR: &str = "/var/lib/adularia";
const LIMIT: u64 = 16 << 20;

/// The number of a `host/revision` file. Anything unreadable is older than every release.
pub fn number(text: &str) -> u32 {
    text.split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

/// Raised whenever the host files or this program change.
pub fn revision() -> u32 {
    number(include_str!("../../../host/revision"))
}

/// The revision that root runs now. Programs before 0.5.0 do not know the question.
pub fn installed() -> u32 {
    Command::new(install::BIN)
        .arg("revision")
        .stderr(Stdio::null())
        .output()
        .map_or(0, |out| number(&String::from_utf8_lossy(&out.stdout)))
}

/// What the release key signs. It names its purpose, so no other signature by that key fits.
pub fn statement(revision: u32, helper: &[u8]) -> String {
    format!(
        "adularia host helper\nrevision {revision}\nsha256 {}\n",
        install::hash(helper)
    )
}

fn verify(key: &[u8], revision: u32, signature: &str, helper: &[u8]) -> Result<()> {
    let key = VerifyingKey::from_public_key_pem(std::str::from_utf8(key)?)
        .context("invalid release key")?;
    let signature = BASE64_STANDARD
        .decode(signature.trim())
        .ok()
        .and_then(|der| Signature::from_der(&der).ok())
        .context("invalid signature")?;
    key.verify(statement(revision, helper).as_bytes(), &signature)
        .context("not signed by Adularia's release key")
}

fn line(input: &mut impl BufRead) -> Result<String> {
    let mut line = String::new();
    input.take(512).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "incomplete request");
    Ok(line.trim_end().to_owned())
}

fn request(input: &mut impl BufRead) -> Result<(u32, String, Vec<u8>)> {
    let revision = line(input)?.parse().context("invalid revision")?;
    let signature = line(input)?;
    let mut helper = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut helper)?;
    ensure!(helper.len() as u64 <= LIMIT, "the update is too large");
    Ok((revision, signature, helper))
}

fn accept(stream: &UnixStream) -> Result<u32> {
    let owner = setup::configured()?;
    let peer = rustix::net::sockopt::socket_peercred(stream)?;
    ensure!(
        peer.uid.as_raw() == setup::uid(&owner)?,
        "only {owner} may update Adularia"
    );
    ensure!(
        setup::automatic()?,
        "{} asks for sudo on host updates",
        setup::CONF
    );
    let (revision, signature, helper) = request(&mut BufReader::new(stream))?;
    verify(install::PUB, revision, &signature, &helper)?;

    // One at a time. Another update may have finished since this program started.
    let lock = fs::File::open(DIR)?;
    lock.lock()?;
    let current = installed().max(crate::updates::revision());
    ensure!(
        revision > current,
        "revision {revision} is not newer than the installed {current}"
    );
    let dir = tempfile::tempdir_in(DIR)?;
    let path = dir.path().join("adularia-host-setup");
    install::write(path.to_str().context("invalid path")?, &helper, 0o700)?;
    // The reply goes to the user. Everything else belongs in the journal.
    let journal = std::io::stderr().as_fd().try_clone_to_owned()?;
    let status = Command::new(&path)
        .args(["install", &owner])
        .stdin(Stdio::null())
        .stdout(journal)
        .status()?;
    ensure!(
        status.success(),
        "the host setup failed. See journalctl -t adularia-host-setup"
    );
    Ok(revision)
}

/// For the socket's service.
pub fn receive() -> Result<()> {
    let stream = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let result = accept(&stream);
    let reply = match &result {
        Ok(revision) => format!("ok {revision}\n"),
        Err(err) => format!("{err:#}\n"),
    };
    // The user may be gone. The result still goes to the journal.
    let _ = (&stream).write_all(reply.as_bytes());
    eprint!("{reply}");
    result.map(|_| ())
}

/// For the user's CLI: hand a signed helper to root.
pub fn send(revision: u32, signature: &str, helper: &[u8]) -> Result<()> {
    send_to(Path::new(SOCKET), revision, signature, helper)
}

fn send_to(socket: &Path, revision: u32, signature: &str, helper: &[u8]) -> Result<()> {
    let mut stream = UnixStream::connect(socket).context("the update service is not running")?;
    stream.set_read_timeout(Some(Duration::from_secs(300)))?;
    // A refusal can come before everything is sent. Then the reply says why.
    let sent = write!(stream, "{revision}\n{}\n", signature.trim())
        .and_then(|()| stream.write_all(helper))
        .and_then(|()| stream.shutdown(Shutdown::Write));
    let mut reply = String::new();
    let read = stream.read_to_string(&mut reply);
    let reply = reply.trim();
    if reply == format!("ok {revision}") {
        return Ok(());
    }
    ensure!(reply.is_empty(), "{reply}");
    sent?;
    read?;
    bail!("no answer from the update service")
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::{
        ecdsa::{SigningKey, signature::Signer},
        pkcs8::{EncodePublicKey, LineEnding},
    };

    fn signed(key: &SigningKey, text: &str) -> String {
        let signature: Signature = key.sign(text.as_bytes());
        BASE64_STANDARD.encode(signature.to_der())
    }

    #[test]
    fn only_the_signed_helper_with_its_revision() {
        let key = SigningKey::from_slice(&[7; 32]).unwrap();
        let public = key
            .verifying_key()
            .to_public_key_pem(LineEnding::LF)
            .unwrap();
        let good = signed(&key, &statement(3, b"helper"));
        let check = |key: &str, revision, signature: &str, helper: &[u8]| {
            verify(key.as_bytes(), revision, signature, helper).is_ok()
        };
        assert!(check(&public, 3, &good, b"helper"));
        assert!(!check(&public, 4, &good, b"helper"));
        assert!(!check(&public, 3, &good, b"helper."));
        assert!(!check(&public, 3, "", b"helper"));
        assert!(!check(&public, 3, "bm90IGEgc2lnbmF0dXJl", b"helper"));
        // The same key also signs images. Only this statement counts.
        assert!(!check(&public, 3, &signed(&key, "helper"), b"helper"));
        let other = SigningKey::from_slice(&[8; 32]).unwrap();
        assert!(!check(
            &public,
            3,
            &signed(&other, &statement(3, b"helper")),
            b"helper"
        ));
        assert!(!check(
            std::str::from_utf8(install::PUB).unwrap(),
            3,
            &good,
            b"helper"
        ));
    }

    #[test]
    fn requests_are_complete_and_bounded() {
        let parse = |bytes: &[u8]| request(&mut BufReader::new(bytes));
        let (revision, signature, helper) = parse(b"2\nc2ln\nELF\n\0\xff").unwrap();
        assert_eq!((revision, signature.as_str()), (2, "c2ln"));
        assert_eq!(helper, b"ELF\n\0\xff");
        for bad in [&b""[..], b"2", b"x\nc2ln\n", b"-1\nc2ln\n", b"2\nc2ln"] {
            assert!(parse(bad).is_err());
        }
        assert!(parse(&[b'1'; 4096]).is_err());
        let mut large = b"2\nc2ln\n".to_vec();
        large.resize(LIMIT as usize + 100, 0);
        assert!(parse(&large).unwrap_err().to_string().contains("too large"));
    }

    #[test]
    fn replies_decide() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("socket");
        assert!(send_to(&path, 2, "sig", b"helper").is_err());
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let big = vec![0; 4 << 20];
        for (reply, read, good) in [
            ("ok 2\n", true, true),
            ("ok 3\n", true, false),
            ("refused\n", true, false),
            ("", true, false),
            ("", false, false),
        ] {
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let (mut peer, _) = listener.accept().unwrap();
                    if read {
                        peer.read_to_end(&mut Vec::new()).unwrap();
                    }
                    peer.write_all(reply.as_bytes()).unwrap();
                });
                assert_eq!(send_to(&path, 2, "sig", &big).is_ok(), good, "{reply}");
            });
        }
    }

    #[test]
    fn numbers() {
        assert_eq!(number("12 abcdef\n"), 12);
        assert_eq!(number(""), 0);
        assert_eq!(number("Error: run adularia as root"), 0);
        assert!(revision() > 0);
    }
}

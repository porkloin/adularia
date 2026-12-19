use anyhow::{Context, Result, bail};
use nix::{
    errno::Errno,
    libc::{O_NOFOLLOW, O_NONBLOCK},
    sys::{
        prctl,
        wait::{WaitPidFlag, WaitStatus, waitpid},
    },
};
use signal_hook::{
    consts::{SIGCHLD, SIGHUP, SIGINT, SIGTERM},
    iterator::Signals,
};
use std::{
    env,
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, ExitCode},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Heartbeat(PathBuf);
impl Heartbeat {
    fn create() -> Result<Self> {
        let base = env::var_os("XDG_STATE_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|s| !s.is_empty())
                    .map(|p| PathBuf::from(p).join(".local/state"))
            })
            .context("HOME or XDG_STATE_HOME required")?;
        let dir = base.join("adularia");
        fs::create_dir_all(&dir)?;
        let path = dir.join("streaming");
        Self::write(&path)?;
        Ok(Self(path))
    }
    fn write(path: &std::path::Path) -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(O_NOFOLLOW | O_NONBLOCK)
            .open(path)?;
        writeln!(
            file,
            "{}",
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs()
        )?;
        Ok(())
    }
}
impl Drop for Heartbeat {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_file(&self.0)
            && e.kind() != ErrorKind::NotFound
        {
            eprintln!("heartbeat cleanup: {e}");
        }
    }
}

pub fn start(args: &[OsString]) -> Result<ExitCode> {
    let Some((program, argv)) = args.split_first() else {
        bail!("usage: adularia-session COMMAND [ARG ...]")
    };
    // Steam can outlive its launcher. Adopt its orphans inside Moonshine's PID namespace.
    prctl::set_child_subreaper(true)?;
    let mut signals = Signals::new([SIGCHLD, SIGHUP, SIGINT, SIGTERM])?;
    let flag = Heartbeat::create()?;
    let child = match Command::new(program).args(argv).spawn() {
        Ok(child) => child,
        Err(e) => {
            eprintln!("{program:?}: {e}");
            return Ok(ExitCode::from(if e.kind() == ErrorKind::NotFound {
                127
            } else {
                126
            }));
        }
    };
    let launcher = child.id() as i32;
    // waitpid below owns all children, including the launcher.
    drop(child);
    let (send, recv) = mpsc::channel();
    thread::spawn(move || {
        for sig in signals.forever() {
            if send.send(sig).is_err() {
                break;
            }
        }
    });
    let mut result = 0;
    let interval = Duration::from_secs(2);
    let mut next = Instant::now() + interval;
    loop {
        match waitpid(None, Some(WaitPidFlag::WNOHANG)) {
            Ok(WaitStatus::Exited(pid, status)) if pid.as_raw() == launcher => {
                result = status as u8
            }
            Ok(WaitStatus::Signaled(pid, sig, _)) if pid.as_raw() == launcher => {
                result = 128 + sig as u8
            }
            Ok(WaitStatus::StillAlive) => {
                match recv.recv_timeout(next.saturating_duration_since(Instant::now())) {
                    Ok(SIGCHLD) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Ok(_) => return Ok(ExitCode::SUCCESS),
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(_) | Err(Errno::EINTR) => {}
            Err(Errno::ECHILD) => return Ok(result.into()),
            Err(e) => return Err(e.into()),
        }
        if Instant::now() >= next {
            Heartbeat::write(&flag.0)?;
            next = Instant::now() + interval;
        }
    }
}

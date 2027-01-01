//! Give one virtual gamepad to the container that created it.
//!
//! Steam Input makes controllers through /dev/uinput. The kernel does not record who made them, and every server's
//! gamer is the same host account, so ownership alone would let one player's games open another player's controller.
//! On SELinux hosts each container has its own categories: label the node with those before handing it over.
use anyhow::{Context, Result, ensure};
use nix::libc;
use rustix::{
    fs::{AtFlags, FileType, Gid, Mode, OFlags, Uid, XattrFlags},
    process::{Pid, PidfdFlags, PidfdGetfdFlags},
};
use std::{
    fs,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
    path::Path,
};

/// `UI_GET_SYSNAME(64)` from linux/uinput.h.
const UI_GET_SYSNAME: u32 = 0x8040_552c;

pub fn selinux() -> bool {
    Path::new("/sys/fs/selinux/enforce").exists()
}

/// Whether a kernel device name is `prefix` and a plain number, so it is safe in a path.
pub fn numbered(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|n| n.parse::<u32>().is_ok_and(|i| i.to_string() == n))
}

/// The container's own level, from its process label. Without categories it is not private.
pub fn level(label: &str) -> Option<&str> {
    let level = label
        .trim_end_matches(['\0', '\n'])
        .strip_prefix("system_u:system_r:container_userns_t:")?;
    let categories = level.strip_prefix("s0:")?;
    let mut parts = categories.split(',');
    (parts.clone().count() == 2 && parts.all(|c| numbered(c, "c"))).then_some(level)
}

fn sysname(uinput: &OwnedFd) -> Option<String> {
    let mut name = [0u8; 64];
    // SAFETY: UI_GET_SYSNAME(64) writes at most 64 bytes into the buffer.
    let result = unsafe { libc::ioctl(uinput.as_raw_fd(), UI_GET_SYSNAME as _, name.as_mut_ptr()) };
    if result < 0 {
        return None;
    }
    let name = std::ffi::CStr::from_bytes_until_nul(&name).ok()?;
    Some(name.to_str().ok()?.to_owned())
}

/// Whether this process holds the uinput file that made `device`. Processes come and go, so errors mean no.
pub fn created(pid: i32, uinput: u64, device: &str) -> bool {
    let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return false;
    };
    files.flatten().any(|file| {
        let copy = || -> Option<OwnedFd> {
            let meta = fs::metadata(file.path()).ok()?;
            if meta.rdev() != uinput {
                return None;
            }
            let process =
                rustix::process::pidfd_open(Pid::from_raw(pid)?, PidfdFlags::empty()).ok()?;
            let number = file.file_name().to_str()?.parse().ok()?;
            rustix::process::pidfd_getfd(process, number, PidfdGetfdFlags::empty()).ok()
        };
        copy().and_then(|fd| sysname(&fd)).as_deref() == Some(device)
    })
}

fn creator(uinput: u64, device: &str) -> Result<Option<String>> {
    for entry in fs::read_dir("/proc")? {
        let Some(pid) = entry?.file_name().to_str().and_then(|s| s.parse().ok()) else {
            continue;
        };
        let label = fs::read_to_string(format!("/proc/{pid}/attr/current")).unwrap_or_default();
        if let Some(level) = level(&label)
            && created(pid, uinput, device)
        {
            return Ok(Some(level.to_owned()));
        }
    }
    Ok(None)
}

pub fn assign(node: &str) -> Result<()> {
    ensure!(
        numbered(node, "event") || numbered(node, "js"),
        "expected an input node name"
    );
    ensure!(
        selinux(),
        "this host cannot keep controllers apart without SELinux"
    );
    let sysfs = fs::canonicalize(Path::new("/sys/class/input").join(node))
        .context("the controller is gone")?;
    let parent = sysfs.parent().context("missing input device")?;
    let device = parent
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid input device")?;
    ensure!(
        parent.parent() == Some(Path::new("/sys/devices/virtual/input"))
            && numbered(device, "input"),
        "{node} is not a uinput device"
    );

    let uinput = fs::metadata("/dev/uinput")?;
    ensure!(uinput.uid() != 0, "run adularia setup first");
    // Pin this node. A later device with the same name is another inode.
    let file = rustix::fs::open(
        Path::new("/dev/input").join(node),
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .context("the controller is gone")?;
    let stat = rustix::fs::fstat(&file)?;
    let number = format!(
        "{}:{}",
        rustix::fs::major(stat.st_rdev),
        rustix::fs::minor(stat.st_rdev)
    );
    ensure!(
        FileType::from_raw_mode(stat.st_mode) == FileType::CharacterDevice
            && fs::read_to_string(sysfs.join("dev"))?.trim() == number,
        "{node} changed"
    );

    let Some(level) = creator(uinput.rdev(), device)? else {
        println!("{node}: not made by an Adularia server. Left alone.");
        return Ok(());
    };
    // xattr and chmod do not take O_PATH descriptors. This path names the pinned inode.
    let path = format!("/proc/self/fd/{}", file.as_raw_fd());
    // The label first: ownership is what grants access.
    rustix::fs::setxattr(
        &path,
        "security.selinux",
        format!("system_u:object_r:container_file_t:{level}\0").as_bytes(),
        XattrFlags::empty(),
    )
    .context("labelling the controller")?;
    // A desktop session on this host may have been given access.
    match rustix::fs::removexattr(&path, "system.posix_acl_access") {
        Ok(()) | Err(rustix::io::Errno::NODATA | rustix::io::Errno::OPNOTSUPP) => {}
        Err(e) => return Err(e).context("removing the desktop's access"),
    }
    rustix::fs::chmod(&path, Mode::from_raw_mode(0o600))?;
    rustix::fs::chownat(
        &file,
        "",
        Some(Uid::from_raw(uinput.uid())),
        Some(Gid::ROOT),
        AtFlags::EMPTY_PATH,
    )?;
    println!("{node}: {device} belongs to {level}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_private_containers() {
        let label = |s: &str| level(s).map(str::to_owned);
        assert_eq!(
            label("system_u:system_r:container_userns_t:s0:c319,c501\0").as_deref(),
            Some("s0:c319,c501")
        );
        for other in [
            "",
            "system_u:system_r:container_userns_t:s0",
            "system_u:system_r:container_userns_t:s0:c1",
            "system_u:system_r:container_userns_t:s0:c0.c1023",
            "system_u:system_r:container_userns_t:s0-s0:c1,c2",
            "system_u:system_r:container_t:s0:c319,c501",
            "unconfined_u:unconfined_r:unconfined_t:s0-s0:c0.c1023",
        ] {
            assert_eq!(label(other), None, "{other}");
        }
    }
    #[test]
    fn only_input_nodes() {
        for bad in ["", "event", "event01", "../uinput", "mouse0", "event1/x"] {
            assert!(
                assign(bad).unwrap_err().to_string().contains("node name"),
                "{bad}"
            );
        }
    }
}

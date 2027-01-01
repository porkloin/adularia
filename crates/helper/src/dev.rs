//! The /dev that containers get: a folder in the host's devtmpfs with the basic devices and Moonshine's hidraw pads.
//!
//! Moonshine finds a pad's hidraw node directly in /dev, and it can come at any time. A container's own /dev cannot
//! gain devices later, and the host's /dev would expose everything. Every server sees every Moonshine pad here, as in
//! /dev/input. Moonshine gives a game only the pads that carry its own session's tag.
use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{CWD, FileType, Gid, Mode, Uid, XattrFlags},
    io::Errno,
};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
};

const DIR: &str = "/dev/adularia";
const LABEL: &str = "security.selinux";
const SHARED: &[u8] = b"system_u:object_r:container_file_t:s0\0";
const BASIC: [&str; 6] = ["null", "zero", "full", "random", "urandom", "tty"];
/// Podman mounts over these.
const FOLDERS: [&str; 5] = ["pts", "shm", "mqueue", "input", "dri"];
const FILES: [&str; 2] = ["uinput", "uhid"];
const LINKS: [(&str, &str); 5] = [
    ("ptmx", "pts/ptmx"),
    ("fd", "/proc/self/fd"),
    ("stdin", "/proc/self/fd/0"),
    ("stdout", "/proc/self/fd/1"),
    ("stderr", "/proc/self/fd/2"),
];

fn label(path: &Path, value: &[u8]) -> Result<()> {
    if crate::pad::selinux() {
        rustix::fs::setxattr(path, LABEL, value, XattrFlags::empty())
            .with_context(|| format!("labelling {}", path.display()))?;
    }
    Ok(())
}

/// Create a node that nobody can open yet.
fn node(path: &Path, device: u64) -> Result<()> {
    rustix::fs::mknodat(CWD, path, FileType::CharacterDevice, Mode::empty(), device)
        .with_context(|| format!("creating {}", path.display()))
}

/// Create what is missing. Running containers have this folder mounted, so never replace it.
pub fn prepare() -> Result<()> {
    let dir = Path::new(DIR);
    let folder = |path: &Path| -> Result<()> {
        fs::create_dir_all(path).with_context(|| format!("creating {}", path.display()))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        label(path, SHARED)
    };
    folder(dir)?;
    for name in FOLDERS {
        folder(&dir.join(name))?;
    }
    for name in FILES {
        let path = dir.join(name);
        if !path.try_exists()? {
            fs::write(&path, [])?;
        }
    }
    for (name, target) in LINKS {
        if !dir.join(name).is_symlink() {
            symlink(target, dir.join(name))?;
        }
    }
    for name in BASIC {
        let (host, path) = (Path::new("/dev").join(name), dir.join(name));
        if path.try_exists()? {
            continue;
        }
        node(&path, fs::metadata(&host)?.rdev())?;
        if crate::pad::selinux() {
            let mut value = [0u8; 256];
            let size = rustix::fs::getxattr(&host, LABEL, &mut value)?;
            label(&path, &value[..size])?;
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
    }
    Ok(())
}

pub fn check() -> Result<()> {
    for name in BASIC {
        let device =
            |dir: &str| -> Result<u64> { Ok(fs::metadata(Path::new(dir).join(name))?.rdev()) };
        ensure!(
            device(DIR).ok() == Some(device("/dev")?),
            "check {DIR}. Run sudo adularia setup"
        );
    }
    Ok(())
}

fn valid(name: &str) -> bool {
    crate::pad::numbered(name, "hidraw")
}

/// Whether a HID device is one of Moonshine's pads, by its uevent file. Bluetooth devices can use uhid too.
fn moonshine(uevent: &str) -> bool {
    uevent
        .lines()
        .any(|line| line.starts_with("HID_PHYS=moonshine/"))
}

pub fn add(name: &str) -> Result<()> {
    ensure!(valid(name), "expected a hidraw name");
    let sysfs =
        fs::canonicalize(Path::new("/sys/class/hidraw").join(name)).context("the pad is gone")?;
    if !sysfs.starts_with("/sys/devices/virtual/misc/uhid")
        || !moonshine(&fs::read_to_string(sysfs.join("device/uevent"))?)
    {
        println!("{name}: not a Moonshine pad. Left alone.");
        return Ok(());
    }
    let number = fs::read_to_string(sysfs.join("dev"))?;
    let (major, minor) = number
        .trim()
        .split_once(':')
        .context("invalid device number")?;
    let owner = fs::metadata("/dev/uhid")?.uid();
    ensure!(owner != 0, "run adularia setup first");
    let path = Path::new(DIR).join(name);
    remove(name)?;
    node(&path, rustix::fs::makedev(major.parse()?, minor.parse()?))?;
    label(&path, SHARED)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    // Last: Moonshine takes the node once it may open it.
    rustix::fs::chown(&path, Some(Uid::from_raw(owner)), Some(Gid::ROOT))?;
    println!("{name}: added to {DIR}");
    Ok(())
}

pub fn remove(name: &str) -> Result<()> {
    ensure!(valid(name), "expected a hidraw name");
    match rustix::fs::unlink(Path::new(DIR).join(name)) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(e) => Err(e).with_context(|| format!("removing {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_moonshine_pads() {
        assert!(moonshine(
            "HID_ID=0003:000028DE:00001302\nHID_PHYS=moonshine/moonshine-d39aa6ed/0\n"
        ));
        assert!(!moonshine(
            "HID_PHYS=a0:b1:c2:d3:e4:f5\nHID_NAME=HID_PHYS=moonshine/\n"
        ));
        for bad in [
            "hidraw",
            "hidraw01",
            "hidraw1/..",
            "../null",
            "null",
            "event1",
        ] {
            assert!(add(bad).is_err() && remove(bad).is_err(), "{bad}");
        }
    }
}

use crate::install::{self, hash, write};
use adularia_common::run;
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    process::Command,
};

pub const CONF: &str = "/etc/adularia/host.conf";
pub const SYSUSERS: &str = "/run/sysusers.d/adularia.conf";
pub const STAMP: &str = "/var/lib/adularia/selinux.sha256";
pub const DEVICES: [&str; 2] = ["uinput", "uhid"];
/// Every rootless container of the Quadlet owner counts against one limit, 128 by default. Beyond it Moonshine cannot
/// watch for gamepads, and its sessions start without any.
const INOTIFY: &str = "/proc/sys/fs/inotify/max_user_instances";
const INSTANCES: u32 = 1024;

fn instances() -> Result<u32> {
    Ok(fs::read_to_string(INOTIFY)?.trim().parse()?)
}

fn parse(text: &str) -> Result<&str> {
    let mut names = text
        .lines()
        .filter_map(|s| s.split_once('='))
        .filter(|(key, _)| key.trim() == "USER")
        .map(|(_, v)| v.trim());
    let name = names.next().context("missing USER")?;
    ensure!(names.next().is_none(), "duplicate USER");
    Ok(name
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(name))
}
fn config() -> Result<String> {
    let stat =
        fs::symlink_metadata(CONF).context("install or provision /etc/adularia/host.conf")?;
    ensure!(
        stat.is_file() && stat.uid() == 0 && stat.mode() & 0o022 == 0,
        "unsafe {CONF} ownership or permissions"
    );
    Ok(fs::read_to_string(CONF)?)
}
pub fn configured() -> Result<String> {
    Ok(parse(&config()?)?.to_owned())
}
/// The administrator can ask for sudo on every host update.
pub fn automatic() -> Result<bool> {
    Ok(!config()?
        .lines()
        .filter_map(|line| line.split_once('='))
        .any(|(key, value)| key.trim() == "UPDATES" && value.trim() == "sudo"))
}

// Use host NSS, including on hosts where the static binary's libc cannot load NSS plugins.
fn entry(db: &str, key: &str) -> Result<Option<Vec<String>>> {
    let out = Command::new("getent").args([db, key]).output()?;
    if out.status.code() == Some(2) {
        return Ok(None);
    }
    ensure!(out.status.success(), "getent {db} {key} failed");
    let row = String::from_utf8(out.stdout)?;
    let fields: Vec<_> = row.trim_end().split(':').map(str::to_string).collect();
    ensure!(fields.len() >= 4, "invalid {db} entry");
    Ok(Some(fields))
}
fn mapped(text: &str, user: &str, uid: &str, owner: u32) -> Result<u32> {
    for line in text.lines() {
        let mut fields = line.split(':');
        if !fields.next().is_some_and(|n| n == user || n == uid) {
            continue;
        }
        let first = fields
            .next()
            .context("missing subordinate start")?
            .parse::<u32>()?;
        let count = fields
            .next()
            .context("missing subordinate count")?
            .parse::<u32>()?;
        ensure!(
            count >= 65536 && first > 0 && first.checked_add(65535).is_some(),
            "first subordinate range must cover 65536 non-root IDs"
        );
        ensure!(
            !(first..=first + 65535).contains(&owner),
            "subordinate range overlaps the Quadlet owner"
        );
        return Ok(first + 1000);
    }
    bail!("no subordinate IDs for {user}")
}

pub fn uid(user: &str) -> Result<u32> {
    Ok(entry("passwd", user)?.context("unknown Quadlet owner")?[2].parse()?)
}

pub fn identity(user: &str, required: bool) -> Result<(u32, u32)> {
    ensure!(
        user.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && user
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
            && user != "adularia",
        "invalid Quadlet owner"
    );
    let owner = entry("passwd", user)?.context("unknown Quadlet owner")?;
    let uid = &owner[2];
    ensure!(uid.parse::<u32>()? > 0, "root cannot own the Quadlet");
    let gamer = mapped(&fs::read_to_string("/etc/subuid")?, user, uid, uid.parse()?)?;
    let group = mapped(
        &fs::read_to_string("/etc/subgid")?,
        user,
        uid,
        owner[3].parse()?,
    )?;
    for (db, id) in [("passwd", gamer), ("group", group)] {
        if let Some(row) = entry(db, "adularia")? {
            ensure!(
                row[2] == id.to_string(),
                "adularia {db} ID conflicts with {id}"
            );
            if db == "passwd" {
                ensure!(
                    row[3] == group.to_string()
                        && row.last().is_some_and(|s| s.ends_with("/nologin")),
                    "unexpected adularia account"
                );
            }
        } else {
            ensure!(!required, "missing adularia {db} entry")
        }
        if let Some(row) = entry(db, &id.to_string())? {
            ensure!(row[0] == "adularia", "{db} ID {id} already in use");
        }
    }
    Ok((gamer, group))
}

fn module_present() -> Result<bool> {
    let out = Command::new("semodule").arg("-l").output()?;
    ensure!(out.status.success(), "cannot list SELinux modules");
    Ok(String::from_utf8(out.stdout)?
        .lines()
        .any(|s| s.split_whitespace().next() == Some("adularia")))
}

/// Load the SELinux module unless this version of it is already there.
pub fn module(cil: &Path) -> Result<()> {
    let checksum = hash(&fs::read(cil)?);
    if fs::read_to_string(STAMP).unwrap_or_default().trim() != checksum || !module_present()? {
        run(Command::new("semodule").arg("-i").arg(cil))?;
        write(STAMP, checksum.as_bytes(), 0o644)?;
    }
    Ok(())
}

/// Apply the udev rules to the virtual input devices.
pub fn trigger() -> Result<()> {
    run(Command::new("udevadm").args([
        "trigger",
        "--action=add",
        "/sys/devices/virtual/misc/uinput",
        "/sys/devices/virtual/misc/uhid",
    ]))?;
    run(Command::new("udevadm").arg("settle"))
}

pub fn setup() -> Result<()> {
    let owner = configured()?;
    let (uid, gid) = identity(&owner, false)?;
    let spec = format!(
        "g adularia {gid}\nu adularia {uid}:{gid} \"adularia streaming (container gamer)\" - /usr/sbin/nologin\n"
    );
    let new_account = entry("passwd", "adularia")?.is_none();
    write(SYSUSERS, spec.as_bytes(), 0o644)?;
    run(Command::new("systemd-sysusers").arg(SYSUSERS))?;
    identity(&owner, true)?;
    // udev looks accounts up when it reads its rules, and a reload does not read unchanged files again.
    if new_account {
        run(Command::new("systemctl").args(["restart", "systemd-udevd.service"]))?;
    }
    for dev in DEVICES {
        run(Command::new("modprobe").arg(dev))?;
    }
    trigger()?;
    crate::dev::prepare()?;
    if instances()? < INSTANCES {
        fs::write(INOTIFY, INSTANCES.to_string()).with_context(|| format!("raising {INOTIFY}"))?;
    }
    if Path::new("/sys/fs/selinux/enforce").exists() {
        run(Command::new("setsebool").args(["container_manage_cgroup", "on"]))?;
        let path = std::env::var_os("ADULARIA_HOST_DIR")
            .unwrap_or_else(|| "/usr/share/adularia/host".into());
        let cil = Path::new(&path).join("adularia.cil");
        module(&cil)?;
    }
    println!("adularia maps gamer to {uid}:{gid}");
    Ok(())
}

/// Whether the boot setup has prepared what servers need from this release.
pub fn ready() -> Result<()> {
    crate::dev::check()?;
    ensure!(
        Path::new(crate::origin::SOCKET).exists(),
        "adularia-origin.socket is not running. Run sudo systemctl restart adularia-host-setup"
    );
    ensure!(
        instances()? >= INSTANCES,
        "{INOTIFY} is below {INSTANCES}. Run sudo adularia setup"
    );
    Ok(())
}

pub fn doctor() -> Result<()> {
    crate::apparmor::check()?;
    crate::gpu::doctor()?;
    let name = configured()?;
    let (uid, gid) = identity(&name, true)?;
    println!("Quadlet owner {name}, gamer {uid}:{gid}");
    install::check_trust()?;
    for dev in DEVICES {
        let path = format!("/dev/{dev}");
        let meta = fs::symlink_metadata(&path).with_context(|| path.clone())?;
        ensure!(
            meta.file_type().is_char_device() && meta.uid() == uid && meta.mode() & 0o607 == 0o600,
            "check owner and mode of {path}"
        );
    }
    if Path::new("/sys/fs/selinux/enforce").exists() {
        ensure!(module_present()?, "missing adularia SELinux module");
        let out = Command::new("getsebool")
            .arg("container_manage_cgroup")
            .output()?;
        ensure!(
            out.status.success() && String::from_utf8(out.stdout)?.trim().ends_with(" on"),
            "container_manage_cgroup is off"
        );
    }
    ready()?;
    println!("Host account, devices and trust policy checked");
    println!(
        "Host updates ask for sudo: {}",
        if automatic()? && Path::new(crate::updates::SOCKET).exists() {
            "no"
        } else {
            "yes"
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_owner() {
        assert_eq!(parse("# note\nUSER = \"alice\"").unwrap(), "alice");
        assert!(parse("USER=a\nUSER=b").is_err());
        assert!(parse("NOUSER=a").is_err());
    }
    #[test]
    fn ranges() {
        assert_eq!(
            mapped("1000:100000:65536", "alice", "1000", 1000).unwrap(),
            101000
        );
        for bad in [
            "alice:0:65536",
            "alice:900:65536",
            "alice:10:1\nalice:70000:65536",
            "alice:4294967000:65536",
            "bob:10:65536",
        ] {
            assert!(mapped(bad, "alice", "1000", 1000).is_err());
        }
    }
}

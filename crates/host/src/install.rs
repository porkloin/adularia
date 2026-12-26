use crate::setup::{self, CONF};
use adularia_common::run;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{env, fs, io::Write, os::unix::fs::PermissionsExt, path::Path, process::Command};

const CLI: &str = "/usr/local/bin/adularia";
/// Not under /usr: a systemd system extension (sysext) can make /usr/local read-only and hide what was in it. Easy
/// Anti-Cheat installs one on image-based hosts.
pub(crate) const BIN: &str = "/var/lib/adularia/adularia-host-setup";
/// Until 0.2.0. Server Quadlets from then name it.
pub(crate) const OLD_BIN: &str = "/usr/local/libexec/adularia/adularia-host-setup";
const OLD_CIL: &str = "/usr/local/share/adularia/host/adularia.cil";
const CIL: &str = "/var/lib/adularia/host/adularia.cil";
const UNIT: &str = "adularia-host-setup.service";
const POLICY: &str = "/etc/containers/policy.json";
pub(crate) const REPO: &str = "ghcr.io/porkloin/adularia";
const KEY: &str = "/etc/pki/containers/adularia.pub";
const REGISTRY: &str = "/etc/containers/registries.d/adularia.yaml";
pub(crate) const PUB: &[u8] = include_bytes!("../../../cosign.pub");
const SIGSTORE: &[u8] =
    b"docker:\n  ghcr.io/porkloin/adularia:\n    use-sigstore-attachments: true\n";
const FILES: &[(&str, &[u8])] = &[
    (
        "/etc/systemd/system/adularia-host-setup.service",
        include_bytes!("../../../host/systemd/adularia-host-setup.service"),
    ),
    (
        "/etc/systemd/system/adularia-host-setup.service.d/adularia.conf",
        include_bytes!("../../../host/systemd/local.conf"),
    ),
    (
        "/etc/systemd/system/adularia-pad@.service",
        include_bytes!("../../../host/systemd/adularia-pad@.service"),
    ),
    (
        "/etc/systemd/system/adularia-pad@.service.d/adularia.conf",
        include_bytes!("../../../host/systemd/pad-local.conf"),
    ),
    (
        "/etc/systemd/system/adularia-hidraw@.service",
        include_bytes!("../../../host/systemd/adularia-hidraw@.service"),
    ),
    (
        "/etc/systemd/system/adularia-hidraw@.service.d/adularia.conf",
        include_bytes!("../../../host/systemd/hidraw-local.conf"),
    ),
    (
        "/etc/systemd/system/adularia-origin.socket",
        include_bytes!("../../../host/systemd/adularia-origin.socket"),
    ),
    (
        "/etc/systemd/system/adularia-origin@.service",
        include_bytes!("../../../host/systemd/adularia-origin@.service"),
    ),
    (
        "/etc/systemd/system/adularia-origin@.service.d/adularia.conf",
        include_bytes!("../../../host/systemd/origin-local.conf"),
    ),
    (
        "/etc/modules-load.d/adularia.conf",
        include_bytes!("../../../host/modules-load.d/adularia.conf"),
    ),
    (
        "/etc/udev/rules.d/70-adularia.rules",
        include_bytes!("../../../host/udev/70-adularia.rules"),
    ),
    (CIL, include_bytes!("../../../host/selinux/adularia.cil")),
];
pub fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub fn write(dest: &str, data: &[u8], mode: u32) -> Result<()> {
    let path = Path::new(dest);
    let parent = path.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    ensure!(!path.is_symlink(), "refusing to replace symlink {dest}");
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(data)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)
        .with_context(|| format!("installing {dest}"))?;
    Ok(())
}
fn rule() -> Value {
    json!([{"type":"sigstoreSigned","keyPath":KEY,"signedIdentity":{"type":"matchRepository"}}])
}
fn policy() -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(POLICY)?)?)
}
fn apply(policy: &mut Value) -> Result<()> {
    for key in ["transports", "docker"] {
        let parent = if key == "transports" {
            &mut *policy
        } else {
            &mut policy["transports"]
        };
        ensure!(parent.is_object(), "invalid policy.json");
        if parent.get(key).is_none() {
            parent[key] = json!({});
        }
        ensure!(parent[key].is_object(), "invalid {key} in policy.json");
    }
    let docker = &mut policy["transports"]["docker"];
    ensure!(
        docker.get(REPO).is_none_or(|v| *v == rule()),
        "review existing policy for {REPO}"
    );
    docker[REPO] = rule();
    Ok(())
}
pub fn check_trust() -> Result<()> {
    ensure!(
        policy()?["transports"]["docker"][REPO] == rule()
            && fs::read(KEY)? == PUB
            && fs::read(REGISTRY)? == SIGSTORE,
        "signature policy mismatch"
    );
    Ok(())
}
fn check_cli(path: &Path) -> Result<bool> {
    if !path.is_symlink() && !path.try_exists()? {
        return Ok(false);
    }
    ensure!(
        fs::read_link(path)
            .is_ok_and(|target| [BIN, OLD_BIN].iter().any(|bin| target == Path::new(bin))),
        "refusing to replace {}",
        path.display()
    );
    Ok(true)
}

/// The first installed host file under `root` that is not this release's.
fn outdated(root: &Path) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(name, data)| {
            fs::read(root.join(name.trim_start_matches('/')))
                .ok()
                .as_deref()
                != Some(*data)
        })
        .map(|(name, _)| *name)
}

// Invoked via sudo from the freshly verified bundle. The boot unit and
// gateway use the same executable as the CLI. Leave all services running.
pub fn replace_cli() -> Result<()> {
    ensure!(
        env::var("SUDO_USER")? == setup::configured()?,
        "run as the installed Quadlet owner"
    );
    // Updates run this before they switch any server, so an older CLI also stops here.
    if let Some(name) = outdated(Path::new("/")) {
        bail!(
            "this release changes the host setup ({name}). No server was updated. Run the installer, then update again:\n  \
             curl -fsSL https://raw.githubusercontent.com/porkloin/adularia/main/install.sh | sh"
        );
    }
    ensure!(Path::new(BIN).is_file(), "install Adularia first");
    setup::ready()?;
    write(BIN, &fs::read("/proc/self/exe")?, 0o755)?;
    if Path::new("/sys/fs/selinux/enforce").exists() {
        run(Command::new("restorecon").arg(BIN))?;
    }
    Ok(())
}

pub fn install(user: &str) -> Result<()> {
    setup::identity(user, false)?;
    check_cli(Path::new(CLI))?;
    if Path::new(CONF).try_exists()? {
        ensure!(setup::configured()? == user, "check USER in {CONF}")
    }
    let mut doc = policy()?;
    apply(&mut doc)?;
    crate::apparmor::install()?;
    for (name, data) in [(KEY, PUB), (REGISTRY, SIGSTORE)] {
        if Path::new(name).try_exists()? {
            ensure!(fs::read(name)? == data, "review existing {name}");
        }
    }
    if !Path::new(CONF).try_exists()? {
        write(CONF, format!("USER={user}\n").as_bytes(), 0o644)?;
    }
    write(KEY, PUB, 0o644)?;
    write(REGISTRY, SIGSTORE, 0o644)?;
    write(
        POLICY,
        &serde_json::to_vec_pretty(&doc)?,
        fs::metadata(POLICY)?.permissions().mode() & 0o777,
    )?;
    for &(name, data) in FILES {
        write(name, data, 0o644)?;
    }
    write(BIN, &fs::read("/proc/self/exe")?, 0o755)?;
    if Path::new(OLD_BIN).exists() {
        // A read-only /usr/local keeps the old program, which still works.
        if let Err(err) = link(OLD_BIN) {
            println!("{OLD_BIN}: {err:#}. Run adularia update to stop using it");
        } else if Path::new(OLD_CIL).exists() {
            fs::remove_file(OLD_CIL)?;
        }
    }
    if let Err(err) = link(CLI) {
        println!("Not linked: {CLI} ({err:#}). The program is {BIN}");
    }
    if Path::new("/sys/fs/selinux/enforce").exists() {
        // It has the label that lets systemd run BIN.
        setup::module(Path::new(CIL))?;
        let mut restore = Command::new("restorecon");
        restore
            .args([BIN, KEY, REGISTRY, POLICY, CONF])
            .args(FILES.iter().map(|(path, _)| path));
        run(&mut restore)?;
    }
    reload()?;
    run(Command::new("systemctl").args(["enable", UNIT]))?;
    run(Command::new("systemctl").args(["restart", UNIT]))?;
    run(Command::new("loginctl").args(["enable-linger", user]))
}
/// Point `path` at BIN, replacing what is there in one step.
fn link(path: &str) -> Result<()> {
    let parent = Path::new(path).parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let tmp = tempfile::tempdir_in(parent)?;
    let new = tmp.path().join("link");
    std::os::unix::fs::symlink(BIN, &new)?;
    Ok(fs::rename(new, path)?)
}
fn reload() -> Result<()> {
    run(Command::new("udevadm").args(["control", "--reload"]))?;
    run(Command::new("systemctl").arg("daemon-reload"))
}
pub fn uninstall() -> Result<()> {
    // Refuse other versions or locally edited files. Keep account, trust and user data.
    ensure!(
        fs::read(BIN)? == fs::read(env::current_exe()?)?,
        "use the matching installed version"
    );
    for &(name, data) in FILES {
        ensure!(fs::read(name)? == data, "modified file: {name}");
    }
    crate::apparmor::uninstall()?;
    run(Command::new("systemctl").args(["disable", "--now", UNIT]))?;
    run(Command::new("systemctl").args(["stop", "adularia-origin.socket"]))?;
    if Path::new("/sys/fs/selinux/enforce").exists() && Path::new(setup::STAMP).exists() {
        run(Command::new("semodule").args(["-r", "adularia"]))?;
    }
    for path in [setup::STAMP, setup::SYSUSERS] {
        if Path::new(path).try_exists()? {
            fs::remove_file(path)?;
        }
    }
    for &(name, _) in FILES {
        fs::remove_file(name)?;
    }
    for path in [CLI, OLD_BIN] {
        if fs::read_link(path).is_ok_and(|target| target == Path::new(BIN)) {
            fs::remove_file(path)?;
        }
    }
    fs::remove_file(BIN)?;
    reload()?;
    // Host services such as Bluetooth use these devices. udev resets the label and group, but not the owner.
    setup::trigger()?;
    for dev in setup::DEVICES {
        std::os::unix::fs::chown(format!("/dev/{dev}"), Some(0), None)?;
    }
    println!(
        "Removed boot integration. Reboot to finish. Retained account, host.conf, trust, lingering, Quadlets and data."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_never_replaces_another_program() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("adularia");
        assert!(!check_cli(&path).unwrap());
        fs::write(&path, "existing").unwrap();
        assert!(check_cli(&path).is_err());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(BIN, &path).unwrap();
        assert!(check_cli(&path).unwrap());
    }

    #[test]
    fn updates_need_this_releases_host_files() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(outdated(root.path()), Some(FILES[0].0));
        for (name, data) in FILES {
            let path = root.path().join(name.trim_start_matches('/'));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        assert_eq!(outdated(root.path()), None);
        let (name, _) = FILES[FILES.len() - 1];
        fs::write(root.path().join(name.trim_start_matches('/')), "old").unwrap();
        assert_eq!(outdated(root.path()), Some(name));
    }

    #[test]
    fn policy_is_scoped() {
        let mut p = json!({"default":[{"type":"reject"}],"transports":{"docker":{"example":[]}}});
        apply(&mut p).unwrap();
        let first = p.clone();
        apply(&mut p).unwrap();
        assert_eq!(first, p);
        assert_eq!(p["default"][0]["type"], "reject");
        assert_eq!(p["transports"]["docker"]["example"], json!([]));
        p["transports"]["docker"][REPO] = json!([]);
        assert!(apply(&mut p).is_err());
        assert!(apply(&mut json!({"transports":true})).is_err());
    }
}

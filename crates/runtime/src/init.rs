use anyhow::{Context, Result, bail, ensure};
use nix::unistd::User;
use std::{
    fs,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt, chown},
        process::CommandExt,
    },
    path::Path,
    process::Command,
    thread,
    time::Duration,
};

pub fn start() -> Result<()> {
    let gamer = User::from_name("gamer")?.context("missing gamer")?;
    let (uid, gid) = (gamer.uid.as_raw(), gamer.gid.as_raw());
    ensure!(uid == 1000 && gid != 0, "unexpected gamer identity");
    let assign = |path: &Path| chown(path, Some(uid), Some(gid));
    // Podman's devpts mount keeps this closed, and gamer's terminals need it. NVIDIA servers have podman's own /dev.
    let ptmx = Path::new("/dev/pts/ptmx");
    if ptmx.exists() {
        fs::set_permissions(ptmx, fs::Permissions::from_mode(0o666))?;
    }
    // Delegate only cgroup entries owned by mapped container root.
    let root = Path::new("/sys/fs/cgroup");
    for item in fs::read_dir(root)? {
        let path = item?.path();
        if path.symlink_metadata()?.uid() == 0 {
            assign(&path).with_context(|| format!("delegate {}", path.display()))?;
        }
    }
    if root.metadata()?.uid() == 0 {
        assign(root)?;
    }
    for (name, mode, owned) in [
        ("/run/systemd/system", 0o755, false),
        ("/run/user/1000", 0o700, true),
        ("/tmp/.X11-unix", 0o1777, false),
        ("/tmp/.ICE-unix", 0o1777, false),
        ("/run/systemd/journal", 0o755, true),
        ("/run/log/journal", 0o755, true),
    ] {
        let path = Path::new(name);
        fs::create_dir_all(path)?;
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "invalid directory {name}"
        );
        if owned {
            assign(path)?
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    // Keep util-linux responsible for the order of privilege and capability drops.
    let drop_privileges = || {
        let mut cmd = Command::new("/usr/bin/setpriv");
        cmd.args([
            "--reuid",
            "gamer",
            "--regid",
            &gid.to_string(),
            "--inh-caps=-all",
            "--bounding-set=-all",
            "--no-new-privs",
        ]);
        cmd
    };
    let mut journal = drop_privileges()
        .args(["--clear-groups", "/usr/lib/systemd/systemd-journald"])
        .spawn()?;
    for _ in 0..50 {
        if fs::metadata("/run/systemd/journal/socket").is_ok_and(|m| m.file_type().is_socket()) {
            return Err(drop_privileges()
                .env_clear()
                .envs([
                    ("HOME", "/home/gamer"),
                    ("USER", "gamer"),
                    ("LOGNAME", "gamer"),
                    ("SHELL", "/bin/bash"),
                    ("PATH", "/usr/local/bin:/usr/bin"),
                    ("XDG_RUNTIME_DIR", "/run/user/1000"),
                ])
                .args(["--init-groups", "/usr/lib/systemd/systemd", "--user"])
                .exec()
                .into());
        }
        if let Some(status) = journal.try_wait()? {
            bail!("journald exited: {status}")
        }
        thread::sleep(Duration::from_millis(100));
    }
    bail!("journal socket did not appear")
}

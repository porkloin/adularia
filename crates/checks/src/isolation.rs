use super::*;
use nix::{sys::statvfs::statvfs, unistd::Uid};
use std::os::unix::fs::symlink;

pub fn check(pod: &Pod) -> Result<()> {
    let infra = output(&mut podman(&[
        "pod",
        "inspect",
        &pod.id,
        "--format",
        "{{.InfraContainerID}}",
    ]))?;
    for ns in ["net", "user", "ipc"] {
        let namespace = |name: &str| -> Result<String> {
            let pid = output(&mut podman(&[
                "inspect",
                name,
                "--format",
                "{{.State.Pid}}",
            ]))?;
            output(&mut podman(&[
                "unshare",
                "readlink",
                &format!("/proc/{pid}/ns/{ns}"),
            ]))
        };
        ensure!(
            (namespace(&infra)? == namespace(&pod.name)?) == (ns != "ipc"),
            "incorrect {ns} sharing"
        );
    }
    if Path::new("/sys/fs/selinux/enforce").exists() {
        let label = output(&mut podman(&[
            "inspect",
            &pod.name,
            "--format",
            "{{.ProcessLabel}}",
        ]))?;
        ensure!(
            label.contains(":container_userns_t:"),
            "unexpected label {label}"
        );
    }
    for _ in 0..30 {
        if pod
            .exec(&["test", "-S", "/run/user/1000/bus"])
            .status()?
            .success()
        {
            break;
        }
        sleep(Duration::from_secs(1));
    }
    let user = || {
        podman(&[
            "exec",
            "-u",
            "gamer",
            "-e",
            "XDG_RUNTIME_DIR=/run/user/1000",
            &pod.name,
            "systemd-run",
            "--user",
            "--wait",
            "--pipe",
        ])
    };
    if adularia_common::apparmor_required()? {
        let label = output(user().args(["--quiet", "cat", "/proc/self/attr/apparmor/current"]))?;
        ensure!(
            label == "adularia-game (enforce)",
            "unexpected AppArmor label {label}"
        );
        println!("PASS AppArmor game profile enforced");
    }
    run(user().args(["adularia-checks", "inside"]))?;
    run(user().args([
        "timeout",
        "15",
        "bwrap",
        "--unshare-user",
        "--unshare-pid",
        "--bind",
        "/",
        "/",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "adularia-checks",
        "session",
    ]))
}

pub fn inside() -> Result<()> {
    ensure!(Uid::current().as_raw() == 1000, "unexpected user");
    for map in ["uid", "gid"] {
        let text = fs::read_to_string(format!("/proc/self/{map}_map"))?;
        ensure!(
            text.split_whitespace().eq(["0", "1", "65536"]),
            "unexpected {map} map: {text}"
        );
    }
    let status = fs::read_to_string("/proc/self/status")?;
    for (key, expected) in [
        ("CapBnd", "0000000000000000"),
        ("CapEff", "0000000000000000"),
        ("NoNewPrivs", "1"),
    ] {
        ensure!(
            status.lines().any(|s| s
                .split_once(':')
                .is_some_and(|(k, v)| k == key && v.trim() == expected)),
            "unexpected {key}"
        );
    }
    let shm = statvfs("/dev/shm")?;
    ensure!(
        shm.blocks() * shm.fragment_size() >= 1 << 30,
        "undersized shared memory"
    );
    tempfile::tempfile_in("/dev/shm")?;
    let health = Command::new("moonshine").arg("healthcheck").output()?;
    let text = String::from_utf8([health.stdout, health.stderr].concat())?;
    for name in ["Sandbox", "Gamepad isolation", "input group", "kcmp"] {
        ensure!(
            text.lines()
                .any(|line| line.contains("OK") && line.contains(name)),
            "failed {name}: {text}"
        );
    }
    println!("PASS isolation and Moonshine health checks");
    Ok(())
}

pub fn session() -> Result<()> {
    let home = tempfile::tempdir()?;
    let flag = home.path().join(".local/state/adularia/streaming");
    let launch = || {
        let mut c = Command::new("adularia-session");
        c.env("HOME", home.path()).env_remove("XDG_STATE_HOME");
        c
    };
    // The shell is a fixture for a launcher that forks and exits before its game.
    let mut other = Command::new("sleep").arg("20").spawn()?;
    let mut child = launch().args(["sh", "-c", "sleep 5 & exit 7"]).spawn()?;
    sleep(Duration::from_secs(1));
    let before = fs::read(&flag)?;
    sleep(Duration::from_secs(3));
    ensure!(fs::read(&flag)? != before, "stale heartbeat");
    ensure!(
        child.wait()?.code() == Some(7) && !flag.exists(),
        "descendant tracking or cleanup failed"
    );
    other.kill()?;
    other.wait()?;
    run(launch().args([
        "sh",
        "-c",
        r#"test "$1" = "two words" && test -s "$HOME/.local/state/adularia/streaming""#,
        "_",
        "two words",
    ]))?;
    let state = home.path().join("custom state");
    let custom = state.join("adularia/streaming");
    ensure!(
        launch()
            .env("XDG_STATE_HOME", &state)
            .arg("/missing-command")
            .status()?
            .code()
            == Some(127)
            && !custom.exists(),
        "missing command"
    );
    ensure!(
        launch()
            .args(["sh", "-c", "kill -TERM $$"])
            .status()?
            .code()
            == Some(143),
        "signal status"
    );
    run(launch().args(["sh", "-c", "kill -TERM $PPID"]))?;
    ensure!(!flag.exists(), "termination cleanup");
    let target = home.path().join("sentinel");
    fs::write(&target, "intact")?;
    symlink(&target, &custom)?;
    ensure!(
        !launch()
            .env("XDG_STATE_HOME", state)
            .arg("true")
            .status()?
            .success()
            && fs::read_to_string(target)? == "intact",
        "heartbeat followed symlink"
    );
    println!("PASS session lifetime, cleanup, exit codes, symlinks and signals");
    Ok(())
}

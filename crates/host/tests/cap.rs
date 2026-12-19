//! Exercise CLI scope, rollback and timer replacement with a private user manager fixture.
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn cpu_caps_and_expiration() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let units = home.join(".config/containers/systemd");
    fs::create_dir_all(&units).unwrap();
    for name in ["first", "second"] {
        fs::write(units.join(format!("{name}.container")),format!("[Container]\nContainerName={name}\nImage=ghcr.io/porkloin/adularia:latest\nPod={name}.pod\n")).unwrap();
    }
    for (tool, script) in [
        ("getconf", "echo 16"),
        ("podman", "test \"$1\" = ps"),
        (
            "systemctl",
            r#"case "$2" in
            daemon-reload) exit 0;;
            show) if test -e "$HOME/no-cpu";then echo /nonexistent;fi;;
            *) exit 1;;
        esac"#,
        ),
        (
            "systemd-run",
            r#"test ! -e "$HOME/reject" || exit 1
        while test "$1" != /usr/bin/flock; do shift || exit 1; done
        printf '%s\0' "$@" >"$HOME/timer""#,
        ),
    ] {
        let path = home.join(tool);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let runtime = home.join("run");
    let run = |args: &[&str], ok: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_adularia-host"))
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("PATH", home)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            ok,
            "{args:?} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    let expire = |data: &str| {
        let mut args = data.split_terminator('\0');
        assert!(
            Command::new(args.next().unwrap())
                .args(args)
                .env_clear()
                .env("PATH", format!("{}:/usr/bin", home.display()))
                .status()
                .unwrap()
                .success()
        );
    };
    let base = units.join("second.container.d/95-adularia-cpu.conf");
    let overlay = runtime.join("systemd/user/second.service.d/95-adularia-cpu.conf");
    for invalid in [
        &["cap", "--cpu", "25"][..],
        &["cap", "--id", "second", "--cpu", "0"],
        &["cap", "--id", "second", "--cpu", "101"],
        &["cap", "--id", "second", "--cpu", "25", "--for", "0h"],
        &["cap", "--id", "second", "--cpu", "25", "--gpu", "25"],
        &["cap", "--id", "unknown", "--cpu", "25"],
    ] {
        run(invalid, false);
    }
    assert!(!base.exists() && !overlay.exists());
    run(&["cap", "--id", "second", "--cpu", "50%"], true);
    assert!(fs::read_to_string(&base).unwrap().contains("CPUQuota=800%"));
    assert!(!units.join("first.container.d").exists());
    let timed = ["cap", "--cpu", "25%", "--for", "2hr", "--id=second"];
    for failure in ["reject", "no-cpu"] {
        fs::write(home.join(failure), "").unwrap();
        run(&timed, false);
        assert!(!overlay.exists() && base.exists());
        fs::remove_file(home.join(failure)).unwrap();
    }
    run(&timed, true);
    let old = fs::read_to_string(home.join("timer")).unwrap();
    assert!(
        fs::read_to_string(&overlay)
            .unwrap()
            .contains("CPUQuota=400%")
    );
    let info = run(&["info", "--id", "second"], true);
    assert!(info.contains("25% of host") && info.contains("left"));
    run(
        &["cap", "--id", "second", "--cpu", "10", "--for", "30m"],
        true,
    );
    expire(&old);
    assert!(run(&["info"], true).contains("10% of host"));
    expire(&fs::read_to_string(home.join("timer")).unwrap());
    assert!(run(&["info"], true).contains("50% of host"));
    run(&timed, true);
    run(&["cap", "off", "--id", "second"], true);
    assert!(!base.exists() && !overlay.exists());
}

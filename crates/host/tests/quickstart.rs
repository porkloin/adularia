//! Exercise the packaged commands without touching host services or requesting sudo.
use std::{fs, os::unix::fs::PermissionsExt, process::Command, sync::Mutex};

// A concurrent fork can briefly inherit a writable handle to another test's
// new executable before exec closes it, causing ETXTBSY on launch.
static FIXTURES: Mutex<()> = Mutex::new(());

#[test]
fn quickstart_only_installs_host_tools() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let _guard = FIXTURES.lock().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let bin = home.join("adularia/host");
    fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("adularia-host");
    fs::copy(env!("CARGO_BIN_EXE_adularia-host"), &exe).unwrap();
    std::os::unix::fs::symlink("adularia-host", bin.join("adularia")).unwrap();
    let sudo = home.join("sudo");
    fs::write(
        &sudo,
        r#"#!/bin/sh
echo "$*" > "$HOME/log"
"#,
    )
    .unwrap();
    fs::set_permissions(&sudo, fs::Permissions::from_mode(0o755)).unwrap();
    let command = r#"PATH="$PWD/adularia/host:$PATH" adularia quickstart"#;
    let status = Command::new("/bin/bash")
        .args(["-c", command])
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", home)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        fs::read_to_string(home.join("log")).unwrap(),
        format!("{}-setup install\n", exe.display())
    );
    assert_eq!(
        fs::read(home.join(adularia_helper::CLI)).unwrap(),
        fs::read(&exe).unwrap()
    );
    assert!(!home.join(".config").exists() && !home.join("games").exists());
}

#[test]
fn installed_alias_passes_pin_to_selected_container() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let _guard = FIXTURES.lock().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let helper = dir.join("adularia-host-setup");
    let cli = dir.join("adularia");
    fs::copy(env!("CARGO_BIN_EXE_adularia-host"), &helper).unwrap();
    std::os::unix::fs::symlink(helper, &cli).unwrap();
    let fake = dir.join("podman");
    fs::write(
        &fake,
        r#"#!/bin/sh
case "$1" in
  ps)
    echo 'one|one|ghcr.io/porkloin/adularia:main|aaaa'
    echo 'two|two|ghcr.io/porkloin/adularia:main|bbbb'
    ;;
  exec) echo "$*" >> "$HOME/log" ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(fake, fs::Permissions::from_mode(0o755)).unwrap();
    let pair = |args: &[&str]| {
        Command::new(&cli)
            .arg("pair")
            .args(args)
            .env_clear()
            .env("HOME", dir)
            .env("PATH", dir)
            .output()
            .unwrap()
    };
    let result = pair(&["0042"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("--id"));
    assert!(!pair(&["--id=two", "42"]).status.success());
    assert!(!pair(&["0042", "--id=missing"]).status.success());
    assert!(pair(&["0042", "--id", "two"]).status.success());
    assert_eq!(
        fs::read_to_string(dir.join("log")).unwrap(),
        "exec bbbb adularia-pair 0042\n"
    );
}

#[test]
fn nvidia_requires_cdi_and_keeps_confinement() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let _guard = FIXTURES.lock().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let bin = home.join("host");
    fs::create_dir(&bin).unwrap();
    let exe = env!("CARGO_BIN_EXE_adularia-host");
    let fake = |name: &str, body: &str| {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    let run = || {
        Command::new(exe)
            .args(["add", "demo", "--tailscale-only"])
            .env_clear()
            .env("HOME", home)
            .env("PATH", &bin)
            .env("ADULARIA_GPU", "nvidia")
            .output()
            .unwrap()
    };
    let units = home.join(".config/containers/systemd");
    fake(
        "systemctl",
        r#"if [ "$2" = show ]; then shift 4; for name; do echo not-found; done; fi"#,
    );
    fake(
        "podman",
        r#"if [ "$1" = run ]; then
echo 'name = "Moonshine"'
for p in 47984 47989 47990 47998 47999 48000 48010; do echo "port = $p"; done
fi"#,
    );
    for response in [
        None,
        Some("echo nvidia.com/gpu=all-other"),
        Some("echo nvidia.com/gpu=all; exit 1"),
    ] {
        if let Some(body) = response {
            fake("nvidia-ctk", body);
        }
        let out = run();
        assert!(!out.status.success());
        assert!(!units.join("demo.pod").exists());
    }
    fake(
        "nvidia-ctk",
        r#"test "$*" = "cdi list" || exit 1
echo nvidia.com/gpu=0
echo nvidia.com/gpu=all"#,
    );
    assert!(run().status.success());
    let generated = fs::read_to_string(units.join("demo.container")).unwrap();
    assert!(
        generated.contains("AddDevice=nvidia.com/gpu=all")
            && generated.contains("\nAddDevice=/dev/uinput\nAddDevice=/dev/uhid\n")
            && !generated.contains("/dev/dri")
            && !generated.contains("/dev/adularia")
            && !generated.contains("devpts")
    );
    assert!(generated.contains("ReadOnly=true") && generated.contains("Pod=demo.pod"));
}

#[test]
fn pairing_uses_selected_servers_local_panel() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let _guard = FIXTURES.lock().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let podman = home.join("podman");
    fs::write(&podman,r#"#!/bin/sh
case "$1" in
 ps) echo 'one|one|ghcr.io/porkloin/adularia:latest|aaaa
two|two|ghcr.io/porkloin/adularia:latest|bbbb';;
 exec)
    test "$2 $3 $4" = '-u gamer bbbb' || exit 1
    case "$5" in
      cat) printf '[ui]\nport = 32090\n';;
      /usr/bin/curl)
        echo "$*" >>"$HOME/log"
        if test -f "$HOME/reject"; then echo '{"error":"failed"}';else echo '{"message":"saved"}';fi;;
      *) exit 2;;
    esac;;
 *) exit 3;;
esac"#).unwrap();
    fs::set_permissions(&podman, fs::Permissions::from_mode(0o755)).unwrap();
    let pairing = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_adularia-host"))
            .arg("pairing")
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("PATH", home)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!pairing(&["off"]));
    assert!(!pairing(&["maybe", "--id", "two"]));
    assert!(!pairing(&["off", "--id", "missing"]));
    assert!(!home.join("log").exists());
    assert!(pairing(&["off", "--id", "two"]));
    assert!(pairing(&["--id=two", "on"]));
    let log = fs::read_to_string(home.join("log")).unwrap();
    for (line, enabled) in log.lines().zip([false, true]) {
        assert!(line.contains("http://127.0.0.1:32090/api/action"));
        assert!(line.contains("X-Moonshine-UI: 1"));
        assert!(line.contains("set_pairing") && line.contains(&format!("\"enabled\":{enabled}")));
    }
    assert_eq!(log.lines().count(), 2);
    fs::write(home.join("reject"), "").unwrap();
    assert!(!pairing(&["off", "--id", "two"]));
}

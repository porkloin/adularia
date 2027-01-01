//! Fake registry, Podman, sudo and user systemd. No installed host resources.
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};
const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn scope_and_recovery() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let units = home.join(".config/containers/systemd");
    fs::create_dir_all(&units).unwrap();
    for (name, pod) in [
        ("alice", "alice"),
        ("bob", "bob"),
        ("alice-web", "alice-gateway"),
    ] {
        fs::write(units.join(format!("{name}.container")),format!("[Container]\nContainerName={name}\nImage=ghcr.io/porkloin/adularia:main\nPod={pod}.pod\n")).unwrap();
    }
    let stub = |name: &str, script: &str| {
        let path = home.join(name);
        fs::write(
            &path,
            format!("#!/bin/sh\necho \"{name} $*\" >>\"$HOME/log\"\n{script}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    stub("skopeo", "echo \"$DIGEST\"");
    stub(
        "podman",
        r#"
case "$1" in
 pull)
    test "$3" = --policy=always && test "$4" = --signature-policy && test -s "$5" && test "$6" = "ghcr.io/porkloin/adularia@$DIGEST" && test ! -e "$HOME/reject" || exit 3;;
 ps) echo alice;;
 image) test ! -e "$HOME/legacy" && echo v2 || echo old;;
 pod|unshare|exec) exit 0;;
 run) case "$*" in
    *moonshine*) echo 'name = "demo"'
      for p in 47984 47989 47990 47998 47999 48000 48010; do echo "port = $p"; done;;
    *adularia-host-setup.sig) exit 1;;
    *) echo bundle;;
 esac;;
 container) if test -e "$HOME/mismatch" && test -e "$HOME/$5.service"; then echo wrong; elif test -e "$HOME/previous"; then echo "$PREVIOUS"; elif test -e "$HOME/current" || test -e "$HOME/$5.service"; then echo "$DIGEST"; else echo old; fi;;
 *) exit 2;;
esac"#,
    );
    stub(
        "sudo",
        "test \"$2\" = install-cli && test ! -e \"$HOME/no-sudo\"",
    );
    // Newer than any helper that this machine may have, unless the release predates revisions.
    stub(
        "tar",
        r#"/bin/mkdir -p "$4/$5"
printf '\177ELFfake' >"$4/$5/adularia-host"
test -e "$HOME/old-release" || echo "4000000000 hash" >"$4/$5/revision""#,
    );
    stub(
        "systemctl",
        r#"
case "$2" in
 show) if test "$3" = --property=LoadState; then
      shift 4
      for service do echo not-found; done
      exit 0
    fi
    if test "$5" = bob.service; then echo inactive; else echo active; fi;;
 start|restart|try-restart)
    if test -e "$HOME/fail"; then /bin/mv "$HOME/fail" "$HOME/recover"; exit 1; fi
    if test -e "$HOME/recover"; then /bin/rm "$HOME/recover"; exit 0; fi
    if test -e "$HOME/mismatch" && test -e "$HOME/$3"; then
      /bin/rm "$HOME/$3"
    else
      echo started >"$HOME/$3"
    fi;;
esac
exit 0"#,
    );
    let previous = format!("sha256:{}", "a".repeat(64));
    let log = home.join("log");
    let run = |args: &[&str]| {
        fs::write(&log, "").unwrap();
        Command::new(env!("CARGO_BIN_EXE_adularia-host"))
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("ADULARIA_GPU", "mesa")
            .env("PATH", home)
            .env("DIGEST", DIGEST)
            .env("PREVIOUS", &previous)
            .output()
            .unwrap()
    };
    let calls = || fs::read_to_string(&log).unwrap();
    let ok = |r: Output| assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let pin = |name: &str| units.join(format!("{name}.container.d/90-adularia-image.conf"));
    assert!(!run(&["update-container", "missing"]).status.success());
    assert!(calls().is_empty());
    for args in [
        &["update", "--id"][..],
        &["update", "--id="],
        &["tag", "--id", "edge"],
        &["tag", "edge", "--id", "--global"],
        &["update-cli", "--id", "alice"],
    ] {
        assert!(!run(args).status.success());
        assert!(calls().is_empty());
    }
    ok(run(&["update-cli"]));
    assert!(calls().contains("host/adularia-host-setup install-cli"));
    assert!(!calls().contains("systemctl") && !pin("alice").exists());
    let cli = home.join(adularia_helper::CLI);
    assert!(fs::read(&cli).unwrap().ends_with(b"ELFfake"));
    // Without new host files, the CLI changes without sudo.
    fs::write(home.join("old-release"), "").unwrap();
    fs::remove_file(&cli).unwrap();
    ok(run(&["update-cli"]));
    assert!(cli.is_file() && !calls().contains("sudo"));
    fs::remove_file(home.join("old-release")).unwrap();
    // A refused host update leaves everything else alone.
    fs::remove_file(&cli).unwrap();
    fs::write(home.join("no-sudo"), "").unwrap();
    assert!(!run(&["update"]).status.success());
    assert!(!cli.exists() && !calls().contains("systemctl"));
    fs::remove_file(home.join("no-sudo")).unwrap();
    fs::write(home.join("reject"), "").unwrap();
    assert!(!run(&["update"]).status.success());
    assert!(!calls().contains("sudo") && !calls().contains("systemctl"));
    fs::remove_file(home.join("reject")).unwrap();
    fs::write(home.join("fail"), "").unwrap();
    assert!(!run(&["update-container", "alice"]).status.success());
    assert!(!pin("alice").exists());
    assert!(calls().contains("systemctl --user start alice.service"));
    fs::write(home.join("mismatch"), "").unwrap();
    let bad = run(&["update-container", "--id", "alice"]);
    assert!(!bad.status.success());
    assert!(!pin("alice").exists());
    assert_eq!(
        calls().matches("start alice.service").count(),
        2,
        "{}",
        calls()
    );
    assert!(!home.join("alice.service").exists());
    assert_eq!(calls().matches("podman container inspect").count(), 3);
    fs::remove_file(home.join("mismatch")).unwrap();
    let unit = units.join("alice.container");
    let base = fs::read_to_string(&unit).unwrap() + "AddDevice=/dev/dri\n";
    fs::write(&unit, &base).unwrap();
    let notice = |r: Output| {
        assert!(r.status.success());
        String::from_utf8_lossy(&r.stdout).contains("alice: native Steam Controllers need")
    };
    assert!(notice(run(&["update-container", "--id=alice"])));
    assert!(calls().contains("stop alice-pod.service alice-gateway-pod.service"));
    assert!(calls().contains("try-restart alice-web.service"));
    assert!(!calls().contains("bob") && !calls().contains("sudo"));
    assert!(!pin("bob").exists());
    for name in ["alice", "alice-web"] {
        assert!(fs::read_to_string(pin(name)).unwrap().contains(DIGEST));
    }
    fs::write(home.join("current"), "").unwrap();
    let devices = units.join("alice.container.d/devices.conf");
    fs::write(
        &devices,
        "[Container]\nAddDevice=\nVolume=/dev/adularia:/dev:ro\n",
    )
    .unwrap();
    assert!(!notice(run(&["update-container", "alice"])));
    assert!(devices.is_file() && fs::read_to_string(&unit).unwrap() == base);
    ok(run(&["update-container"]));
    assert!(!calls().contains("restart") && !calls().contains("sudo"));
    assert!(pin("bob").is_file());
    ok(run(&["update"]));
    assert_eq!(calls().matches("podman pull").count(), 1);
    assert!(calls().contains("install-cli") && !calls().contains("daemon-reload"));
    let default = home.join(".config/adularia/image-tag");
    for args in [
        &["tag", "main"][..],
        &["tag", "edge", "missing"],
        &["tag", "edge", "alice", "bob"],
    ] {
        assert!(!run(args).status.success());
        assert!(calls().is_empty());
    }
    fs::write(home.join("legacy"), "").unwrap();
    assert!(!run(&["tag", "edge"]).status.success());
    assert!(!default.exists() && !calls().contains("systemctl"));
    fs::remove_file(home.join("legacy")).unwrap();
    ok(run(&["update", "--id", "alice"]));
    assert!(!calls().contains("sudo") && !calls().contains("bob"));
    ok(run(&["tag", "edge", "--id", "alice"]));
    assert!(!default.exists() && !calls().contains("try-restart"));
    assert!(!calls().contains("bob") && !calls().contains("sudo"));
    let selected = |name: &str| fs::read_to_string(pin(name)).unwrap();
    assert!(selected("alice").contains("# Tag=edge"));
    assert_eq!(selected("alice"), selected("alice-web"));
    assert!(selected("bob").contains("# Tag=latest"));
    ok(run(&["update"]));
    assert_eq!(calls().matches("podman pull").count(), 2);
    assert!(calls().contains("adularia:edge") && calls().contains("adularia:latest"));
    assert!(selected("alice").contains("# Tag=edge"));
    let versions = run(&["version"]);
    let report = String::from_utf8_lossy(&versions.stdout);
    assert!(
        versions.status.success()
            && report.contains("alice (updates: edge)")
            && report.contains("bob (updates: latest)"),
        "{report}"
    );
    assert_eq!(report.matches(DIGEST).count(), 3);
    assert!(report.contains("stopped") && !calls().contains("skopeo"));
    fs::write(home.join("previous"), "").unwrap();
    let one = run(&["version", "alice"]);
    let report = String::from_utf8_lossy(&one.stdout);
    assert!(
        one.status.success()
            && report.contains(&format!("image     {DIGEST}"))
            && report.contains(&format!("container {previous}"))
            && !report.contains("bob")
    );
    fs::remove_file(home.join("previous")).unwrap();
    ok(run(&["tag", "edge"]));
    assert_eq!(fs::read_to_string(&default).unwrap(), "edge");
    assert!(selected("bob").contains("# Tag=edge"));
    ok(run(&["add", "carol", "--tailscale-only"]));
    let new_unit = fs::read_to_string(units.join("carol.container")).unwrap();
    assert!(new_unit.contains(&format!("adularia@{DIGEST}\n# Tag=edge")));
    ok(run(&["update-container", "carol"]));
    assert!(calls().contains("adularia:edge"));
    ok(run(&["tag", "latest", "bob"]));
    assert_eq!(fs::read_to_string(&default).unwrap(), "edge");
    assert!(selected("bob").contains("# Tag=latest"));
    ok(run(&["tag", "latest", "--global"]));
    assert_eq!(fs::read_to_string(&default).unwrap(), "latest");
    assert!(selected("alice").contains("# Tag=latest"));
    fs::write(pin("alice"), "custom").unwrap();
    assert!(!run(&["update-container", "alice"]).status.success());
    assert_eq!(fs::read_to_string(pin("alice")).unwrap(), "custom");
    assert!(calls().is_empty());
}

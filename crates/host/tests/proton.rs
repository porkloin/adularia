//! The real CLI and its scripts, with podman exec running them in a temporary home and curl reading local files.
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

fn stub(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/bash\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn installs_lists_and_removes_builds() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    stub(
        &home.join("podman"),
        r#"
if [ "$1" = ps ]; then echo "alice|alice|ghcr.io/porkloin/adularia:latest|aaa"; exit; fi
while [ "$1" != aaa ]; do shift; done
shift; exec "$@""#,
    );
    // The last argument is a URL, or a file to write after the URL.
    stub(
        &home.join("curl"),
        r#"
case "${@: -1}" in
    */latest) cat "$HOME/release.json";;
    */tags/v2) cat "$HOME/bad.json";;
    https:*) echo 404 >&2; exit 22;;
    *) cp "$HOME/build.tar.gz" "${@: -1}";;
esac"#,
    );
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_adularia-host"))
            .arg("proton")
            .args(args)
            .env("HOME", home)
            .env(
                "PATH",
                format!("{}:{}", home.display(), std::env::var("PATH").unwrap()),
            )
            .output()
            .unwrap()
    };
    let ok = |out: Output| {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let src = home.join("src/GE-Proton1");
    fs::create_dir_all(&src).unwrap();
    for file in ["compatibilitytool.vdf", "proton"] {
        fs::write(src.join(file), "").unwrap();
    }
    let archive = home.join("build.tar.gz");
    let tar = Command::new("tar")
        .args(["-czf".as_ref(), archive.as_os_str(), "-C".as_ref()])
        .args([home.join("src").as_os_str(), "GE-Proton1".as_ref()])
        .status();
    assert!(tar.unwrap().success());
    let sum = Command::new("sha256sum").arg(&archive).output().unwrap();
    let sum = String::from_utf8(sum.stdout).unwrap();
    let release = |file: &str, tag: &str, sum: &str| {
        let url = format!(
            "https://github.com/GloriousEggroll/proton-ge-custom/releases/download/{tag}/p.tar.gz"
        );
        let json = serde_json::json!({"tag_name": tag, "assets": [
            {"name": "p.tar.gz", "digest": format!("sha256:{sum}"), "browser_download_url": url}]});
        fs::write(home.join(file), json.to_string()).unwrap();
    };
    release("release.json", "v1", &sum[..64]);
    release("bad.json", "v2", &"0".repeat(64));

    let steam = home.join(".local/share/Steam");
    let err = run(&["add", "ge"]);
    assert!(!err.status.success());
    assert!(String::from_utf8_lossy(&err.stderr).contains("Start Steam"));
    fs::create_dir_all(&steam).unwrap();
    stub(&steam.join("steam.sh"), "");

    assert!(!run(&["add", "ge", "v2"]).status.success());
    assert!(!run(&["add", "ge", "v3"]).status.success());
    assert!(!ok(run(&["list"])).contains("GE-Proton1"));
    assert!(ok(run(&["add", "ge"])).contains("Installed GE-Proton1"));
    assert!(ok(run(&["add", "ge"])).contains("already installed"));
    assert!(ok(run(&["list", "--id", "alice"])).contains("GE-Proton1\n"));
    let left = fs::read_dir(&steam)
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().starts_with(".proton")
        })
        .count();
    assert_eq!(left, 0);

    for args in [
        &[][..],
        &["add"],
        &["add", "other"],
        &["remove"],
        &["remove", ".."],
        &["remove", "../GE-Proton1"],
        &["remove", "missing"],
        &["add", "ge", "../../x"],
    ] {
        assert!(!run(args).status.success(), "{args:?}");
    }
    assert!(
        steam
            .join("compatibilitytools.d/GE-Proton1/proton")
            .exists()
    );
    ok(run(&["remove", "GE-Proton1"]));
    assert!(!steam.join("compatibilitytools.d/GE-Proton1").exists());
}

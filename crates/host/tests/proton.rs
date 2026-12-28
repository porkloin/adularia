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

#[test]
fn sets_defaults_and_variables() {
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
    stub(&home.join("pgrep"), r#"[ -e "$HOME/running" ]"#);
    stub(&home.join("systemctl"), r#"echo "$@" >> "$HOME/reloads""#);
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_adularia-host"))
            .arg("proton")
            .args(args)
            .env("HOME", home)
            .env(
                "PATH",
                format!("{}:{}", home.display(), std::env::var("PATH").unwrap()),
            )
            .output()
            .unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(text).unwrap())
    };

    let steam = home.join(".local/share/Steam");
    let other = home.join("other library/steamapps");
    let config = steam.join("config/config.vdf");
    fs::create_dir_all(steam.join("config")).unwrap();
    let build = steam.join("compatibilitytools.d/GE-1");
    fs::create_dir_all(&build).unwrap();
    fs::write(
        build.join("compatibilitytool.vdf"),
        "\"compatibilitytools\" { \"compat_tools\" { \"GE-1-name\" { \"install_path\" \".\" } } }",
    )
    .unwrap();
    let apps = steam.join("steamapps");
    for (library, id, dir, file) in [
        (&apps, "10", "Win", "bin/game.EXE"),
        (&apps, "20", "Native", "lib.so"),
        (&apps, "30", "Tool", "toolmanifest.vdf"),
        (&apps, "228980", "Steamworks Shared", "setup.exe"),
        (&other, "40", "Win Two's", "game.exe"),
    ] {
        let path = library.join("common").join(dir).join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
        fs::write(
            library.join(format!("appmanifest_{id}.acf")),
            format!("\"AppState\"\n{{\n\t\"installdir\"\t\t\"{dir}\"\n}}\n"),
        )
        .unwrap();
    }
    fs::write(apps.join("common/Native/helper.exe"), "").unwrap();
    fs::write(
        apps.join("libraryfolders.vdf"),
        format!(
            "\t\t\"path\"\t\t\"{}\"\n\t\t\"path\"\t\t\"{}\"\n",
            steam.display(),
            other.parent().unwrap().display()
        ),
    )
    .unwrap();

    assert!(run(&["default", "GE-1"]).1.contains("Start Steam"));
    let empty = "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t}\n\t\t}\n\t}\n}\n";
    fs::write(&config, empty).unwrap();
    fs::write(home.join("running"), "").unwrap();
    assert!(run(&["default", "GE-1"]).1.contains("Steam is running"));
    fs::remove_file(home.join("running")).unwrap();
    assert!(run(&["default", "GE-2"]).1.contains("not installed"));
    assert_eq!(fs::read_to_string(&config).unwrap(), empty);

    let (done, text) = run(&["default", "GE-1"]);
    assert!(done, "{text}");
    for line in ["  Win: GE-1\n", "  Win Two's: GE-1\n", "  Native: skipped"] {
        assert!(text.contains(line), "{text}");
    }
    let saved = fs::read_to_string(&config).unwrap();
    assert_eq!(saved.matches("\"GE-1-name\"").count(), 3, "{saved}");
    assert!(saved.contains("\"10\"") && saved.contains("\"40\""));
    assert!(run(&["default", "off"]).0);
    assert!(!fs::read_to_string(&config).unwrap().contains("GE-1-name"));

    let (done, text) = run(&["env", "set", "PROTON_A=1", "DXVK_CONFIG=a = b; c=d"]);
    assert!(done, "{text}");
    assert!(run(&["env", "unset", "PROTON_A"]).0);
    let (_, text) = run(&["env"]);
    assert!(text.contains("DXVK_CONFIG=\"a = b; c=d\"\n") && !text.contains("PROTON_A"));
    for args in [
        &["env", "set"][..],
        &["env", "set", "A"],
        &["env", "unset", "A"],
        &["env", "x"],
    ] {
        assert!(!run(args).0, "{args:?}");
    }
    let reloads = fs::read_to_string(home.join("reloads")).unwrap();
    assert_eq!(reloads.lines().count(), 2);
}

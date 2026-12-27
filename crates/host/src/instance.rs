use adularia_common::run;
use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{IsTerminal, Write},
    path::Path,
    process::Command,
};

fn server<'a>(listing: &'a str, requested: Option<&str>) -> Result<(&'a str, &'a str)> {
    let mut servers = Vec::new();
    for row in listing.lines() {
        let mut fields = row.split('|');
        let (Some(name), Some(pod), Some(image), Some(id)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // The web relay uses the very same image, but runs in the gateway pod.
        if name == pod
            && image.split([':', '@']).next() == Some("ghcr.io/porkloin/adularia")
            && name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            && requested.is_none_or(|wanted| wanted == name)
        {
            servers.push((name, id));
        }
    }
    match servers.as_slice() {
        [one] => Ok(*one),
        [] => bail!("no matching running Adularia server. Check podman ps"),
        many => bail!(
            "multiple servers running. Choose one with --id NAME: {}",
            many.iter().map(|s| s.0).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// The name and container ID of the one running server, or of the requested one.
pub fn find(requested: Option<&str>) -> Result<(String, String)> {
    let output = Command::new("podman")
        .args([
            "ps",
            "--no-trunc",
            "--format",
            "{{.Names}}|{{.PodName}}|{{.Image}}|{{.ID}}",
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "podman ps failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listing = String::from_utf8(output.stdout)?;
    let (name, id) = server(&listing, requested)?;
    Ok((name.into(), id.into()))
}

/// podman exec as the gaming user. Add the container ID and a command.
pub fn gamer() -> Command {
    let mut exec = Command::new("podman");
    exec.args([
        "exec",
        "--user",
        "gamer",
        "--workdir",
        "/home/gamer",
        "--env",
        "HOME=/home/gamer",
        "--env",
        "XDG_RUNTIME_DIR=/run/user/1000",
    ]);
    exec
}

pub fn dispatch(cmd: &str, args: Vec<OsString>, requested: Option<&str>) -> Result<()> {
    let mut copy = false;
    let mut positional = Vec::new();
    for arg in &args {
        if cmd == "mount" && arg == "--copy" {
            copy = true;
        } else {
            ensure!(
                !arg.as_encoded_bytes().starts_with(b"--"),
                "unknown option. Use --id NAME"
            );
            positional.push(arg);
        }
    }
    if cmd == "application" {
        ensure!(
            positional.len() == 2 && positional[0] == "add",
            "usage: adularia application add steam [--id NAME]"
        );
        ensure!(
            positional[1] == "steam",
            "unsupported application. Supported applications: steam"
        );
    } else if cmd == "shell" {
        ensure!(positional.is_empty(), "usage: adularia {cmd} [--id NAME]");
    } else if cmd == "pairing" {
        ensure!(
            positional.len() == 1 && (positional[0] == "on" || positional[0] == "off"),
            "usage: adularia pairing on|off [--id NAME]"
        );
    } else if cmd == "pair" {
        ensure!(
            (1..=2).contains(&positional.len())
                && positional[0].as_encoded_bytes().len() == 4
                && positional[0]
                    .as_encoded_bytes()
                    .iter()
                    .all(u8::is_ascii_digit),
            "usage: adularia pair PIN [uniqueid] [--id NAME]"
        );
    } else {
        ensure!(
            positional.len() == 1,
            "usage: adularia mount PATH/steamapps/common [--copy] [--id NAME]"
        );
    }
    let (name, id) = find(requested)?;
    let (name, id) = (name.as_str(), id.as_str());
    if matches!(cmd, "application" | "shell") {
        let mut exec = gamer();
        if cmd == "shell" {
            exec.arg("-i");
            if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
                exec.arg("-t");
            }
            return run(exec.args([id, "/bin/bash"]));
        }
        return run(exec.args([id, "/usr/libexec/adularia/install-steam"]));
    }
    if cmd == "pairing" {
        crate::web::set_pairing(id, positional[0] == "on")?;
        println!("{name}: pairing {}", positional[0].to_string_lossy());
        return Ok(());
    }
    if cmd == "pair" {
        return run(Command::new("podman")
            .args(["exec", id, "adularia-pair"])
            .args(positional));
    }
    let home = env::var_os("HOME").context("missing HOME")?;
    let units = Path::new(&home).join(".config/containers/systemd");
    mount(
        Path::new(&home),
        &units,
        name,
        Path::new(positional[0]),
        copy,
    )?;
    run(Command::new("systemctl").args(["--user", "daemon-reload"]))?;
    println!(
        "Run adularia restart --id {name} between streams. Steam registers imported games automatically. For missing titles, select Install on Imported games."
    );
    Ok(())
}

fn common(input: &Path) -> Result<std::path::PathBuf> {
    // Older commands accepted a library root. Only take its game payloads.
    let root = input
        .canonicalize()
        .context("opening Steam game directory")?;
    let src = if root.ends_with("steamapps/common") {
        root
    } else {
        root.join("steamapps/common")
    };
    ensure!(
        src.is_dir() && src.canonicalize()? == src,
        "choose a steamapps/common directory"
    );
    Ok(src)
}

fn seed(src: &Path, library: &Path, copy: bool) -> Result<()> {
    let apps = library.join("steamapps");
    fs::create_dir_all(&apps)?;
    use std::os::unix::fs::MetadataExt;
    ensure!(
        copy || fs::metadata(src)?.dev() == fs::metadata(&apps)?.dev(),
        "the games and ~/games are on different filesystems. Use --copy to allow a full copy"
    );
    let mode = if copy {
        "--reflink=auto"
    } else {
        "--reflink=always"
    };
    run(Command::new("cp")
        .args(["-R", "--no-dereference", mode, "--"])
        .arg(src).arg(apps.join("common")))
        .context("game import failed. Reflinks require the same supported filesystem. Use --copy to allow a full copy")?;
    crate::manifests::import(src, &apps)?;
    // Apply permissions to the new tree only. Never grant access to host Steam.
    run(Command::new("chmod")
        .args(["-R", "u+rwX", "--"])
        .arg(library))
}

fn mount(home: &Path, units: &Path, name: &str, input: &Path, copy: bool) -> Result<()> {
    let src = common(input)?;
    let base = units.join(format!("{name}.container"));
    let unit = fs::read_to_string(&base).with_context(|| format!("reading {}", base.display()))?;
    ensure!(
        !unit
            .lines()
            .map(str::trim)
            .any(|l| l.starts_with("Volume=") && l.contains(":/libraries/main")),
        "the base unit already mounts /libraries/main"
    );
    let dir = units.join(format!("{name}.container.d"));
    let dest = dir.join("library.conf");
    ensure!(
        !dest.try_exists()? && !dest.is_symlink(),
        "review existing {} before importing. Old overrides may still grant host write access",
        dest.display()
    );
    let imports = home.join("games/.imports");
    fs::create_dir_all(&imports)?;
    let target = imports.join(name);
    ensure!(
        !target.try_exists()? && !target.is_symlink(),
        "game import already exists at {}",
        target.display()
    );
    ensure!(
        !imports.canonicalize()?.starts_with(&src),
        "source contains the import directory"
    );
    fs::create_dir_all(&dir)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    writeln!(
        file,
        "[Container]\nVolume=%h/games/.imports/{name}/library:/libraries/main:Z"
    )?;
    let staging = tempfile::tempdir_in(&imports)?;
    let library = staging.path().join("library");
    seed(&src, &library, copy)?;
    run(Command::new("podman")
        .args(["unshare", "chown", "-hR", "1001:1001", "--"])
        .arg(&library))?;
    // Move the caller-owned parent, leaving the mapped gaming user its private library.
    fs::create_dir(&target)?;
    fs::rename(staging.path(), &target)?;
    file.persist_noclobber(dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_only_game_containers() {
        let one = "arcade|arcade|ghcr.io/porkloin/adularia:main|aaaa\narcade-web|arcade-gateway|ghcr.io/porkloin/adularia:main|bbbb\nother|other|localhost/game|cccc";
        assert_eq!(server(one, None).unwrap(), ("arcade", "aaaa"));
        assert!(server(one, Some("arcade-web")).is_err());
        let many = format!("{one}\nsecond|second|ghcr.io/porkloin/adularia@sha256:abc|dddd");
        assert!(
            server(&many, None)
                .unwrap_err()
                .to_string()
                .contains("--id")
        );
        assert_eq!(server(&many, Some("second")).unwrap(), ("second", "dddd"));
        assert!(server("", None).is_err());
    }

    #[test]
    fn skip_malformed_manifests_and_keep_game_files_private() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Steam Games");
        let src = root.join("steamapps/common");
        fs::create_dir_all(src.join("Game")).unwrap();
        fs::write(src.join("Game/data"), "host").unwrap();
        fs::write(root.join("steamapps/appmanifest_42.acf"), "host").unwrap();
        fs::create_dir(root.join("steamapps/compatdata")).unwrap();
        assert_eq!(common(&root).unwrap(), common(&src).unwrap());
        assert!(common(tmp.path()).is_err());
        let library = tmp.path().join("new");
        seed(&src, &library, true).unwrap();
        let apps = library.join("steamapps");
        assert!(!apps.join("appmanifest_42.acf").exists());
        assert!(!apps.join("compatdata").exists());
        let imported = apps.join("common/Game/data");
        assert_eq!(fs::read_to_string(&imported).unwrap(), "host");
        fs::write(&imported, "patch").unwrap();
        assert_eq!(fs::read_to_string(src.join("Game/data")).unwrap(), "host");
        let units = tmp.path().join("units");
        fs::create_dir_all(units.join("games.container.d")).unwrap();
        fs::write(units.join("games.container"), "[Container]").unwrap();
        let file = units.join("games.container.d/library.conf");
        fs::write(&file, "custom").unwrap();
        assert!(mount(tmp.path(), &units, "games", &src, true).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "custom");
    }
}

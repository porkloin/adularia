//! Rename only host-owned paths. Never traverse a game's home or its library.
use super::*;
use rustix::fs::{CWD, RenameFlags, renameat_with};

fn move_one(from: &Path, to: &Path) -> Result<()> {
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
        .with_context(|| format!("moving {} to {}", from.display(), to.display()))
}

// Match the fields emitted by add, including when the name is "game" or "pod".
fn rewrite(text: &str, old: &str, new: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let mut next = line.to_owned();
        for (prefix, suffix) in [
            ("ContainerName=", ""),
            ("PodName=", ""),
            ("PodName=", "-gateway"),
            ("Pod=", ".pod"),
            ("Pod=", "-gateway.pod"),
            ("PartOf=", "-pod.service"),
            ("BindsTo=", "-gateway-pod.service"),
            ("After=", "-gateway-pod.service"),
            ("WantedBy=", ".service"),
            ("Environment=TS_HOSTNAME=", ""),
            ("EnvironmentFile=%h/.config/adularia/", ".env"),
            (
                "ExecStartPost=/var/lib/adularia/adularia-host-setup gateway ",
                "",
            ),
            (
                "ExecStartPost=/usr/local/libexec/adularia/adularia-host-setup gateway ",
                "",
            ),
        ] {
            if line.trim_end() == format!("{prefix}{old}{suffix}") {
                next = format!("{prefix}{new}{suffix}\n");
                break;
            }
        }
        if line.starts_with("Volume=") || line.starts_with("ExecStartPre=") || line.starts_with('#')
        {
            for root in ["%h/games/", "%h/games/.imports/"] {
                next = next.replace(&format!("{root}{old}/"), &format!("{root}{new}/"));
            }
        }
        out.push_str(&next);
    }
    out
}

pub(super) fn server(home: &Path, units: &Path, old: &str, new: &str) -> Result<()> {
    let games = home.join("games");
    let settings = home.join(".config/adularia");
    let data = games.join(old);
    ensure!(
        data.is_dir() && !data.is_symlink(),
        "missing or linked server directory"
    );
    let env = settings.join(format!("{old}.env"));
    ensure!(
        env.is_file() && !env.is_symlink(),
        "missing or linked server settings"
    );
    let imports = games.join(".imports");
    ensure!(!imports.is_symlink(), "linked import root");
    let mut moves = vec![
        (data, games.join(new)),
        (env, settings.join(format!("{new}.env"))),
    ];
    if imports.join(old).try_exists()? {
        moves.push((imports.join(old), imports.join(new)));
    }
    let temp = tempfile::tempdir_in(&settings)?;
    let mut files = vec![];
    for suffix in [
        ".container",
        ".pod",
        "-gateway.pod",
        "-tailscale.container",
        "-web.container",
    ] {
        let file = units.join(format!("{old}{suffix}"));
        let dropins = units.join(format!("{old}{suffix}.d"));
        ensure!(
            !file.is_symlink() && !dropins.is_symlink(),
            "linked Quadlet or overrides"
        );
        if dropins.try_exists()? {
            ensure!(suffix == ".container", "review {}", dropins.display());
            let target = temp.path().join("overrides");
            fs::create_dir(&target)?;
            for entry in fs::read_dir(&dropins)? {
                let entry = entry?;
                let key = entry.file_name();
                ensure!(
                    entry.file_type()?.is_file()
                        && matches!(
                            key.to_str(),
                            Some(
                                "library.conf" | "90-adularia-image.conf" | "95-adularia-cpu.conf"
                            )
                        ),
                    "review override {}",
                    entry.path().display()
                );
                fresh(
                    &target.join(key),
                    &rewrite(&fs::read_to_string(entry.path())?, old, new),
                )?;
            }
            files.push((dropins, target, units.join(format!("{new}{suffix}.d"))));
        }
        if !file.try_exists()? && suffix.starts_with('-') && suffix.ends_with(".container") {
            continue;
        }
        let text = fs::read_to_string(&file)?;
        if suffix == ".container" {
            ensure!(
                property(&text, "ContainerName=") == Some(old)
                    && text
                        .lines()
                        .any(|l| l.starts_with(&format!("Volume=%h/games/{old}/home:"))),
                "not a CLI-managed server"
            );
        }
        if suffix.starts_with('-') && suffix.ends_with(".container") {
            ensure!(
                property(&text, "Pod=") == Some(&format!("{old}-gateway.pod")),
                "unrelated sidecar"
            );
        }
        let staged = temp.path().join(format!("{new}{suffix}"));
        fresh(&staged, &rewrite(&text, old, new))?;
        files.push((file, staged, units.join(format!("{new}{suffix}"))));
    }
    run(systemctl().args([
        "stop",
        &format!("{old}-pod.service"),
        &format!("{old}-gateway-pod.service"),
    ]))?;
    crate::cap::clear_temporary(old)?;
    for (src, staged, dest) in files {
        let backup = temp.path().join(src.file_name().unwrap());
        moves.push((src, backup));
        moves.push((staged, dest));
    }
    for (index, (from, to)) in moves.iter().enumerate() {
        if let Err(error) = move_one(from, to) {
            for (src, dest) in moves[..index].iter().rev() {
                if let Err(undo) = move_one(dest, src) {
                    bail!(
                        "{error:#}. Rollback failed: {undo:#}. Recover files in {}",
                        temp.keep().display()
                    )
                }
            }
            return Err(error).context("restored original files, server stopped");
        }
    }
    println!(
        "Renamed {old} to {new}. Moonshine’s display name is unchanged. Start with adularia start --id {new}."
    );
    if units.join(format!("{new}-web.container")).is_file() {
        println!(
            "After Tailscale connects, refresh the panel hostname with adularia web on --id {new}."
        );
    }
    run(systemctl().arg("daemon-reload"))
}

#[test]
fn move_preserves_both_files_if_destination_appears_after_preflight() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("old");
    let target = dir.path().join("new");
    fs::write(&source, "original").unwrap();
    fs::write(&target, "occupied").unwrap();
    assert!(move_one(&source, &target).is_err());
    assert_eq!(fs::read_to_string(source).unwrap(), "original");
    assert_eq!(fs::read_to_string(target).unwrap(), "occupied");
}

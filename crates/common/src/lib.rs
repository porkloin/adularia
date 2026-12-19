use anyhow::{Context, Result, ensure};
use std::{env, ffi::OsString, path::Path, process::Command};

pub fn arguments(aliases: &[(&str, &str)]) -> (String, Vec<OsString>) {
    let mut input = env::args_os();
    let name = input.next().unwrap_or_default();
    let cmd = aliases
        .iter()
        .find(|(alias, _)| Path::new(&name).file_name() == Some(alias.as_ref()))
        .map(|(_, command)| command.to_string())
        .unwrap_or_else(|| {
            input
                .next()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        });
    (cmd, input.collect())
}

pub fn run(cmd: &mut Command) -> Result<()> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd
        .status()
        .with_context(|| format!("starting {program}"))?;
    ensure!(status.success(), "{program} returned {status}");
    Ok(())
}

// Ubuntu mediates nested user namespaces independently of rootless Podman.
pub fn apparmor_required() -> Result<bool> {
    let path = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";
    match std::fs::read_to_string(path) {
        Ok(value) => Ok(value.trim() == "1"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("reading {path}")),
    }
}

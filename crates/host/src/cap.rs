//! Persistent quotas belong to the Quadlet. Temporary overrides live only in
//! the user manager's runtime directory and disappear on reboot.
use crate::servers::{output, systemctl};
use adularia_common::run;
use adularia_helper::install;
use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const HEADER: &str = "# Adularia CPU cap ";
const FILE: &str = "95-adularia-cpu.conf";
const USAGE: &str = "usage: adularia cap --id NAME (--cpu 25% [--for 2h] | off)";

fn seconds(text: &str) -> Result<u64> {
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .context("specify a duration such as 30m or 2h")?;
    let (n, unit) = text.split_at(split);
    let scale = match unit {
        "s" => 1,
        "m" => 60,
        "h" | "hr" => 3600,
        "d" => 86400,
        _ => bail!("use s, m, h or d"),
    };
    n.parse::<u64>()?
        .checked_mul(scale)
        .filter(|v| *v > 0 && *v <= 31536000)
        .context("duration must be between 1s and 365d")
}

fn parse(args: &[OsString]) -> Result<Option<(u32, Option<u64>)>> {
    if matches!(args, [v] if v == "off") {
        return Ok(None);
    }
    let mut pct = None;
    let mut duration = None;
    for pair in args.chunks(2) {
        let value = pair.get(1).and_then(|v| v.to_str()).context(USAGE)?;
        match pair[0].to_str() {
            Some("--cpu") if pct.is_none() => {
                let n = value.strip_suffix('%').unwrap_or(value).parse::<u32>()?;
                ensure!((1..=100).contains(&n), "CPU percentage must be 1–100");
                pct = Some(n);
            }
            Some("--for") if duration.is_none() => duration = Some(seconds(value)?),
            Some("--gpu") => bail!("GPU time quotas are not supported"),
            _ => bail!(USAGE),
        }
    }
    Ok(Some((pct.context(USAGE)?, duration)))
}

fn permanent(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.container.d")).join(FILE)
}
fn temporary(name: &str) -> Option<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|base| base.join(format!("systemd/user/{name}.service.d/{FILE}")))
}

fn read(path: &Path) -> Result<Option<String>> {
    ensure!(!path.is_symlink(), "refusing symlink {}", path.display());
    if !path.try_exists()? {
        return Ok(None);
    }
    let text = fs::read_to_string(path)?;
    ensure!(
        text.starts_with(HEADER)
            && text.lines().count() == 4
            && text
                .lines()
                .nth(1)
                .is_some_and(|s| s.starts_with("# Generation "))
            && text.lines().nth(2) == Some("[Service]")
            && text
                .lines()
                .nth(3)
                .is_some_and(|s| s.starts_with("CPUQuota=")),
        "review custom file {}",
        path.display()
    );
    Ok(Some(text))
}

fn write(path: &Path, text: Option<&str>) -> Result<()> {
    match text {
        Some(s) => install::write(path.to_str().context("invalid path")?, s.as_bytes(), 0o644),
        None if path.try_exists()? => Ok(fs::remove_file(path)?),
        None => Ok(()),
    }
}

pub fn clear_temporary(name: &str) -> Result<()> {
    if let Some(path) = temporary(name)
        && read(&path)?.is_some()
    {
        write(&path, None)?
    }
    Ok(())
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

pub fn summary(dir: &Path, name: &str) -> Result<Option<String>> {
    let mut text = None;
    if let Some(path) = temporary(name) {
        text = read(&path)?;
    }
    if text.is_none() {
        text = read(&permanent(dir, name))?;
    }
    let Some(text) = text else { return Ok(None) };
    let (pct, until) = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(HEADER))
        .and_then(|s| s.split_once(' '))
        .context("invalid cap")?;
    let expiry = until.parse::<u64>()?;
    let label = if expiry == 0 {
        String::new()
    } else {
        let left = expiry.saturating_sub(now()?);
        if left == 0 {
            " (expiry pending)".into()
        } else {
            format!(
                " ({:02}:{:02}:{:02} left)",
                left / 3600,
                left / 60 % 60,
                left % 60
            )
        }
    };
    Ok(Some(format!("{pct}% of host{label}")))
}

// Serialize with the CLI's Quadlet directory lock. An earlier timer must not
// remove a replacement, even if both were scheduled for the same second.
fn schedule(dir: &Path, path: &Path, until: u64, marker: &str) -> Result<()> {
    run(Command::new("systemd-run")
        .args([
            "--user",
            "--quiet",
            "--collect",
            "--expand-environment=no",
            "--timer-property=AccuracySec=1s",
            &format!("--on-calendar=@{until}"),
            "/usr/bin/flock",
        ])
        .arg(dir)
        .args([
            "/bin/sh",
            "-ec",
            r#"if [ -f "$1" ] && grep -Fxq -- "$2" "$1"; then
    rm -- "$1"
    systemctl --user daemon-reload
fi"#,
            "adularia-expire",
        ])
        .arg(path)
        .arg(marker))
}

// Reload can succeed even when the user manager has no CPU controller.
fn verify(name: &str, quota: u32) -> Result<()> {
    let group = output(systemctl().args([
        "show",
        "--property=ControlGroup",
        "--value",
        &format!("{name}.service"),
    ]))?;
    let group = group.trim();
    if group.is_empty() {
        return Ok(());
    } // Stopped. The quota applies on next start.
    let limit = fs::read_to_string(format!("/sys/fs/cgroup{group}/cpu.max"))
        .context("CPU controller unavailable")?;
    let mut pair = limit.split_whitespace();
    let value = pair.next().and_then(|n| n.parse::<u64>().ok());
    let period = pair.next().context("missing CPU period")?.parse::<u64>()?;
    ensure!(
        value == Some(period * u64::from(quota) / 100),
        "CPU quota did not take effect. Check service overrides"
    );
    Ok(())
}

pub fn apply(dir: &Path, name: &str, args: &[OsString]) -> Result<()> {
    let requested = parse(args)?;
    let base = permanent(dir, name);
    let temp = temporary(name).context("missing XDG_RUNTIME_DIR")?;
    let previous = read(&base)?;
    let overlay = read(&temp)?;
    let change = || -> Result<()> {
        if let Some((pct, duration)) = requested {
            let cpus = output(Command::new("getconf").arg("_NPROCESSORS_ONLN"))?
                .trim()
                .parse::<u32>()?;
            ensure!(cpus > 0, "no CPUs online");
            let quota = cpus.checked_mul(pct).context("invalid CPU count")?;
            let until = if let Some(d) = duration {
                now()? + d + 1
            } else {
                0
            };
            let marker = format!(
                "# Generation {}",
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
            );
            let data = format!(
                "{HEADER}{pct} {until}\n{marker}\n[Service]\nCPUQuota={}%\n",
                quota
            );
            if duration.is_some() {
                write(&temp, Some(&data))?;
                schedule(dir, &temp, until, &marker)?;
            } else {
                write(&base, Some(&data))?;
                write(&temp, None)?;
            }
            run(systemctl().arg("daemon-reload"))?;
            return verify(name, quota);
        }
        write(&base, None)?;
        write(&temp, None)?;
        run(systemctl().arg("daemon-reload"))
    };
    if let Err(err) = change() {
        write(&base, previous.as_deref())?;
        write(&temp, overlay.as_deref())?;
        run(systemctl().arg("daemon-reload"))?;
        return Err(err);
    }
    println!(
        "{name}: CPU cap {}",
        summary(dir, name)?.as_deref().unwrap_or("off")
    );
    Ok(())
}

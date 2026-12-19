//! Only the game member opts into this named profile. The distribution's
//! AppArmor service reloads /etc/apparmor.d at boot.
use crate::install::write;
use adularia_common::{apparmor_required, run};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

const PATH: &str = "/etc/apparmor.d/adularia-game";
const PROFILE: &[u8] = include_bytes!("../../../host/apparmor/adularia-game");

fn managed(path: &Path) -> Result<bool> {
    ensure!(!path.is_symlink(), "linked profile at {}", path.display());
    if !path.try_exists()? {
        return Ok(false);
    }
    ensure!(
        fs::read(path)? == PROFILE,
        "review existing {}",
        path.display()
    );
    Ok(true)
}

fn loaded() -> Result<bool> {
    let profiles = fs::read_to_string("/sys/kernel/security/apparmor/profiles")?;
    Ok(profiles
        .lines()
        .any(|line| line == "adularia-game (enforce)"))
}

fn parser(mode: &str) -> Result<()> {
    run(Command::new("apparmor_parser").args([mode, PATH]))
        .context("install the apparmor package and check the adularia-game profile")
}

pub fn install() -> Result<()> {
    if !apparmor_required()? {
        return Ok(());
    }
    let existing = managed(Path::new(PATH))?;
    if !existing {
        ensure!(!loaded()?, "adularia-game profile is already in use");
        write(PATH, PROFILE, 0o644)?;
    }
    if let Err(err) = parser(if existing { "-r" } else { "-a" }) {
        if !existing {
            fs::remove_file(PATH)?;
        }
        return Err(err);
    }
    check()
}

pub fn check() -> Result<()> {
    if apparmor_required()? {
        ensure!(
            managed(Path::new(PATH))? && loaded()?,
            "adularia-game AppArmor profile missing or not enforcing. Run quickstart"
        );
    }
    Ok(())
}

pub fn uninstall() -> Result<()> {
    if managed(Path::new(PATH))? {
        if Path::new("/sys/kernel/security/apparmor/profiles").try_exists()? && loaded()? {
            parser("-R")?;
        }
        fs::remove_file(PATH)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_local_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("adularia-game");
        assert!(!managed(&path).unwrap());
        fs::write(&path, PROFILE).unwrap();
        assert!(managed(&path).unwrap());
        fs::write(&path, "local policy").unwrap();
        assert!(managed(&path).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(path, &link).unwrap();
        assert!(managed(&link).is_err());
    }
}

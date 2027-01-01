//! Everything that root runs on the host: the boot setup, device rules, installation and signed updates.
//!
//! Raise the number in `host/revision` with every change here or in `host/`. A test checks it.
pub mod apparmor;
pub mod dev;
pub mod gpu;
pub mod install;
mod origin;
mod pad;
pub mod setup;
pub mod updates;

use anyhow::{Context, Result, ensure};
use nix::unistd::Uid;
use std::{
    env,
    ffi::OsString,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

/// The user's own copy of the CLI, under the home folder. Updates replace it without sudo.
pub const CLI: &str = ".local/lib/adularia/adularia";

/// The user's copy, when this is the root-owned program and a regular user runs it.
fn delegate() -> Option<PathBuf> {
    if Uid::effective().is_root() || env::current_exe().ok()? != Path::new(install::BIN) {
        return None;
    }
    let path = Path::new(&env::var_os("HOME")?).join(CLI);
    path.is_file().then_some(path)
}

/// Run a host command. Returns false for everything that belongs to the CLI.
pub fn dispatch(args: &[OsString]) -> Result<bool> {
    let mut words: Vec<_> = args.iter().filter_map(|arg| arg.to_str()).collect();
    if named("install.sh") {
        words.insert(0, "install");
    }
    let root = Uid::effective().is_root();
    // The boot unit runs this program without arguments. udev and its services name a device.
    match words[..] {
        ["origin"] => origin::answer()?,
        ["origin", input] => origin::ask(input)?,
        ["pad", node] => pad::assign(node)?,
        ["hidraw", "add", node] => dev::add(node)?,
        ["hidraw", "remove", node] => dev::remove(node)?,
        ["receive"] => updates::receive()?,
        ["revision"] => println!("{}", updates::revision()),
        [] if named("adularia-host-setup") => {
            ensure!(root, "run adularia as root");
            setup::setup()?;
        }
        ["install" | "setup" | "doctor" | "uninstall", ..] if !root => {
            anyhow::bail!("run adularia as root")
        }
        ["install"] => install::install(&sudo_user()?)?,
        ["install", user] => install::install(user)?,
        // Updates with sudo. Releases before 0.5.0 run it from the new CLI, which can do all that the helper does.
        ["install-cli"] if root => {
            let user = sudo_user()?;
            ensure!(
                Path::new(install::BIN).is_file(),
                "install Adularia first, or update the system image that has it"
            );
            ensure!(
                user == setup::configured()?,
                "run as the installed Quadlet owner"
            );
            install::install(&user)?;
        }
        ["setup"] => setup::setup()?,
        ["doctor"] => setup::doctor()?,
        ["uninstall"] => install::uninstall()?,
        _ => {
            let Some(path) = delegate() else {
                return Ok(false);
            };
            return Err(Command::new(&path).arg0("adularia").args(args).exec())
                .with_context(|| format!("starting {}", path.display()));
        }
    }
    Ok(true)
}

fn named(name: &str) -> bool {
    env::args_os()
        .next()
        .is_some_and(|arg| Path::new(&arg).file_name() == Some(name.as_ref()))
}

fn sudo_user() -> Result<String> {
    env::var("SUDO_USER").context("specify the Quadlet owner")
}

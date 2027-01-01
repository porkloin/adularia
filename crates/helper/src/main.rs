//! The program that root runs. For a regular user it starts that user's CLI.
use anyhow::{Result, bail};
use std::env;

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if adularia_helper::dispatch(&args)? {
        return Ok(());
    }
    if nix::unistd::Uid::effective().is_root() {
        bail!(
            "usage: sudo adularia setup | doctor | uninstall. Run other commands as your regular user"
        );
    }
    bail!("run the installer: https://github.com/porkloin/adularia#quick-start")
}

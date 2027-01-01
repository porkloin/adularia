mod cap;
mod compat;
mod gateway;
mod gpu;
mod info;
mod instance;
mod manifests;
mod proton;
mod servers;
mod update;
mod web;
use adularia_common::arguments;
use anyhow::{Context, Result, bail, ensure};
use nix::unistd::Uid;
use std::{env, ffi::OsString};

// Accept both spellings anywhere, without turning a missing ID into a global operation.
fn selector(args: Vec<OsString>) -> Result<(Vec<OsString>, Option<String>)> {
    let mut rest = Vec::new();
    let mut id = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let value = if arg == "--id" {
            args.next()
                .context("missing --id NAME")?
                .into_string()
                .map_err(|_| anyhow::anyhow!("invalid server name"))?
        } else if let Some(value) = arg.to_str().and_then(|s| s.strip_prefix("--id=")) {
            value.to_owned()
        } else {
            rest.push(arg);
            continue;
        };
        ensure!(
            !value.is_empty() && !value.starts_with('-') && id.is_none(),
            "specify one --id NAME"
        );
        id = Some(value);
    }
    Ok((rest, id))
}

fn main() -> Result<()> {
    let argv: Vec<_> = env::args_os().skip(1).collect();
    if adularia_helper::dispatch(&argv)? {
        return Ok(());
    }
    if let [op, name] = argv.as_slice()
        && op == "gateway"
    {
        return gateway::connect(name.to_str().context("invalid instance")?);
    }
    let (cmd, args) = arguments(&[]);
    if matches!(cmd.as_str(), "help" | "--help" | "-h" | "") {
        println!(
            "adularia quickstart | add [NAME] [--tailscale-only] | list | info | version
adularia application add steam [--id NAME]
adularia shell [--id NAME]
adularia proton list [SOURCE] | add SOURCE [VERSION] | remove NAME | default NAME|off
adularia proton env [set KEY=VALUE ... | unset KEY ...]
adularia rename NEW_NAME --id NAME
adularia start|stop|restart|delete --id NAME
adularia pair PIN [uniqueid] | pairing on|off | mount PATH/steamapps/common [--copy]
adularia tailscale | web on|off | tag latest|edge
adularia update | update-container | update-cli
Select one server with --id NAME or --id=NAME. Unscoped tag and update apply to all servers.
Host administration: install [USER] | setup | doctor | uninstall"
        );
        return Ok(());
    }
    if cmd == "quickstart" {
        ensure!(
            !Uid::effective().is_root() && args.is_empty(),
            "run adularia quickstart as your regular user"
        );
        let exe = env::current_exe()?;
        ensure!(
            exe.file_name().is_some_and(|name| name == "adularia-host"),
            "run quickstart from the extracted release"
        );
        // First, so that running servers keep a CLI to start with.
        update::install_cli(&std::fs::read(&exe)?)?;
        let helper = exe.with_file_name("adularia-host-setup");
        return adularia_common::run(
            std::process::Command::new("sudo")
                .arg(helper)
                .arg("install"),
        );
    }
    if matches!(
        cmd.as_str(),
        "add"
            | "cap"
            | "web"
            | "list"
            | "info"
            | "start"
            | "stop"
            | "restart"
            | "remove"
            | "delete"
            | "rename"
            | "tailscale"
            | "update"
            | "update-container"
            | "tag"
            | "update-cli"
            | "pair"
            | "pairing"
            | "mount"
            | "application"
            | "proton"
            | "shell"
            | "version"
    ) {
        ensure!(
            cmd == "version" || !Uid::effective().is_root(),
            "run as your regular user"
        );
        let (mut args, id) = selector(args)?;
        let cmd = match cmd.as_str() {
            "delete" => "remove",
            "update" if id.is_some() => "update-container",
            other => other,
        };
        if matches!(cmd, "pair" | "pairing" | "mount" | "application" | "shell") {
            return instance::dispatch(cmd, args, id.as_deref());
        }
        if cmd == "proton" {
            return proton::dispatch(args, id.as_deref());
        }
        if cmd == "rename" {
            ensure!(
                args.len() == 1 && id.is_some(),
                "usage: adularia rename NEW_NAME --id NAME"
            );
        }
        if cmd == "cap" {
            args.push(id.context("specify --id NAME")?.into());
        } else if let Some(name) = id {
            ensure!(cmd != "update-cli", "update-cli applies to the host");
            ensure!(
                !matches!(cmd, "tag" | "web") || args.len() == 1,
                "expected one value before --id NAME"
            );
            args.push(name.into());
        }
        if cmd == "version" {
            let revision = option_env!("ADULARIA_REVISION")
                .filter(|s| !s.is_empty())
                .unwrap_or("local build");
            println!("adularia {} ({revision})", env!("CARGO_PKG_VERSION"));
            return servers::versions(&args);
        }
        return servers::dispatch(cmd, &args);
    }
    bail!("unknown command {cmd}. Run adularia help")
}

//! Configure the game from inside its user namespace. Only the gateway holds Tailscale state.
use crate::servers::{output, systemctl};
use adularia_common::run;
use adularia_helper::install;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use toml_edit::{Array, DocumentMut, value};

const OFF: &str = "# adularia web off";
const CONFIG: &str = "/home/gamer/.config/moonshine/config.toml";

pub fn after_login(units: &Path, name: &str) {
    if let Err(err) = configure(units, name, None) {
        eprintln!(
            "Tailscale login succeeded but web setup failed: {err:#}. Retry with adularia web on --id {name}"
        );
    }
}

pub(crate) fn dns(doc: &serde_json::Value) -> Result<String> {
    let host = doc["Self"]["DNSName"]
        .as_str()
        .context("missing Tailscale DNS name")?
        .trim_end_matches('.');
    ensure!(
        host.contains('.')
            && host.split('.').all(|part| !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "invalid Tailscale DNS name"
    );
    Ok(host.to_owned())
}

const BACKEND: &str = "http://127.0.0.1:47990";

pub(crate) fn serving(ts: &str, host: &str) -> Result<bool> {
    let raw = output(Command::new("podman").args([
        "exec",
        ts,
        "tailscale",
        "serve",
        "status",
        "--json",
    ]))?;
    let state: serde_json::Value = serde_json::from_str(&raw)?;
    ensure!(
        state.is_null() || state.is_object(),
        "unexpected Serve status"
    );
    let key = format!("{host}:443");
    ensure!(
        state["AllowFunnel"]
            .as_object()
            .is_none_or(|map| map.values().all(|v| v == false)),
        "refusing to expose the panel through Funnel"
    );
    let route = &state["Web"][&key]["Handlers"]["/"];
    if route["Proxy"] == BACKEND {
        return Ok(true);
    }
    ensure!(
        route.is_null() && state["TCP"]["443"].is_null(),
        "HTTPS port 443 is in use. Review Tailscale Serve first"
    );
    Ok(false)
}

fn hostname(ts: &str) -> Result<String> {
    dns(&status(ts)?)
}

pub(crate) fn status(ts: &str) -> Result<serde_json::Value> {
    Ok(serde_json::from_str(&output(
        Command::new("podman").args(["exec", ts, "tailscale", "status", "--json", "--peers=false"]),
    )?)?)
}

fn panel(text: &str, host: &str, port: u16) -> Result<String> {
    let mut doc = text
        .parse::<DocumentMut>()
        .context("invalid Moonshine configuration")?;
    let ui = doc
        .get_mut("ui")
        .and_then(|i| i.as_table_mut())
        .context("missing [ui] section")?;
    ensure!(
        ui.get("port").and_then(|i| i.as_integer()).unwrap_or(47990) == i64::from(port),
        "unexpected Moonshine UI port"
    );
    ui["enabled"] = value(true);
    ui["streaming"] = value(true);
    ui["stream_host"] = value(host);
    for (key, items) in [
        ("allowed_hosts", &[host][..]),
        (
            "allowed_networks",
            &[
                "127.0.0.1/32",
                "::1/128",
                "10.233.253.1/32",
                "100.64.0.0/10",
            ][..],
        ),
    ] {
        if !ui.contains_key(key) {
            ui[key] = value(Array::new());
        }
        let array = ui[key].as_array_mut().context("expected a list in [ui]")?;
        for item in items {
            if !array.iter().any(|v| v.as_str() == Some(*item)) {
                array.push(*item);
            }
        }
    }
    Ok(doc.to_string())
}

// Moonshine saves the setting and applies it immediately, including on LAN-only servers.
pub(crate) fn set_pairing(id: &str, enabled: bool) -> Result<()> {
    let config = output(Command::new("podman").args(["exec", "-u", "gamer", id, "cat", CONFIG]))?;
    let doc = config
        .parse::<DocumentMut>()
        .context("invalid Moonshine configuration")?;
    let port = match doc.get("ui").and_then(|ui| ui.get("port")) {
        Some(value) => value
            .as_integer()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n != 0)
            .context("invalid Moonshine UI port")?,
        None => 47990,
    };
    let body = serde_json::json!({"action":"set_pairing","enabled":enabled});
    let reply = output(Command::new("podman").args([
        "exec",
        "-u",
        "gamer",
        id,
        "/usr/bin/curl",
        "-q",
        "--noproxy",
        "*",
        "-fsS",
        "--max-time",
        "10",
        "-H",
        "X-Moonshine-UI: 1",
        "--json",
        &body.to_string(),
        &format!("http://127.0.0.1:{port}/api/action"),
    ]))
    .context("could not change pairing. Check Moonshine’s local web UI")?;
    let response: serde_json::Value =
        serde_json::from_str(&reply).context("invalid Moonshine reply")?;
    ensure!(
        response["message"].is_string() && response.get("error").is_none(),
        "Moonshine did not confirm the pairing change"
    );
    Ok(())
}

fn configure_game(name: &str, host: &str, port: u16) -> Result<bool> {
    let current =
        output(Command::new("podman").args(["exec", "-u", "gamer", name, "cat", CONFIG]))?;
    let updated = panel(&current, host, port)?;
    if updated == current {
        return Ok(false);
    }
    let mut writer = Command::new("podman")
        .args([
            "exec",
            "-i",
            "-u",
            "gamer",
            name,
            "sh",
            "-ec",
            r#"
        test -f "$1" && test ! -L "$1" || exit 1
        tmp=$(mktemp "$1.XXXXXX")
        trap 'rm -f "$tmp"' EXIT
        cat > "$tmp"
        test "$(wc -c < "$tmp")" -eq "$2"
        mv -fT "$tmp" "$1"
    "#,
            "sh",
            CONFIG,
            &updated.len().to_string(),
        ])
        .stdin(Stdio::piped())
        .spawn()?;
    let sent = writer.stdin.take().unwrap().write_all(updated.as_bytes());
    let status = writer.wait()?;
    sent?;
    ensure!(status.success(), "could not save Moonshine settings");
    Ok(true)
}

fn settings(old: &str, enable: bool, port: u16) -> String {
    let mut text = String::new();
    for line in old
        .lines()
        .filter(|l| *l != OFF && !l.trim_start().starts_with("ADULARIA_WEB_PORT="))
    {
        text.push_str(line);
        text.push('\n');
    }
    if enable {
        text.push_str(&format!("ADULARIA_WEB_PORT={port}\n"));
    } else {
        text.push_str(OFF);
        text.push('\n');
    }
    text
}

fn save(path: &Path, text: &str) -> Result<()> {
    install::write(
        path.to_str().context("invalid path")?,
        text.as_bytes(),
        0o600,
    )
}

pub fn configure(units: &Path, name: &str, mode: Option<bool>) -> Result<()> {
    let path = units
        .parent()
        .and_then(Path::parent)
        .context("missing configuration directory")?
        .join(format!("adularia/{name}.env"));
    let old = fs::read_to_string(&path)?;
    let on = mode.unwrap_or(true);
    if mode.is_none() && old.lines().any(|l| l == OFF) {
        return Ok(());
    }
    let ts = format!("{name}-tailscale");
    let web = format!("{name}-web");
    let file = units.join(format!("{web}.container"));
    let mut unit = include_str!("../../../quadlet/adularia-web.container")
        .replace(
            "Pod=adularia-gateway.pod",
            &format!("Pod={name}-gateway.pod"),
        )
        .replace("/adularia.env", &format!("/{name}.env"));
    let original = unit.clone();
    unit.push_str(&format!("\n[Install]\nWantedBy={name}.service\n"));
    let exists = file.try_exists()?;
    if exists {
        let current = fs::read_to_string(&file)?;
        ensure!(
            current == unit || current == original,
            "review custom relay {}",
            file.display()
        );
    }
    if !on {
        let next = settings(&old, false, 0);
        save(&path, &next)?;
        if exists {
            run(systemctl().args(["stop", &format!("{web}.service")]))?;
        }
        if old
            .lines()
            .any(|l| l.trim_start().starts_with("ADULARIA_WEB_PORT="))
        {
            let active =
                output(systemctl().args(["is-active", &format!("{name}.service")])).is_ok();
            if active {
                let disable = || -> Result<()> {
                    if serving(&ts, &hostname(&ts)?)? {
                        run(Command::new("podman").args([
                            "exec",
                            &ts,
                            "tailscale",
                            "serve",
                            "--https=443",
                            "off",
                        ]))?;
                    }
                    Ok(())
                };
                let result = disable();
                crate::servers::start(units, name, true)?;
                result.context("relay stopped but could not check the Serve route")?;
            }
        }
        println!("{name}: web access off");
        return Ok(());
    }
    ensure!(
        units.join(format!("{ts}.container")).is_file(),
        "run adularia tailscale --id {name} first"
    );
    // Right after login tailscaled may report the Podman pod name until
    // containerboot applies TS_HOSTNAME. Keep that alias out of allowed_hosts.
    let mut host = hostname(&ts)?;
    let transient = format!("{}-gateway.", name.to_ascii_lowercase().replace('_', "-"));
    for _ in 0..20 {
        if !host.starts_with(&transient) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        host = hostname(&ts)?;
    }
    ensure!(
        !host.starts_with(&transient),
        "Tailscale is still using the gateway pod name. Retry after login"
    );
    let configured = serving(&ts, &host)?;
    let port = old
        .lines()
        .find_map(|l| l.strip_prefix("ADULARIA_PORT="))
        .unwrap_or("47989")
        .parse::<u16>()?
        .checked_add(1)
        .context("invalid web port")?;
    let next = settings(&old, true, port);
    let changed = configure_game(name, &host, port)?;
    save(&file, &unit)?;
    run(systemctl().arg("daemon-reload"))?;
    if next != old {
        save(&path, &next)?;
    }
    let restarted = next != old || changed;
    if restarted {
        crate::servers::start(units, name, true)?;
    }
    run(systemctl().args(["start", &format!("{web}.service")]))?;
    if !configured {
        if restarted {
            // The sidecar starts before tailscaled finishes restoring its identity.
            for _ in 0..20 {
                if hostname(&ts).is_ok_and(|value| value == host) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            ensure!(
                hostname(&ts)? == host,
                "Tailscale DNS name changed during setup"
            );
        }
        run(Command::new("podman").args([
            "exec",
            &ts,
            "tailscale",
            "serve",
            "--bg",
            "--https=443",
            BACKEND,
        ]))?;
    }
    println!("Moonshine https://{host}/   Play https://{host}/play");
    Ok(())
}

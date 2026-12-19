//! Read live Moonlight endpoints without starting any container.
use crate::{
    servers::{output, property},
    web,
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
    process::Command,
};

fn lan_addresses() -> Result<BTreeSet<Ipv4Addr>> {
    let routes = output(Command::new("ip").args([
        "-j", "-4", "route", "show", "scope", "link", "proto", "kernel",
    ]))?;
    Ok(serde_json::from_str::<Vec<serde_json::Value>>(&routes)?
        .iter()
        .filter(|r| {
            !r["flags"]
                .as_array()
                .is_some_and(|flags| flags.iter().any(|f| f == "linkdown"))
        })
        .filter_map(|r| r["prefsrc"].as_str()?.parse().ok())
        .filter(Ipv4Addr::is_private)
        .collect())
}

fn tail_hosts(ts: &str, port: u16, relay: bool) -> Result<(Vec<String>, Option<String>)> {
    let status = web::status(ts)?;
    let mut hosts = Vec::new();
    let mut panel = None;
    if status["BackendState"] == "Running" {
        if status["CurrentTailnet"]["MagicDNSEnabled"] != false
            && let Ok(host) = web::dns(&status)
        {
            hosts.push(format!("{host}:{port}"));
            if relay && web::serving(ts, &host).unwrap_or(false) {
                panel = Some(format!("https://{host}"));
            }
        }
        if let Some(ips) = status["TailscaleIPs"].as_array() {
            for ip in ips
                .iter()
                .filter_map(|s| s.as_str()?.parse::<Ipv4Addr>().ok())
            {
                hosts.push(format!("{ip}:{port}"));
            }
        }
    }
    Ok((hosts, panel))
}

fn lan_hosts(name: &str, port: u16, ips: &BTreeSet<Ipv4Addr>) -> Result<BTreeSet<SocketAddrV4>> {
    let ports = output(Command::new("podman").args(["port", &format!("{name}-gateway-infra")]))?;
    let mut hosts = BTreeSet::new();
    let prefix = format!("{port}/tcp -> ");
    for addr in ports
        .lines()
        .filter_map(|l| l.strip_prefix(&prefix)?.parse::<SocketAddrV4>().ok())
    {
        for ip in ips {
            if addr.ip().is_unspecified() || addr.ip() == ip {
                hosts.insert(SocketAddrV4::new(*ip, addr.port()));
            }
        }
    }
    Ok(hosts)
}

pub fn show(servers: &BTreeMap<String, PathBuf>) -> Result<()> {
    let n = servers.len();
    println!(
        "Moonshine hosts ({n} server{})",
        if n == 1 { "" } else { "s" }
    );
    if n == 0 {
        return Ok(());
    }
    let ps = output(Command::new("podman").args(["ps", "--format", "{{.Names}}|{{.PodName}}"]))?;
    let running: BTreeMap<_, _> = ps.lines().filter_map(|l| l.split_once('|')).collect();
    let ips = lan_addresses();
    for (name, dir) in servers {
        let active = running.get(name.as_str()).copied() == Some(name.as_str());
        println!("\n{name}{}", if active { "" } else { " (stopped)" });
        match crate::cap::summary(dir, name) {
            Ok(Some(text)) => println!("  CPU cap    {text}"),
            Err(_) => println!("  CPU cap    unavailable"),
            _ => {}
        }
        if !active {
            continue;
        }
        let unit = fs::read_to_string(dir.join(format!("{name}.container")))?;
        let port = property(&unit, "Environment=ADULARIA_PAIR_PORT=")
            .unwrap_or("47989")
            .parse::<u16>()?;
        let ts = format!("{name}-tailscale");
        let mut found = false;
        if running.get(ts.as_str()).copied() == Some(&format!("{name}-gateway")) {
            let relay = running.get(format!("{name}-web").as_str()).copied()
                == Some(&format!("{name}-gateway"));
            match tail_hosts(&ts, port, relay) {
                Ok((hosts, panel)) if !hosts.is_empty() => {
                    for host in hosts {
                        println!("  Tailscale  {host}");
                        found = true;
                    }
                    if let Some(url) = panel {
                        println!("  Web UI     {url}/\n  Play       {url}/play");
                    }
                }
                _ => println!("  Tailscale unavailable"),
            }
        } else if dir.join(format!("{ts}.container")).is_file() {
            println!("  Tailscale stopped");
        }
        match ips
            .as_ref()
            .ok()
            .and_then(|ips| lan_hosts(name, port, ips).ok())
        {
            Some(hosts) => {
                for host in hosts {
                    println!("  LAN        {host}");
                    found = true;
                }
            }
            None => println!("  LAN lookup unavailable"),
        }
        if !found {
            println!("  No active Moonshine hosts");
        }
    }
    Ok(())
}

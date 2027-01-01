//! Connect two rootless pod infra namespaces. No host network administration.
use adularia_common::run;
use anyhow::{Context, Result, ensure};
use nix::unistd::Uid;
use std::{
    env,
    io::Write,
    net::Ipv4Addr,
    process::{Command, Stdio},
};

fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd.stderr(Stdio::inherit()).output()?;
    ensure!(out.status.success(), "{cmd:?} failed");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn infra(name: &str, mode: &str) -> Result<String> {
    let info = output(Command::new("podman").args([
        "container",
        "inspect",
        "--format",
        "{{.HostConfig.NetworkMode}} {{.State.Pid}}",
        name,
    ]))?;
    let (network, pid) = info.split_once(' ').context("invalid infra inspection")?;
    ensure!(
        network == mode && pid.parse::<u32>()? > 1,
        "{name} must be running with network {mode}"
    );
    Ok(pid.to_owned())
}

fn inside(pid: &str, tool: &str) -> Command {
    let mut cmd = Command::new("podman");
    cmd.args(["unshare", "nsenter", "--target", pid, "--net", "--", tool]);
    cmd
}

fn routes() -> Result<(String, String)> {
    let json = output(Command::new("ip").args(["-j", "-4", "route", "show", "table", "all"]))?;
    networks(&json)
}

fn networks(json: &str) -> Result<(String, String)> {
    let mut nets = Vec::new();
    let mut lan = Vec::new();
    for route in serde_json::from_str::<Vec<serde_json::Value>>(json)? {
        let dst = route["dst"].as_str().context("missing route destination")?;
        if dst == "default" {
            continue;
        }
        let (ip, len) = dst.split_once('/').unwrap_or((dst, "32"));
        let len = len.parse::<u8>()?;
        ensure!(len <= 32, "invalid IPv4 route");
        let ip = ip.parse::<Ipv4Addr>()?;
        let net = format!("{ip}/{len}");
        // Ignore local/broadcast entries, VPN policy tables and routed subnets.
        let private_prefix = match ip.octets() {
            [10, ..] => 8,
            [172, 16..=31, ..] => 12,
            [192, 168, ..] => 16,
            _ => 33,
        };
        if route["protocol"] == "kernel"
            && route["scope"] == "link"
            && route["table"].is_null()
            && route["type"].is_null()
            && len >= private_prefix
        {
            lan.push(net.clone());
        }
        nets.push(net);
    }
    ensure!(!nets.is_empty(), "missing host networks");
    Ok((nets.join(", "), lan.join(", ")))
}

fn policy(
    wan: &str,
    clients: Option<&str>,
    port: u16,
    web: bool,
    routes: &str,
    lan: &str,
) -> Result<String> {
    ensure!(
        !wan.is_empty()
            && wan
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            && !matches!(wan, "game0" | "lo" | "tailscale0"),
        "invalid uplink"
    );
    let explicit;
    let (lan, tail) = match clients {
        None => (lan, "100.64.0.0/10"),
        Some("tailscale") => ("", "100.64.0.0/10"),
        Some(list) => {
            explicit = list
                .split(',')
                .map(|s| s.trim().parse::<Ipv4Addr>().map(|ip| ip.to_string()))
                .collect::<Result<Vec<_>, _>>()
                .context("invalid ADULARIA_CLIENTS")?
                .join(", ");
            (explicit.as_str(), explicit.as_str())
        }
    };
    ensure!(
        (1029..=65514).contains(&port),
        "invalid Moonshine HTTP port"
    );
    let mut udp = format!("{}, {}, {}", port + 9, port + 10, port + 11);
    let lan_udp = udp.clone();
    if web {
        udp.push_str(&format!(", {}", port + 1));
    }
    Ok(include_str!("gateway.nft")
        .replace("@wan@", wan)
        .replace(
            "@lan@",
            &if lan.is_empty() {
                String::new()
            } else {
                format!("elements = {{ {lan} }}")
            },
        )
        .replace("@tail@", tail)
        .replace("@routes@", routes)
        .replace("@ui@", &(port + 1).to_string())
        .replace("@tcp@", &format!("{}, {}, {}", port - 5, port, port + 21))
        .replace("@udp@", &lan_udp)
        .replace("@tail_udp@", &udp)
        .replace(
            "@https@",
            if web {
                r#"iifname "tailscale0" ip saddr @tail tcp dport 443 accept"#
            } else {
                ""
            },
        ))
}

pub fn connect(name: &str) -> Result<()> {
    ensure!(
        !Uid::effective().is_root(),
        "run the gateway as the rootless Podman user"
    );
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            && !name.starts_with('-'),
        "invalid instance"
    );
    let game = infra(&format!("{name}-infra"), "none")?;
    let gw = infra(&format!("{name}-gateway-infra"), "pasta")?;
    let default = output(inside(&gw, "ip").args(["-j", "-4", "route", "show", "default"]))?;
    let routes_json: serde_json::Value = serde_json::from_str(&default)?;
    let wan = routes_json[0]["dev"]
        .as_str()
        .context("missing IPv4 uplink")?;
    let port = env::var("ADULARIA_PORT")
        .unwrap_or_else(|_| "47989".into())
        .parse::<u16>()?;
    let web = env::var("ADULARIA_WEB_PORT").ok();
    if let Some(ref value) = web {
        ensure!(
            Some(value.parse::<u16>()?) == port.checked_add(1),
            "ADULARIA_WEB_PORT must be the HTTP port plus one"
        );
    }
    let (routes, lan) = routes()?;
    let clients = env::var_os("ADULARIA_CLIENTS");
    let rules = policy(
        wan,
        clients
            .as_ref()
            .map(|s| s.to_str().context("invalid ADULARIA_CLIENTS"))
            .transpose()?,
        port,
        web.is_some(),
        &routes,
        &lan,
    )?;

    let dir = env::var_os("XDG_RUNTIME_DIR").context("missing runtime directory")?;
    let path = std::path::Path::new(&dir).join(format!("{name}-resolv.conf"));
    adularia_helper::install::write(
        path.to_str().context("invalid runtime path")?,
        b"nameserver 169.254.1.1\n",
        0o644,
    )?;

    // Refuse old, still-connected pods. No interfaces come up until the filter is installed.
    run(inside(&gw, "ip").args([
        "link", "add", "name", "game0", "type", "veth", "peer", "name", "eth0", "netns", &game,
    ]))?;
    let mut nft = inside(&gw, "nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .spawn()?;
    nft.stdin
        .take()
        .context("missing nft stdin")?
        .write_all(rules.as_bytes())?;
    ensure!(nft.wait()?.success(), "gateway filter rejected");
    let active =
        output(inside(&gw, "nft").args(["-n", "list", "chain", "inet", "adularia", "forward"]))?;
    ensure!(
        active.contains("policy drop") && active.contains("iifname \"game0\""),
        "gateway filter unavailable"
    );
    run(inside(&gw, "sysctl").args(["-q", "-w", "net.ipv4.ip_forward=1"]))?;
    for (pid, dev, addr) in [
        (&gw, "game0", "10.233.253.1/30"),
        (&game, "eth0", "10.233.253.2/30"),
    ] {
        run(inside(pid, "ip").args(["addr", "add", addr, "dev", dev]))?;
        run(inside(pid, "ip").args(["link", "set", dev, "up"]))?;
    }
    run(inside(&game, "ip").args(["route", "add", "default", "via", "10.233.253.1"]))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_clients() {
        let (routes, lan) = networks(
            r#"[
            {"dst":"192.168.4.0/24","protocol":"kernel","scope":"link"},
            {"dst":"10.0.0.0/8","protocol":"kernel","scope":"link","table":"52"},
            {"dst":"192.168.0.0/12","protocol":"kernel","scope":"link"},
            {"dst":"172.16.0.0/16"}, {"dst":"100.64.0.1"},
            {"dst":"8.8.8.0/24","protocol":"kernel","scope":"link"}
        ]"#,
        )
        .unwrap();
        assert_eq!(lan, "192.168.4.0/24");
        assert!(routes.contains("8.8.8.0/24"));
        for (mode, expected) in [
            (None, "192.168.4.0/24"),
            (Some("tailscale"), ""),
            (Some("10.1.2.3"), "10.1.2.3"),
        ] {
            let rules = policy("wan0", mode, 47989, true, &routes, &lan).unwrap();
            let sets = rules.split("set private").next().unwrap();
            assert_eq!(sets.contains("192.168.4.0/24"), mode.is_none());
            let lan_set = sets.lines().find(|line| line.contains("set lan ")).unwrap();
            assert_eq!(lan_set.contains("elements"), !expected.is_empty());
            if !expected.is_empty() {
                assert!(lan_set.contains(expected));
            }
            assert!(rules.contains(r#"iifname "tailscale0" ip saddr @tail tcp dport 443"#));
            assert!(rules.contains(r#"iifname "game0" ip daddr @private drop"#));
            assert_eq!(sets.contains("100.64.0.0/10"), mode != Some("10.1.2.3"));
        }
    }

    #[test]
    fn rejects_untrusted_rule_fragments() {
        for bad in ["", "0.0.0.0/0", "::1", "100.90.0.2,", "10.1.1.3 } accept"] {
            assert!(policy("enp1s0", Some(bad), 47989, false, "10.0.0.0/8", "").is_err());
        }
        for dev in ["lo", "tailscale0", "game0", "bad\""] {
            assert!(policy(dev, None, 47989, false, "10.0.0.0/8", "").is_err());
        }
        for base in [0, 1028, 65515] {
            assert!(policy("wan", None, base, false, "10.0.0.0/8", "").is_err());
        }
    }

    #[test]
    fn forwarding_keeps_private_destinations_filtered_after_reply_and_dns_rules() {
        for clients in [None, Some("tailscale")] {
            let policy = policy(
                "wan0",
                clients,
                31989,
                true,
                "192.168.20.0/24",
                "192.168.20.0/24",
            )
            .unwrap();
            for net in [
                "10.0.0.0/8",
                "100.64.0.0/10",
                "172.16.0.0/12",
                "192.168.0.0/16",
                "192.168.20.0/24",
            ] {
                assert!(
                    policy
                        .split_once("set private {")
                        .unwrap()
                        .1
                        .split_once('}')
                        .unwrap()
                        .0
                        .contains(net)
                );
            }
            let mut rules = policy
                .split_once("chain forward {")
                .unwrap()
                .1
                .lines()
                .map(str::trim);
            for line in [
                "type filter hook forward priority filter; policy drop;",
                "meta nfproto ipv6 drop",
                "ct state invalid drop",
                r#"iifname "game0" ip saddr != 10.233.253.2 drop"#,
                r#"oifname "game0" ip daddr != 10.233.253.2 drop"#,
                r#"iifname "game0" oifname "wan0" ip daddr @lan ct status dnat ct direction reply ct state established accept"#,
                r#"iifname "game0" oifname "tailscale0" ip daddr @tail ct status dnat ct direction reply ct state established accept"#,
                r#"iifname "game0" oifname "wan0" ip daddr 169.254.1.1 meta l4proto { tcp, udp } th dport 53 accept"#,
                r#"iifname "game0" ip daddr @private drop"#,
                r#"iifname "game0" oifname "wan0" meta l4proto { tcp, udp } accept"#,
            ] {
                assert!(rules.any(|l| l == line), "missing or out of order: {line}");
            }
        }
    }

    #[test]
    fn only_publishes_browser_udp_on_request() {
        for web in [false, true] {
            let rules = policy(
                "wan0",
                Some("100.100.0.2, 192.168.1.4"),
                31989,
                web,
                "10.0.0.0/8",
                "",
            )
            .unwrap();
            assert!(rules.contains("31984, 31989, 32010"));
            assert!(rules.contains("31998, 31999, 32000"));
            assert_eq!(rules.contains("32000, 31990"), web);
            assert_eq!(rules.contains("dport 443"), web);
            assert!(!rules.contains("dport 31990"));
            assert!(
                rules
                    .lines()
                    .filter(|l| l.contains("udp dport") && l.contains("31990"))
                    .all(|l| l.contains("tailscale0"))
            );
            assert!(rules.contains("policy drop"));
        }
    }
}

//! Opt-in rootless test. No GPU, published ports or Tailscale login.
use std::{env, fs, path::PathBuf, process::Command};

fn output(command: &mut Command) -> String {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}

struct Pod(String);
impl Pod {
    fn start(name: &str, network: &str) -> Self {
        let pod = Self(output(Command::new("podman").args([
            "pod",
            "create",
            "--uidmap=0:1:65536",
            "--gidmap=0:1:65536",
            "--share=net,uts",
            "--name",
            name,
            "--infra-name",
            &format!("{name}-infra"),
            "--network",
            network,
        ])));
        output(Command::new("podman").args(["pod", "start", &pod.0]));
        pod
    }

    fn inspect(&self, args: &[&str]) -> String {
        let id = output(Command::new("podman").args([
            "pod",
            "inspect",
            "--format",
            "{{.InfraContainerID}}",
            &self.0,
        ]));
        let pid =
            output(Command::new("podman").args(["inspect", "--format", "{{.State.Pid}}", &id]));
        output(
            Command::new("podman")
                .args(["unshare", "nsenter", "-t", &pid, "-n", "--"])
                .args(args),
        )
    }
}
impl Drop for Pod {
    fn drop(&mut self) {
        let _ = Command::new("podman")
            .args(["pod", "rm", "-t", "0", "-f", &self.0])
            .output();
    }
}

#[test]
#[ignore = "requires rootless Podman, pasta, nft, ip and an IPv4 default route"]
fn gateway_lifecycle() {
    let name = format!("adularia-net-test-{}", std::process::id());
    let new_gateway = || Pod::start(&format!("{name}-gateway"), "pasta:--no-splice,-4");
    let gateway = new_gateway();
    let game = Pod::start(&name, "none");
    let route = || game.inspect(&["ip", "route", "show", "default"]);
    let mut connect = Command::new(env!("CARGO_BIN_EXE_adularia-host"));
    connect
        .args(["gateway", &name])
        .env_remove("ADULARIA_PORT")
        .env_remove("ADULARIA_WEB_PORT");
    let invalid = connect.env("ADULARIA_CLIENTS", "invalid").output().unwrap();
    assert!(!invalid.status.success());
    assert!(route().is_empty());
    output(connect.env_remove("ADULARIA_CLIENTS"));
    assert!(route().contains("via 10.233.253.1"));
    let rules = gateway.inspect(&["nft", "-n", "list", "table", "inet", "adularia"]);
    assert!(rules.contains("policy drop") && rules.contains("100.64.0.0/10"));
    assert!(!rules.contains("dport 443"));
    drop(gateway);
    assert!(route().is_empty());
    let replacement = new_gateway();
    output(
        connect
            .env("ADULARIA_WEB_PORT", "47990")
            .env("ADULARIA_CLIENTS", "tailscale"),
    );
    let web_rules = replacement.inspect(&["nft", "-n", "list", "table", "inet", "adularia"]);
    assert!(web_rules.contains("dport 443"));
    let media: Vec<_> = web_rules
        .lines()
        .filter(|l| l.contains("udp dport") && l.contains("47990"))
        .collect();
    assert_eq!(media.len(), 2);
    assert!(media.iter().all(|line| line.contains("tailscale0")));
    let dir = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").unwrap());
    fs::remove_file(dir.join(format!("{name}-resolv.conf"))).unwrap();
}

#[test]
fn production_quadlets_keep_game_and_gateway_separate() {
    let game = include_str!("../../../quadlet/adularia.container");
    let pod = include_str!("../../../quadlet/adularia.pod");
    let gateway = include_str!("../../../quadlet/adularia-gateway.pod");
    for (text, requirements) in [
        (
            game,
            &[
                "Pod=adularia.pod",
                "ReadOnly=true",
                "SecurityLabelType=container_userns_t",
            ][..],
        ),
        (
            pod,
            &[
                "Network=none",
                "PodmanArgs=--share=net,uts",
                "BindsTo=adularia-gateway-pod.service",
                "After=adularia-gateway-pod.service",
                "ExecStartPost=/usr/local/libexec/adularia/adularia-host-setup gateway adularia",
            ][..],
        ),
        (
            gateway,
            &[
                "Network=pasta:--no-splice,-4",
                "PodmanArgs=--share=net,uts --exit-policy=continue",
                "PartOf=adularia-pod.service",
            ][..],
        ),
    ] {
        for required in requirements {
            assert!(
                text.lines().any(|line| line == *required),
                "missing {required}"
            );
        }
    }
    for unit in [pod, gateway] {
        for required in ["UIDMap=0:1:65536", "GIDMap=0:1:65536"] {
            assert!(unit.lines().any(|l| l == required), "missing {required}");
        }
    }
    for unit in [game, pod] {
        assert!(!unit.lines().any(|l| l.starts_with("PublishPort=")
            || l.starts_with("Volume=") && l.contains("/tailscale")));
    }
}

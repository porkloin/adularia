use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn moonlight_addresses_follow_running_pods() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let units = home.join(".config/containers/systemd");
    let info = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_adularia-host"))
            .arg("info")
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("PATH", home)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(info(&[]).contains("0 servers"));
    assert!(!units.exists());
    fs::create_dir_all(&units).unwrap();
    for name in ["adularia", "arcade", "private", "idle"] {
        let extra = if name == "arcade" {
            "Environment=ADULARIA_PAIR_PORT=31989\n"
        } else {
            ""
        };
        fs::write(units.join(format!("{name}.container")),format!("[Container]\nContainerName={name}\nImage=ghcr.io/porkloin/adularia:latest\nPod={name}.pod\n{extra}")).unwrap();
    }
    let stub = |name: &str, body: &str| {
        let path = home.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    stub(
        "ip",
        r#"echo '[{"prefsrc":"192.168.1.42"},{"prefsrc":"192.168.1.42"},{"prefsrc":"10.1.1.9","flags":["linkdown"]},{"prefsrc":"100.88.0.2"}]'"#,
    );
    stub(
        "podman",
        r#"
if [ "$4" = serve ]; then
 echo '{"Web":{"arcade-2.example.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:47990"}}}}}'
 exit 0
fi
case "$1 $2" in
"ps --format") echo 'arcade|arcade
arcade-tailscale|arcade-gateway
arcade-web|arcade-gateway
adularia|adularia
adularia-tailscale|adularia-gateway
private|private
private-tailscale|private-gateway
idle|unrelated';;
"exec arcade-tailscale") echo '{"BackendState":"Running","Self":{"DNSName":"arcade-2.example.ts.net."},"TailscaleIPs":["100.64.1.2","::1"]}';;
"exec private-tailscale") echo '{"BackendState":"Running","CurrentTailnet":{"MagicDNSEnabled":false},"Self":{"DNSName":"private.example.ts.net."},"TailscaleIPs":["100.64.1.3"]}';;
"exec adularia-tailscale") exit 1;;
"port arcade-gateway-infra") echo '31989/tcp -> 192.168.1.42:32989
31990/udp -> 0.0.0.0:31990';;
"port adularia-gateway-infra") echo '47989/tcp -> 0.0.0.0:47989';;
"port private-gateway-infra") exit 0;;
*) echo "$*" >"$HOME/unexpected"; exit 1;;
esac"#,
    );
    let result = info(&[]);
    assert!(result.contains("https://arcade-2.example.ts.net/play"));
    assert!(result.contains("4 servers") && result.contains("idle (stopped)"));
    assert!(
        result.contains("arcade-2.example.ts.net:31989") && result.contains("100.64.1.2:31989")
    );
    assert!(result.contains("192.168.1.42:32989") && result.contains("192.168.1.42:47989"));
    assert!(result.contains("100.64.1.3:47989") && !result.contains("private.example"));
    assert_eq!(result.matches("LAN ").count(), 2);
    assert!(result.contains("Tailscale unavailable") && !result.contains("31990"));
    let one = info(&["--id", "arcade"]);
    assert!(
        one.contains("1 server)")
            && one.contains("Web UI")
            && !one.contains("adularia")
            && !one.contains("private")
    );
    assert!(!info(&["--id=private"]).contains("Web UI"));
    assert!(!home.join("unexpected").exists());
}

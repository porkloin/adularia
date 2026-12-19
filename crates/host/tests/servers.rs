//! Real CLI and files, with no service starts, host changes or GPU.
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};

#[test]
fn manages_distinct_servers_and_preserves_data() {
    if nix::unistd::Uid::effective().is_root() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let stub = |name: &str, body: &str| {
        let path = home.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    stub(
        "systemctl",
        r#"
echo "$*" >> "$HOME/calls"
if [ "$2" = show ]; then
    shift 4
    for unit; do
        case "$unit" in reserved.service) echo loaded;; *) echo not-found;; esac
    done
fi
if [ "$2" = stop ] && [ -e "$HOME/fail" ]; then exit 1; fi
exit 0"#,
    );
    stub(
        "podman",
        r#"
case "$1" in
  ps) case "$2" in
      -a) echo occupied;;
      --no-trunc) printf 'alice|alice|ghcr.io/porkloin/adularia:latest|aaa\nbob|bob|ghcr.io/porkloin/adularia:edge|bbb\n';;
      *) echo alice;;
    esac;;
  pod) echo old-gateway;;
  run) printf 'name = "Moonshine"\nport = 47989\nport_https = 47984\nport = 48010\nport = 47998\nport = 47999\nport = 48000\nport = 47990\ncommand = [\n]\n';;
  unshare|exec)
    echo "$*" >>"$HOME/calls"
    case "$*" in
      *"tailscale serve status"*) if test -e "$HOME/serve"; then /bin/cat "$HOME/serve"; else echo '{}'; fi;;
      *"tailscale status"*) if test -f "$HOME/initial-dns"; then /bin/cat "$HOME/initial-dns"; /bin/rm "$HOME/initial-dns"; exit 0; fi; echo '{"Self":{"DNSName":"arcade.example.ts.net."}}';;
      *"gamer alice cat"*) /bin/cat "$HOME/config";;
      *"gamer alice sh"*) /bin/cat >"$HOME/config";;
    esac;;
  *) exit 2;;
esac"#,
    );
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_adularia-host"))
            .args(args)
            .env_clear()
            .env("HOME", home)
            .env("PATH", home)
            .env("ADULARIA_GPU", "mesa")
            .output()
            .unwrap()
    };
    let ok = |r: Output| {
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        String::from_utf8(r.stdout).unwrap()
    };
    for args in [
        &["application"][..],
        &["application", "add"],
        &["application", "remove", "steam"],
        &["application", "add", "steam", "extra"],
    ] {
        let err = run(args);
        assert!(!err.status.success());
        assert!(
            String::from_utf8_lossy(&err.stderr).contains("usage: adularia application add steam")
        );
    }
    let err = run(&["application", "add", "other", "--id", "alice"]);
    assert!(!err.status.success());
    assert!(String::from_utf8_lossy(&err.stderr).contains("unsupported application"));
    for cmd in ["steam", "shell"] {
        assert!(!run(&[cmd]).status.success());
        assert!(!run(&[cmd, "--id", "unknown"]).status.success());
        assert!(!run(&[cmd, "--id", "alice", "extra"]).status.success());
    }
    assert!(!run(&["application", "add", "steam"]).status.success());
    assert!(
        !run(&["application", "add", "steam", "--id", "unknown"])
            .status
            .success()
    );
    ok(run(&["application", "add", "steam", "--id=bob"]));
    ok(run(&["shell", "--id", "alice"]));
    let calls = fs::read_to_string(home.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 2);
    assert!(
        calls
            .lines()
            .all(|c| c.starts_with("exec --user gamer --workdir /home/gamer "))
    );
    assert!(calls.contains("bbb /usr/libexec/adularia/install-steam"));
    assert!(calls.contains("-i aaa /bin/bash"));
    let units = home.join(".config/containers/systemd");
    fs::create_dir_all(&units).unwrap();
    fs::write(
        units.join("other.pod"),
        "[Pod]\nPublishPort=192.168.1.1:31998-32000:47998-48000/udp\n",
    )
    .unwrap();
    for name in [
        "reserved",
        "occupied",
        "old",
        "../escape",
        "-flag",
        "home",
        "two words",
        "bad%u",
    ] {
        assert!(!run(&["add", name]).status.success(), "{name}");
    }
    ok(run(&["add", "alice"]));

    ok(run(&["tailscale"]));
    assert!(units.join("alice-tailscale.container").exists());
    assert!(!run(&["add", "alice"]).status.success());
    ok(run(&["add", "bob"]));
    assert!(!run(&["tailscale"]).status.success());
    assert!(!run(&["web", "off"]).status.success());
    assert!(!run(&["web", "--id", "off"]).status.success());
    assert!(
        !run(&["delete", "--id", "bob", "--id=alice"])
            .status
            .success()
    );
    let port = |name: &str| {
        let settings =
            fs::read_to_string(home.join(format!(".config/adularia/{name}.env"))).unwrap();
        settings
            .trim()
            .strip_prefix("ADULARIA_PORT=")
            .unwrap()
            .parse::<u16>()
            .unwrap()
    };
    let a = port("alice");
    assert_ne!(a, 31989);
    assert_ne!(a, port("bob"));
    let config = home.join("games/alice/home/.config/moonshine/config.toml");
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.contains("name = \"alice\"") && text.contains(&format!("port = {a}\n")));
    assert!(text.contains("adularia-session"));
    let gateway = fs::read_to_string(units.join("alice-gateway.pod")).unwrap();
    assert!(gateway.contains(&format!("PublishPort={a}:{a}/tcp")));
    assert!(gateway.contains(&format!("PublishPort={}-{}:", a + 9, a + 11)));
    let game = fs::read_to_string(units.join("alice.container")).unwrap();
    assert!(
        game.contains("games/alice/home:") && game.contains(&format!("ADULARIA_PAIR_PORT={a}"))
    );
    let generated = ok(run(&["add"]));
    let name = generated.split_whitespace().nth(1).unwrap();
    assert!(name.starts_with("adularia-") && name.len() == 15);
    let listing = ok(run(&["list"]));
    assert!(
        listing
            .lines()
            .any(|l| l.starts_with("alice ") && l.contains("running"))
    );
    assert!(
        listing
            .lines()
            .any(|l| l.starts_with("bob ") && l.contains("stopped"))
    );
    assert!(listing.contains(name));
    ok(run(&["add", "private", "--tailscale-only"]));
    assert!(
        !fs::read_to_string(units.join("private-gateway.pod"))
            .unwrap()
            .contains("PublishPort=")
    );
    assert!(
        fs::read_to_string(home.join(".config/adularia/private.env"))
            .unwrap()
            .contains("ADULARIA_CLIENTS=tailscale")
    );
    let sidecar = fs::read_to_string(units.join("private-tailscale.container")).unwrap();
    assert!(
        sidecar.contains("Pod=private-gateway.pod") && sidecar.contains("games/private/tailscale")
    );
    fs::write(home.join("calls"), "").unwrap();
    ok(run(&["restart", "--id", "private"]));
    let lifecycle = fs::read_to_string(home.join("calls")).unwrap();
    assert!(
        lifecycle.contains("stop private-pod.service private-gateway-pod.service"),
        "{lifecycle}"
    );
    assert!(
        lifecycle.contains("start private.service private-tailscale.service"),
        "{lifecycle}"
    );
    assert!(!run(&["stop", "other"]).status.success());
    for cmd in ["stop", "start", "restart"] {
        ok(run(&[cmd, "--id", "bob"]));
    }
    fs::write(
        home.join("config"),
        format!(
            "# my settings\n[ui]\nport = {}\nallowed_hosts = [\"localhost\"]\n[other]\nvalue = 9\n",
            a + 1
        ),
    )
    .unwrap();
    assert!(!run(&["web", "on", "--id=bob"]).status.success());
    ok(run(&["web", "off", "--id=bob"]));
    ok(run(&["tailscale", "--id=bob"]));
    assert!(!units.join("bob-web.container").exists());
    for other in [
        r#"{"TCP":{"443":{"HTTPS":true}}}"#,
        r#"{"AllowFunnel":{"arcade.example.ts.net:443":true}}"#,
    ] {
        fs::write(home.join("serve"), other).unwrap();
        let denied = run(&["web", "on", "--id=bob"]);
        let err = String::from_utf8_lossy(&denied.stderr);
        assert!(
            !denied.status.success() && (err.contains("443 is in use") || err.contains("Funnel"))
        );
        assert!(!units.join("bob-web.container").exists());
    }
    fs::remove_file(home.join("serve")).unwrap();
    fs::write(
        home.join("initial-dns"),
        r#"{"Self":{"DNSName":"alice-gateway.example.ts.net."}}"#,
    )
    .unwrap();
    let urls = ok(run(&["tailscale", "--id=alice"]));
    assert!(urls.contains("https://arcade.example.ts.net/play"));
    let relay = fs::read_to_string(units.join("alice-web.container")).unwrap();
    assert!(
        relay.contains("Pod=alice-gateway.pod")
            && relay.contains("/adularia/alice.env")
            && relay.contains("WantedBy=alice.service")
    );
    let web_config = fs::read_to_string(home.join("config")).unwrap();
    assert!(
        !web_config.contains("alice-gateway")
            && web_config.contains("# my settings")
            && web_config.contains("localhost")
            && web_config.contains("value = 9")
            && web_config.contains("10.233.253.1/32")
    );
    let policy = || fs::read_to_string(home.join(".config/adularia/alice.env")).unwrap();
    assert!(policy().contains(&format!("ADULARIA_WEB_PORT={}", a + 1)));
    ok(run(&["web", "on", "--id=alice"]));
    assert_eq!(web_config, fs::read_to_string(home.join("config")).unwrap());
    fs::write(home.join("serve"),r#"{"Web":{"arcade.example.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:47990"}}}}}"#).unwrap();
    ok(run(&["web", "off", "--id", "alice"]));
    assert!(
        fs::read_to_string(home.join("calls"))
            .unwrap()
            .contains("alice-tailscale tailscale serve --https=443 off")
    );
    fs::remove_file(home.join("serve")).unwrap();

    assert!(!policy().contains("ADULARIA_WEB_PORT="));

    fs::write(home.join("calls"), "").unwrap();
    ok(run(&["tailscale", "--id=alice"]));
    assert!(
        !fs::read_to_string(home.join("calls"))
            .unwrap()
            .contains("tailscale serve")
    );
    ok(run(&["web", "on", "--id=alice"]));
    let calls = fs::read_to_string(home.join("calls")).unwrap();
    assert!(
        calls.contains("alice-tailscale tailscale serve --bg --https=443 http://127.0.0.1:47990")
    );

    for target in ["bob", "reserved", "adularia", "../unsafe", "occupied"] {
        assert!(!run(&["rename", target, "--id=alice"]).status.success());
    }
    assert!(!run(&["rename", "alice", "arcade"]).status.success());
    fs::create_dir_all(home.join("games/.imports/alice/library")).unwrap();
    fs::create_dir(units.join("alice.container.d")).unwrap();
    fs::write(
        units.join("alice.container.d/library.conf"),
        "[Container]\nVolume=%h/games/.imports/alice/library:/libraries/main:Z\n",
    )
    .unwrap();
    fs::write(home.join("fail"), "").unwrap();
    assert!(!run(&["rename", "game", "--id=alice"]).status.success());
    assert!(config.exists());
    fs::remove_file(home.join("fail")).unwrap();
    let message = ok(run(&["rename", "game", "--id=alice"]));
    assert!(message.contains("adularia web on --id game"));
    assert!(home.join("games/.imports/game/library").is_dir());
    assert!(!config.exists());
    assert!(
        home.join("games/game/home/.config/moonshine/config.toml")
            .exists()
    );
    for suffix in [
        ".pod",
        "-gateway.pod",
        ".container",
        "-tailscale.container",
        "-web.container",
        ".container.d/library.conf",
    ] {
        let unit = fs::read_to_string(units.join(format!("game{suffix}"))).unwrap();
        assert!(!unit.contains("alice"), "{unit}");
        assert!(unit.contains("game"), "{unit}");
    }
    assert!(ok(run(&["list"])).contains("game"));
    ok(run(&["rename", "alice", "--id", "game"]));
    assert_eq!(fs::read_to_string(&config).unwrap(), text);

    fs::write(units.join("alice.container.d/library.conf"), "custom").unwrap();
    fs::write(home.join("fail"), "").unwrap();
    assert!(!run(&["remove", "alice"]).status.success());
    assert!(units.join("alice.container").exists());
    fs::remove_file(home.join("fail")).unwrap();
    ok(run(&["delete", "--id", "alice"]));
    assert!(!ok(run(&["list"])).contains("alice"));
    assert!(!units.join("alice-tailscale.container").exists());
    assert!(!units.join("alice.container.d").exists());
    assert_eq!(fs::read_to_string(config).unwrap(), text);
    assert!(units.join("bob.container").exists());

    assert!(!run(&["add", "alice"]).status.success());
}

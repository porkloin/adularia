//! Installed Quadlets are the inventory, including servers without live containers.
use adularia_common::run;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    path::{Path, PathBuf},
    process::Command,
};

const GAME: &str = include_str!("../../../quadlet/adularia.container");
const POD: &str = include_str!("../../../quadlet/adularia.pod");
const GATEWAY: &str = include_str!("../../../quadlet/adularia-gateway.pod");
const DEFAULT: u16 = 47989;
const OFFSETS: [i32; 7] = [-5, 0, 1, 9, 10, 11, 21];

pub(crate) fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("starting {:?}", cmd.get_program()))?;
    ensure!(
        out.status.success(),
        "{:?} failed: {}",
        cmd.get_program(),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?)
}

pub(crate) fn systemctl() -> Command {
    let mut cmd = Command::new("systemctl");
    cmd.arg("--user");
    cmd
}

fn valid(name: &str) -> bool {
    name.len() <= 48
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

fn random_name() -> Result<String> {
    let mut bytes = [0; 6];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let suffix: String = bytes
        .iter()
        .map(|b| char::from_digit((b % 36).into(), 36).unwrap())
        .collect();
    Ok(format!("adularia-{suffix}"))
}

pub(crate) fn property<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.trim().strip_prefix(key))
}

#[derive(Default)]
struct Inventory {
    servers: BTreeMap<String, PathBuf>,
    ports: BTreeSet<u16>,
    names: BTreeSet<String>,
}

impl Inventory {
    fn scan(&mut self, dir: &Path) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let file = entry.path();
            if entry.file_type()?.is_dir() {
                self.scan(&file)?;
                continue;
            }
            if !file.is_file() {
                continue;
            }
            let Some(name) = file.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            if !matches!(
                file.extension().and_then(|s| s.to_str()),
                Some("pod" | "container" | "conf")
            ) {
                continue;
            }
            self.names.insert(name.to_owned());
            let data =
                fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
            for key in ["ContainerName=", "PodName="] {
                if let Some(configured) = property(&data, key) {
                    self.names.insert(configured.to_owned());
                }
            }
            for line in data
                .lines()
                .filter_map(|l| l.trim().strip_prefix("PublishPort="))
            {
                if let Some(host) = line.rsplit(':').nth(1) {
                    let (lo, hi) = host.split_once('-').unwrap_or((host, host));
                    if let (Ok(a), Ok(b)) = (lo.parse::<u16>(), hi.parse::<u16>()) {
                        self.ports.extend(a..=b);
                    }
                }
            }
            if valid(name)
                && file.extension().is_some_and(|e| e == "container")
                && property(&data, "Image=").is_some_and(|i| {
                    i.split([':', '@']).next() == Some("ghcr.io/porkloin/adularia")
                })
                && property(&data, "Pod=") == Some(&format!("{name}.pod"))
                && property(&data, "ContainerName=").is_some_and(|v| v == name || v == "%N")
            {
                ensure!(
                    self.servers.insert(name.into(), dir.into()).is_none(),
                    "duplicate game Quadlet for {name}"
                );
            }
        }
        Ok(())
    }

    fn port(&self) -> Result<u16> {
        (31989..47989u16)
            .step_by(100)
            .find(|&base| {
                OFFSETS.iter().all(|&offset| {
                    let p = base.checked_add_signed(offset as i16).unwrap();
                    !self.ports.contains(&p)
                        && TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, p)).is_ok()
                        && UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, p)).is_ok()
                })
            })
            .context("no free Moonshine port group")
    }
}

fn port_map(mut text: String, port: u16) -> String {
    for offset in OFFSETS {
        let from = (i32::from(DEFAULT) + offset).to_string();
        text = text.replace(&from, &(i32::from(port) + offset).to_string());
    }
    text
}

fn moonshine(defaults: &str, name: &str, port: u16) -> Result<String> {
    let mut config = String::new();
    let mut found = BTreeSet::new();
    for line in defaults.lines() {
        let line = if line.starts_with("name = ") && config.is_empty() {
            format!("name = \"{name}\"")
        } else if let Some((key, value)) = line.split_once(" = ")
            && matches!(key, "port" | "port_https")
        {
            let offset = i32::from(value.parse::<u16>()?) - i32::from(DEFAULT);
            ensure!(
                OFFSETS.contains(&offset),
                "unexpected Moonshine port {value}"
            );
            found.insert(offset);
            format!("{key} = {}", i32::from(port) + offset)
        } else if line == "command = [" {
            "command = [\n    \"/usr/bin/adularia-session\",".to_string()
        } else {
            line.to_string()
        };
        config.push_str(&line);
        config.push('\n');
    }
    ensure!(
        config.starts_with(&format!("name = \"{name}\"")) && found.len() == OFFSETS.len(),
        "unexpected Moonshine defaults in the image"
    );
    Ok(config)
}

fn templates(name: &str, port: u16) -> Result<[String; 3]> {
    let game = String::from_utf8(crate::gpu::configure(GAME.as_bytes().to_vec())?)?
        .replace(
            "ContainerName=adularia",
            &format!("ContainerName={name}\nEnvironment=ADULARIA_PAIR_PORT={port}"),
        )
        .replace("Pod=adularia.pod", &format!("Pod={name}.pod"))
        .replace("%h/games/", &format!("%h/games/{name}/"));
    let pod = POD
        .replace(
            "adularia-gateway-pod.service",
            &format!("{name}-gateway-pod.service"),
        )
        .replace("PodName=adularia", &format!("PodName={name}"))
        .replace("/adularia.env", &format!("/{name}.env"))
        .replace(" gateway adularia", &format!(" gateway {name}"));
    let gateway = port_map(GATEWAY.into(), port).replace("adularia", name);
    Ok([game, pod, gateway])
}

fn fresh(path: &Path, data: &str) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(data.as_bytes())?;
    file.persist_noclobber(path)
        .with_context(|| format!("installing {}", path.display()))?;
    Ok(())
}

fn tailscale(units: &Path, name: &str) -> Result<()> {
    let service = format!("{name}-tailscale");
    let file = units.join(format!("{service}.container"));
    let state = if name == "adularia" {
        "games/tailscale".to_string()
    } else {
        format!("games/{name}/tailscale")
    };
    let unit = include_str!("../../../quadlet/adularia-tailscale.container")
        .replace(
            "Pod=adularia-gateway.pod",
            &format!("Pod={name}-gateway.pod"),
        )
        .replace("TS_HOSTNAME=adularia", &format!("TS_HOSTNAME={name}"))
        .replace("games/tailscale", &state);
    if file.try_exists()? {
        ensure!(
            fs::read_to_string(&file)? == unit,
            "review existing {}",
            file.display()
        );
    } else {
        fresh(&file, &unit)?;
    }
    run(systemctl().arg("daemon-reload"))?;
    run(systemctl().args(["start", &format!("{service}.service")]))?;
    run(Command::new("podman").args(["exec", "-it", &service, "tailscale", "login"]))?;
    run(Command::new("podman").args(["exec", &service, "tailscale", "ip", "-4"]))?;
    if units.ends_with(".config/containers/systemd") {
        crate::web::after_login(units, name);
    }
    Ok(())
}

mod rename;

fn available(home: &Path, units: &Path, inv: &Inventory, name: &str) -> Result<()> {
    ensure!(valid(name), "invalid server name");
    let imports = home.join("games/.imports").join(name);
    ensure!(
        !imports.try_exists()? && !imports.is_symlink(),
        "existing game import for {name}"
    );
    ensure!(
        !matches!(
            name,
            "adularia"
                | "home"
                | "state"
                | "machine-id"
                | "tailscale"
                | "compatdata"
                | "shadercache"
        ),
        "reserved server name {name}"
    );
    let data = home.join("games").join(name);
    let settings = home.join(".config/adularia").join(format!("{name}.env"));
    ensure!(
        !data.try_exists()?
            && !data.is_symlink()
            && !settings.try_exists()?
            && !settings.is_symlink(),
        "{name} already has data or settings. Choose a different name"
    );
    let mut taken = inv.names.clone();
    for args in [
        &["ps", "-a", "--format", "{{.Names}}"][..],
        &["pod", "ps", "--format", "{{.Name}}"],
    ] {
        taken.extend(
            output(Command::new("podman").args(args))?
                .lines()
                .map(str::to_owned),
        );
    }
    let names = [
        "",
        "-pod",
        "-gateway",
        "-gateway-pod",
        "-infra",
        "-gateway-infra",
        "-tailscale",
        "-web",
    ]
    .map(|suffix| format!("{name}{suffix}"));
    for candidate in &names {
        ensure!(
            !taken.contains(candidate)
                && ["container.d", "pod.d", "container", "pod"]
                    .iter()
                    .all(|ext| {
                        let path = units.join(format!("{candidate}.{ext}"));
                        !path.exists() && !path.is_symlink()
                    }),
            "{candidate} already exists"
        );
    }
    let state = output(
        systemctl()
            .args(["show", "--property=LoadState", "--value"])
            .args(names.iter().map(|n| format!("{n}.service"))),
    )?;
    ensure!(
        state
            .split_whitespace()
            .eq(names.iter().map(|_| "not-found")),
        "a systemd unit for {name} already exists"
    );
    Ok(())
}

fn add(home: &Path, units: &Path, inv: &Inventory, name: &str, private: bool) -> Result<()> {
    available(home, units, inv, name)?;
    let data = home.join("games").join(name);
    let settings = home.join(".config/adularia").join(format!("{name}.env"));
    let port = if private { DEFAULT } else { inv.port()? };
    let [game, pod, mut gateway] = templates(name, port)?;
    let game = crate::update::template(&home.join(".config"), game)?;
    let mut policy = format!("ADULARIA_PORT={port}\n");
    if private {
        gateway = gateway
            .lines()
            .filter(|l| !l.starts_with("PublishPort="))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        policy.push_str("ADULARIA_CLIENTS=tailscale\n");
    }
    // Moonshine writes the version's defaults before probing the (deliberately absent) GPU.
    let defaults = output(Command::new("podman").args([
        "run",
        "--rm",
        "--network=none",
        "--cap-drop=all",
        "--security-opt=no-new-privileges",
        "--read-only",
        "--user=gamer",
        "--entrypoint=/bin/sh",
        property(&game, "Image=").context("missing image")?,
        "-c",
        "moonshine /tmp/config.toml healthcheck >/dev/null 2>&1; cat /tmp/config.toml",
    ]))?;
    let config = moonshine(&defaults, name, port)?;
    fs::create_dir_all(home.join("games"))?;
    let staging = tempfile::tempdir_in(home.join("games"))?;
    let nested = staging.path().join("home/.config/moonshine");
    fs::create_dir_all(&nested)?;
    fs::write(nested.join("config.toml"), config)?;
    run(Command::new("podman")
        .args(["unshare", "chown", "-R", "1001:1001"])
        .arg(staging.path().join("home")))?;
    fs::create_dir_all(settings.parent().unwrap())?;
    fs::create_dir(&data)?;
    // Move the user-owned parent. Only the mapped gamer can move home itself.
    fs::rename(staging.path(), &data).context("installing game data")?;
    fresh(&settings, &policy)?;
    fresh(&units.join(format!("{name}-gateway.pod")), &gateway)?;
    fresh(&units.join(format!("{name}.pod")), &pod)?;
    fresh(&units.join(format!("{name}.container")), &game)?;
    println!("Installed {name} on port {port}.");
    run(systemctl().arg("daemon-reload"))?;
    run(systemctl().args(["start", &format!("{name}.service")]))
        .with_context(|| format!("installed {name}. Retry with adularia start {name}"))?;
    if private {
        tailscale(units, name)
            .with_context(|| format!("retry with adularia tailscale --id {name}"))?;
    }
    Ok(())
}

fn remove(home: &Path, units: &Path, name: &str) -> Result<()> {
    let mut files = vec![
        units.join(format!("{name}.container")),
        units.join(format!("{name}.pod")),
        units.join(format!("{name}-gateway.pod")),
    ];
    ensure!(
        files.iter().all(|f| f.is_file()),
        "missing base Quadlets for {name}"
    );
    for suffix in ["tailscale", "web"] {
        let path = units.join(format!("{name}-{suffix}.container"));
        if path.try_exists()? {
            ensure!(
                property(&fs::read_to_string(&path)?, "Pod=")
                    == Some(&format!("{name}-gateway.pod")),
                "unrelated sidecar {}",
                path.display()
            );
            files.push(path);
        }
    }
    for path in files.clone() {
        let dir = path.with_extension(format!("{}.d", path.extension().unwrap().to_string_lossy()));
        if dir.exists() {
            files.push(dir);
        }
    }
    let root = home.join(".config/adularia/removed");
    fs::create_dir_all(&root)?;
    let archive = tempfile::Builder::new()
        .prefix(&format!("{name}-"))
        .tempdir_in(root)?;
    run(systemctl().args([
        "stop",
        &format!("{name}-pod.service"),
        &format!("{name}-gateway-pod.service"),
    ]))?;
    crate::cap::clear_temporary(name)?;
    let dest = archive.keep();
    println!(
        "Saving Quadlets in {}. Game data and settings stay in place.",
        dest.display()
    );
    for (index, file) in files.iter().enumerate() {
        if let Err(err) = fs::rename(file, dest.join(file.file_name().unwrap())) {
            for moved in &files[..index] {
                fs::rename(dest.join(moved.file_name().unwrap()), moved)
                    .context("archive incomplete. Check the backup directory")?;
            }
            return Err(err).context("could not archive server. Its Quadlets were restored");
        }
    }
    run(systemctl().arg("daemon-reload"))
}

impl Inventory {
    fn filter(&mut self, args: &[OsString]) -> Result<()> {
        match args {
            [] => Ok(()),
            [name] => {
                let name = name.to_str().context("invalid server name")?;
                self.servers.retain(|n, _| n == name);
                ensure!(!self.servers.is_empty(), "unknown server {name}");
                Ok(())
            }
            _ => bail!("specify one --id NAME"),
        }
    }
    fn single(&self) -> Result<&str> {
        ensure!(
            !self.servers.is_empty(),
            "no installed servers. Run adularia add NAME"
        );
        ensure!(
            self.servers.len() == 1,
            "multiple servers installed. Specify --id NAME"
        );
        Ok(self.servers.keys().next().unwrap())
    }
}

pub fn versions(args: &[OsString]) -> Result<()> {
    let units = PathBuf::from(env::var_os("HOME").context("missing HOME")?)
        .join(".config/containers/systemd");
    let mut inv = Inventory::default();
    if units.try_exists()? {
        inv.scan(&units)?;
    }
    inv.filter(args)?;
    if inv.servers.is_empty() {
        return Ok(());
    }
    let running = output(Command::new("podman").args(["ps", "--format", "{{.Names}}"]))?;
    for (name, dir) in inv.servers {
        crate::update::version(&dir, &name, running.lines().any(|n| n == name))?;
    }
    Ok(())
}

pub fn dispatch(cmd: &str, args: &[OsString]) -> Result<()> {
    let home = PathBuf::from(env::var_os("HOME").context("missing HOME")?);
    let units = home.join(".config/containers/systemd");
    if cmd == "info" {
        let mut inv = Inventory::default();
        if units.try_exists()? {
            inv.scan(&units)?;
        }
        inv.filter(args)?;
        return crate::info::show(&inv.servers);
    }
    fs::create_dir_all(&units)?;
    let lock = fs::File::open(&units)?;
    if cmd != "list" {
        // Serialize name and port reservations, but allow listing during a Steam or VPN startup.
        lock.try_lock()
            .context("another server operation is in progress")?;
    }
    let mut inv = Inventory::default();
    if cmd != "update-cli" {
        inv.scan(&units)?;
    }
    if matches!(cmd, "tag" | "update" | "update-container" | "update-cli") {
        return crate::update::run_update(cmd, args, &inv.servers);
    }
    if cmd == "cap" {
        let (name, options) = args.split_last().context("specify --id NAME")?;
        let name = name.to_str().context("invalid name")?;
        ensure!(
            inv.servers.get(name) == Some(&units),
            "unknown or externally managed server {name}"
        );
        return crate::cap::apply(&units, name, options);
    }
    if cmd == "rename" {
        let [new, old] = args else {
            bail!("usage: adularia rename NEW_NAME --id NAME")
        };
        let old = old.to_str().context("invalid name")?;
        let new = new.to_str().context("invalid name")?;
        ensure!(
            valid(old) && old != "adularia" && inv.servers.get(old) == Some(&units),
            "unknown or externally managed server {old}"
        );
        available(&home, &units, &inv, new)?;
        return rename::server(&home, &units, old, new);
    }
    if cmd == "web" {
        let (mode, rest) = args
            .split_first()
            .context("usage: adularia web on|off [--id NAME]")?;
        let enabled = match mode.to_str() {
            Some("on") => true,
            Some("off") => false,
            _ => bail!("expected on or off"),
        };
        let name = match rest {
            [] => inv.single()?,
            [id] => id.to_str().context("invalid name")?,
            _ => bail!("usage: adularia web on|off [--id NAME]"),
        };
        ensure!(
            inv.servers.get(name) == Some(&units),
            "unknown or externally managed server {name}"
        );
        return crate::web::configure(&units, name, Some(enabled));
    }
    if cmd == "list" {
        inv.filter(args)?;
        let running = output(Command::new("podman").args(["ps", "--format", "{{.Names}}"]))?;
        println!("{:<24} {:<10} TAG     PORT", "NAME", "STATE");
        for (name, dir) in inv.servers {
            let state = if running.lines().any(|s| s == name) {
                "running"
            } else {
                "stopped"
            };
            let unit = fs::read_to_string(dir.join(format!("{name}.container")))?;
            let port = property(&unit, "Environment=ADULARIA_PAIR_PORT=").unwrap_or("47989");
            let tag = crate::update::installed(&dir, &name).unwrap_or("custom");
            println!("{name:<24} {state:<10} {tag:<7} {port}");
        }
        return Ok(());
    }
    let private = cmd == "add" && args.iter().any(|s| s == "--tailscale-only");
    let filtered: Vec<_> = args
        .iter()
        .filter(|s| !private || *s != "--tailscale-only")
        .collect();
    let name = match filtered.as_slice() {
        [] if cmd == "tailscale" => inv.single()?.to_owned(),
        [] if cmd == "add" => random_name()?,
        [arg] => arg.to_str().context("invalid name")?.to_string(),
        _ => bail!("usage: adularia add [NAME] | list | start|stop|restart|delete --id NAME"),
    };
    ensure!(
        valid(&name),
        "use a name beginning with a letter and up to 48 letters, digits, underscores or hyphens"
    );
    if cmd == "add" {
        return add(&home, &units, &inv, &name, private);
    }
    let dir = inv
        .servers
        .get(&name)
        .with_context(|| format!("unknown server {name}. Run adularia list"))?;
    ensure!(
        dir.join(format!("{name}.pod")).is_file()
            && dir.join(format!("{name}-gateway.pod")).is_file(),
        "missing pods for {name}"
    );
    match cmd {
        "tailscale" => tailscale(dir, &name),
        "remove" => {
            ensure!(
                dir == &units,
                "remove externally managed Quadlets through their installer"
            );
            remove(&home, dir, &name)
        }
        "stop" => stop(&name),
        "start" | "restart" => start(dir, &name, cmd == "restart"),
        _ => bail!("unexpected command"),
    }
}

fn stop(name: &str) -> Result<()> {
    run(systemctl().args([
        "stop",
        &format!("{name}-pod.service"),
        &format!("{name}-gateway-pod.service"),
    ]))
}

// Restarting a game member alone can tear down its bound pod mid-start.
pub(crate) fn start(units: &Path, name: &str, restart: bool) -> Result<()> {
    if restart {
        stop(name)?;
    }
    let mut command = systemctl();
    command.args(["start", &format!("{name}.service")]);
    if units.join(format!("{name}-tailscale.container")).is_file() {
        command.arg(format!("{name}-tailscale.service"));
    }
    run(&mut command)
}

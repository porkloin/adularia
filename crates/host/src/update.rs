//! Resolve one release without moving a local tag used by unselected servers.
use crate::servers::{output, systemctl};
use adularia_common::run;
use adularia_helper::{
    CLI,
    install::{self, REPO},
    setup, updates,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const PIN: &str = "90-adularia-image.conf";
const HEADER: &str = "# Managed by adularia update-container\n[Container]\nImage=";

fn tag(value: &str) -> Result<&'static str> {
    match value {
        "latest" => Ok("latest"),
        "edge" => Ok("edge"),
        _ => bail!("expected latest or edge"),
    }
}

pub fn default_tag(config: &Path) -> Result<&'static str> {
    match fs::read_to_string(config.join("adularia/image-tag")) {
        Ok(value) => tag(value.trim()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("latest"),
        Err(e) => Err(e.into()),
    }
}

pub fn template(config: &Path, unit: String) -> Result<String> {
    if default_tag(config)? == "edge" {
        let image = release("edge")?;
        Ok(unit.replace(
            &format!("Image={REPO}:latest"),
            &format!("Image={image}\n# Tag=edge"),
        ))
    } else {
        Ok(unit)
    }
}

pub fn version(dir: &Path, name: &str, running: bool) -> Result<()> {
    let target = Target::read(dir, name.to_owned())?;
    let channel = target.channel(dir)?;
    let unit = fs::read_to_string(dir.join(format!("{name}.container")))?;
    let image = target
        .old
        .as_deref()
        .unwrap_or(&unit)
        .lines()
        .find_map(|l| l.trim().strip_prefix("Image="))
        .context("missing image")?;
    let digest = if let Some((_, digest)) = image.split_once('@') {
        digest.to_owned()
    } else {
        let result = Command::new("podman")
            .args(["image", "inspect", "--format", "{{.Digest}}", image])
            .output()?;
        if result.status.success() {
            String::from_utf8(result.stdout)?.trim().to_owned()
        } else {
            "unresolved locally".to_owned()
        }
    };
    let live = if running {
        output(Command::new("podman").args([
            "container",
            "inspect",
            "--format",
            "{{.ImageDigest}}",
            name,
        ]))?
    } else {
        "stopped".to_owned()
    };
    println!("{name} (updates: {channel})");
    if !image.contains('@') {
        println!("  reference {image}");
    }
    println!("  image     {digest}\n  container {}", live.trim());
    Ok(())
}

pub fn installed(dir: &Path, name: &str) -> Result<&'static str> {
    let target = Target::read(dir, name.to_owned())?;
    target.channel(dir)
}

fn release(channel: &str) -> Result<String> {
    let raw = output(Command::new("skopeo").args([
        "inspect",
        "--no-tags",
        "--format",
        "{{.Digest}}",
        &format!("docker://{REPO}:{channel}"),
    ]))
    .context("install skopeo and check access to the Adularia registry")?;
    let hash = raw
        .trim()
        .strip_prefix("sha256:")
        .context("missing release digest")?;
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid release digest"
    );
    let image = format!("{REPO}@sha256:{hash}");

    // Require the embedded key even when a user policy would accept unsigned pulls.
    let tmp = tempfile::tempdir()?;
    let key = tmp.path().join("cosign.pub");
    fs::write(&key, install::PUB)?;
    let policy = tmp.path().join("policy.json");
    fs::write(
        &policy,
        serde_json::to_vec(&serde_json::json!({
            "default":[{"type":"reject"}],
            "transports":{"docker":{(REPO):[{"type":"sigstoreSigned","keyPath":key,"signedIdentity":{"type":"matchRepository"}}]}}
        }))?,
    )?;
    println!("Fetching signed {channel} release {image}");
    run(Command::new("podman")
        .args(["pull", "--quiet", "--policy=always", "--signature-policy"])
        .arg(policy)
        .arg(&image))
    .context("failed to pull a signed Adularia release")?;
    if channel == "edge" {
        let runtime = output(Command::new("podman").args([
            "image",
            "inspect",
            "--format",
            r#"{{index .Labels "io.github.porkloin.adularia.runtime"}}"#,
            &image,
        ]))?;
        ensure!(
            runtime.trim() == "v2",
            "edge predates the v2 runtime. Wait for a compatible edge build"
        );
    }
    Ok(image)
}

/// A tool of the release image that only reads. Nothing in it can reach the host.
fn tool(image: &str, entrypoint: &str) -> Command {
    let mut command = Command::new("podman");
    command.args([
        "run",
        "--rm",
        "--pull=never",
        "--network=none",
        "--read-only",
        "--cap-drop=all",
        "--security-opt=no-new-privileges",
        &format!("--entrypoint={entrypoint}"),
        image,
    ]);
    command
}

/// Replace the user's own CLI. Returns false if it is the same.
pub fn install_cli(data: &[u8]) -> Result<bool> {
    let path = Path::new(&env::var_os("HOME").context("missing HOME")?).join(CLI);
    if fs::read(&path).is_ok_and(|old| old == data) {
        return Ok(false);
    }
    install::write(path.to_str().context("invalid home folder")?, data, 0o755)?;
    Ok(true)
}

/// Update what root runs, if this release changed it: through the update service, else with sudo.
fn update_host(image: &str, dir: &Path, revision: u32) -> Result<()> {
    let helper = dir.join("adularia-host-setup");
    // Absent from local builds.
    let signature = tool(image, "/usr/bin/cat")
        .arg("/usr/share/adularia-host-setup.sig")
        .stderr(Stdio::null())
        .output()?;
    if signature.status.success() {
        let signature = String::from_utf8(signature.stdout)?;
        match updates::send(revision, &signature, &fs::read(&helper)?) {
            Ok(()) => {
                println!("Updated the host setup");
                return Ok(());
            }
            Err(err) => println!("The host setup needs sudo: {err:#}"),
        }
    } else {
        println!("The host setup needs sudo: this build is not signed for automatic updates");
    }
    run(Command::new("sudo").arg(helper).arg("install-cli"))
        .context("could not update the host setup. No server was updated")
}

fn update_cli(image: &str) -> Result<()> {
    let cache = PathBuf::from(env::var_os("HOME").context("missing HOME")?).join(".cache");
    fs::create_dir_all(&cache)?;
    let tmp = tempfile::tempdir_in(cache)?;
    let archive = tmp.path().join("host.tar.gz");
    run(tool(image, "adularia-host-bundle").stdout(Stdio::from(fs::File::create(&archive)?)))
        .context("host bundle export failed")?;
    run(Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(tmp.path())
        .arg("adularia/host"))?;
    let dir = tmp.path().join("adularia/host");
    let cli = fs::read(dir.join("adularia-host"))?;
    ensure!(cli.starts_with(b"\x7fELF"), "invalid CLI in host bundle");
    // Releases before 0.5.0 have no revision. Going back to one leaves the newer host setup alone.
    let revision = updates::number(&fs::read_to_string(dir.join("revision")).unwrap_or_default());
    if revision > updates::installed() {
        update_host(image, &dir, revision)?;
    }
    if Path::new(install::BIN).is_file() {
        setup::ready()?;
    }
    println!(
        "{}",
        if install_cli(&cli)? {
            "Updated CLI"
        } else {
            "CLI already current"
        }
    );
    Ok(())
}

struct Target {
    name: String,
    pin: PathBuf,
    old: Option<String>,
}

impl Target {
    fn read(dir: &Path, name: String) -> Result<Self> {
        let overrides = dir.join(format!("{name}.container.d"));
        let pin = overrides.join(PIN);
        let mut old = None;
        if overrides.try_exists()? {
            for entry in fs::read_dir(&overrides)? {
                let file = entry?.path();
                if file.extension().is_none_or(|e| e != "conf") {
                    continue;
                }
                let text = fs::read_to_string(&file)?;
                if file == pin {
                    ensure!(
                        !file.is_symlink()
                            && text.starts_with(&format!("{HEADER}{REPO}@sha256:"))
                            && (text.lines().count() == 3
                                || (text.lines().count() == 4
                                    && matches!(
                                        text.lines().nth(3),
                                        Some("# Tag=edge" | "# Tag=latest")
                                    ))),
                        "review {}",
                        file.display()
                    );
                    old = Some(text);
                } else {
                    ensure!(
                        !text
                            .lines()
                            .any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == "Image")),
                        "custom image override in {}",
                        file.display()
                    );
                }
            }
        }
        Ok(Self { name, pin, old })
    }

    /// Whether an AMD or Intel server predates /dev/adularia. NVIDIA servers do not use it.
    fn old_devices(&self, dir: &Path) -> Result<bool> {
        let mut text = fs::read_to_string(dir.join(format!("{}.container", self.name)))?;
        if let Ok(overrides) = fs::read_dir(dir.join(format!("{}.container.d", self.name))) {
            for file in overrides.flatten() {
                text += &fs::read_to_string(file.path())?;
            }
        }
        Ok(text.contains("AddDevice=/dev/dri") && !text.contains("Volume=/dev/adularia:/dev"))
    }

    fn channel(&self, dir: &Path) -> Result<&'static str> {
        if let Some(old) = &self.old {
            return tag(old
                .lines()
                .nth(3)
                .and_then(|l| l.strip_prefix("# Tag="))
                .unwrap_or("latest"));
        }
        let unit = fs::read_to_string(dir.join(format!("{}.container", self.name)))?;
        Ok(
            if unit
                .lines()
                .any(|l| l == "# Tag=edge" || l == format!("Image={REPO}:edge"))
            {
                "edge"
            } else {
                "latest"
            },
        )
    }

    fn write(&self, data: &str) -> Result<()> {
        install::write(
            self.pin.to_str().context("invalid unit path")?,
            data.as_bytes(),
            0o644,
        )
    }

    fn activate(&self, units: &Path, relay: bool, channel: &str, image: &str) -> Result<()> {
        let service = format!("{}.service", self.name);
        let pin = format!("{HEADER}{image}\n# Tag={channel}\n");
        let changed = self.old.as_ref() != Some(&pin);
        let active =
            output(systemctl().args(["show", "--property=ActiveState", "--value", &service]))?;
        let digest = image.split_once('@').context("missing image digest")?.1;
        let current = || -> Result<String> {
            Ok(output(Command::new("podman").args([
                "container",
                "inspect",
                "--format",
                "{{.ImageDigest}}",
                &self.name,
            ]))?
            .trim()
            .to_owned())
        };
        let previous = match active.trim() {
            "active" => Some(current()?),
            "inactive" | "failed" => None,
            _ => bail!("{service} is in transition. Retry after startup or shutdown"),
        };
        let restart = previous.as_deref().is_some_and(|d| d != digest);
        let cycle = |recover: bool| -> Result<()> {
            if relay {
                run(systemctl().args([if recover { "restart" } else { "try-restart" }, &service]))
            } else {
                crate::servers::start(units, &self.name, true)
            }
        };
        if changed {
            self.write(&pin)?;
        }
        let apply = || -> Result<()> {
            if changed {
                run(systemctl().arg("daemon-reload"))?;
            }
            if restart {
                cycle(false)?;
                ensure!(
                    current()? == digest,
                    "{service} did not start on the selected digest"
                );
            }
            Ok(())
        };
        if let Err(err) = apply() {
            if changed {
                if let Some(old) = &self.old {
                    self.write(old)?;
                } else {
                    fs::remove_file(&self.pin)?;
                }
                run(systemctl().arg("daemon-reload"))?;
            }
            if let Some(old) = previous.filter(|d| d != digest) {
                let recover = || -> Result<()> {
                    cycle(true)?;
                    if current().as_deref().ok() != Some(old.as_str()) {
                        run(systemctl().args(["stop", &service]))?;
                        bail!("could not verify original digest {old}. Stopped {service}");
                    }
                    Ok(())
                };
                recover().with_context(|| {
                    format!("update failed ({err:#}) and could not restore {service}")
                })?;
            }
            return Err(err).with_context(|| format!("failed to update {service}"));
        }
        let result = if restart {
            "restarted"
        } else if changed {
            "pinned"
        } else {
            "already current"
        };
        println!("{}: {result}", self.name);
        Ok(())
    }
}

/// Change a unit file in place. Leaves links alone.
fn rewrite(unit: &Path, change: impl Fn(&str) -> String) -> Result<bool> {
    if unit.is_symlink() || !unit.is_file() {
        return Ok(false);
    }
    let text = fs::read_to_string(unit)?;
    let new = change(&text);
    if new == text {
        return Ok(false);
    }
    install::write(
        unit.to_str().context("invalid unit path")?,
        new.as_bytes(),
        fs::metadata(unit)?.permissions().mode() & 0o777,
    )?;
    Ok(true)
}

/// Servers from 0.2.0 and earlier run the host tool from its old path.
fn repath(pod: &Path) -> Result<bool> {
    rewrite(pod, |text| text.replace(install::OLD_BIN, install::BIN))
}

/// Servers from 0.2.0 have no /dev/pts, so adularia shell fails in a terminal.
fn terminals(unit: &Path) -> Result<bool> {
    const DEV: &str = "\nVolume=/dev/adularia:/dev:ro\n";
    rewrite(unit, |text| {
        if text.contains("destination=/dev/pts") {
            return text.into();
        }
        text.replace(
            DEV,
            &format!("{DEV}Mount=type=devpts,destination=/dev/pts\n"),
        )
    })
}

pub fn run_update(cmd: &str, args: &[OsString], servers: &BTreeMap<String, PathBuf>) -> Result<()> {
    let (requested, args) = if cmd == "tag" {
        let (value, rest) = args
            .split_first()
            .context("usage: adularia tag latest|edge [--id NAME]")?;
        (Some(tag(value.to_str().context("invalid tag")?)?), rest)
    } else {
        (None, args)
    };
    let selected = match args {
        [flag] if cmd == "tag" && flag == "--global" => None,
        [] => None,
        [name] if matches!(cmd, "update-container" | "tag") => {
            let name = name.to_str().context("invalid name")?;
            ensure!(
                servers.contains_key(name),
                "unknown server {name}. Run adularia list"
            );
            Some(name)
        }
        _ => bail!(
            "usage: adularia tag latest|edge [--id NAME] | update [--id NAME] | update-cli | update-container [--id NAME]"
        ),
    };
    let mut targets = Vec::new();
    let mut moved = false;
    let config = PathBuf::from(env::var_os("HOME").context("missing HOME")?).join(".config");
    let units = config.join("containers/systemd");
    for (name, dir) in servers {
        if selected.is_some_and(|s| s != name) {
            continue;
        }
        ensure!(
            dir == &units,
            "update externally managed {name} through its installer"
        );
        moved |= Path::new(install::BIN).exists() && repath(&dir.join(format!("{name}.pod")))?;
        moved |= terminals(&dir.join(format!("{name}.container")))?;
        moved |= terminals(&dir.join(format!("{name}.container.d/devices.conf")))?;
        let game = Target::read(dir, name.clone())?;
        let channel = requested.unwrap_or(game.channel(dir)?);
        targets.push((game, channel, false));
        let relay = format!("{name}-web");
        let path = dir.join(format!("{relay}.container"));
        if path.try_exists()? {
            let text = fs::read_to_string(path)?;
            if text.lines().any(|l| l == format!("Pod={name}-gateway.pod"))
                && text.lines().any(|l| {
                    l.strip_prefix("Image=")
                        .is_some_and(|i| i.split([':', '@']).next() == Some(REPO))
                })
            {
                targets.push((Target::read(dir, relay)?, channel, true));
            }
        }
    }
    ensure!(
        cmd != "update-container" || !targets.is_empty(),
        "no installed servers. Run adularia list"
    );
    if moved {
        run(systemctl().arg("daemon-reload"))?;
    }
    let cli = matches!(cmd, "update" | "update-cli");
    let mut images = BTreeMap::new();
    for channel in targets
        .iter()
        .map(|(_, c, _)| *c)
        .chain(requested)
        .chain(cli.then_some("latest"))
    {
        if let std::collections::btree_map::Entry::Vacant(entry) = images.entry(channel) {
            entry.insert(release(channel)?);
        }
    }
    if cli {
        update_cli(&images["latest"])?;
    }
    for (target, channel, relay) in targets {
        target.activate(&units, relay, channel, &images[channel])?;
        if !relay && target.old_devices(&units)? {
            println!(
                "{}: native Steam Controllers need a device change. See https://github.com/porkloin/adularia/blob/main/host/README.md#existing-servers",
                target.name
            );
        }
    }
    if let Some(channel) = requested
        && selected.is_none()
    {
        install::write(
            config
                .join("adularia/image-tag")
                .to_str()
                .context("invalid config path")?,
            channel.as_bytes(),
            0o644,
        )?;
        println!("Default image tag: {channel}");
    }
    Ok(())
}

#[test]
fn old_servers_use_the_new_path() {
    let dir = tempfile::tempdir().unwrap();
    let pod = dir.path().join("demo.pod");
    fs::write(
        &pod,
        format!(
            "[Service]\nExecStartPost={} gateway demo\n",
            install::OLD_BIN
        ),
    )
    .unwrap();
    assert!(repath(&pod).unwrap());
    assert_eq!(
        fs::read_to_string(&pod).unwrap(),
        format!("[Service]\nExecStartPost={} gateway demo\n", install::BIN)
    );
    assert!(!repath(&pod).unwrap());
}

#[test]
fn older_servers_get_terminals() {
    let dir = tempfile::tempdir().unwrap();
    let unit = dir.path().join("demo.container");
    let new = include_str!("../../../quadlet/adularia.container");
    let old = new.replace("Mount=type=devpts,destination=/dev/pts\n", "");
    assert_ne!(old, new);
    fs::write(&unit, old).unwrap();
    assert!(terminals(&unit).unwrap());
    assert_eq!(fs::read_to_string(&unit).unwrap(), new);
    assert!(!terminals(&unit).unwrap());
    fs::write(&unit, "[Container]\nAddDevice=/dev/dri\n").unwrap();
    assert!(!terminals(&unit).unwrap());
}

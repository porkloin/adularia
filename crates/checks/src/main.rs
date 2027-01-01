// Development and test harness. Never copied into the production image.
mod isolation;
mod pairing;
use adularia_common::run;
use anyhow::{Context, Result, bail, ensure};
use std::{env, fs, path::Path, process::Command, thread::sleep, time::Duration};
use tempfile::TempDir;

fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().with_context(|| format!("{cmd:?}"))?;
    ensure!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}
fn podman(args: &[&str]) -> Command {
    let mut c = Command::new("podman");
    c.args(args);
    c
}

struct Pod {
    id: String,
    name: String,
    temp: Option<TempDir>,
    gateway: Option<String>,
}
impl Drop for Pod {
    fn drop(&mut self) {
        let _ = podman(&["pod", "rm", "-f", &self.id]).output();
        if let Some(gateway) = &self.gateway {
            let _ = podman(&["pod", "rm", "-f", gateway]).output();
            if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
                let _ = fs::remove_file(
                    Path::new(&dir)
                        .join(format!("adularia-dev-{}-resolv.conf", std::process::id())),
                );
            }
        }
        if let Some(dir) = &self.temp {
            let _ = podman(&["unshare", "rm", "-rf"])
                .arg(dir.path().join("home"))
                .status();
        }
    }
}
impl Pod {
    fn exec(&self, args: &[&str]) -> Command {
        let mut c = podman(&["exec", &self.name]);
        c.args(args);
        c
    }
    fn start(image: &str, mode: &str, http: u16) -> Result<Self> {
        let dev = mode == "dev";
        let isolated = mode == "isolation";
        let temp = if dev {
            None
        } else {
            Some(tempfile::tempdir_in("/tmp")?)
        };
        let root = temp.as_ref().map_or(Path::new("."), |t| t.path());
        let home = root.join(if dev { "dev-home" } else { "home" });
        let mid = root.join(if dev { "dev-machine-id" } else { "id" });
        run(podman(&[
            "unshare", "install", "-d", "-m", "0755", "-o", "1001", "-g", "1001",
        ])
        .arg(&home))?;
        if !mid.metadata().is_ok_and(|m| m.len() > 0) {
            let id = match env::var("ADULARIA_TEST_MACHINE_ID") {
                Ok(value) if !dev => value,
                _ => output(Command::new("systemd-id128").arg("new"))?,
            };
            fs::write(&mid, id)?;
        }
        let instance = format!("adularia-dev-{}", std::process::id());
        let create_pod = || {
            podman(&[
                "pod",
                "create",
                "--uidmap=0:1:65536",
                "--gidmap=0:1:65536",
                "--share=net,uts",
                "--shm-size=1g",
            ])
        };
        let mut create = create_pod();
        if isolated {
            create.arg("--network=none");
        } else {
            ensure!((1024..=65514).contains(&http), "invalid test port");
            let bind = if dev { "" } else { "127.0.0.1:" };
            create.arg("--network=pasta:--no-splice,-4");
            for (port, dest) in [
                (http - 5, "47984/tcp"),
                (http, "47989/tcp"),
                (http + 21, "48010/tcp"),
            ] {
                create.arg("-p").arg(format!("{bind}{port}:{dest}"));
            }
            create
                .arg("-p")
                .arg(format!("{bind}{}-{}:47998-48000/udp", http + 9, http + 11));
        }
        let mut game = create_pod();
        let id = if dev {
            output(game.args([
                "--network=none",
                "--infra-name",
                &format!("{instance}-infra"),
            ]))?
        } else {
            output(&mut create)?
        };
        let name = if dev {
            "adularia".into()
        } else {
            format!("adularia-check-{}", std::process::id())
        };
        let mut cmd = podman(&[
            "run",
            "--pod",
            &id,
            "--name",
            &name,
            "--read-only",
            "--systemd=always",
            "--pids-limit=-1",
            "--user=0",
            "--cap-add=SYS_PTRACE",
            "--security-opt",
            "label=type:container_userns_t",
            "--security-opt",
            "unmask=/proc/*",
        ]);
        let mut pod = Self {
            id,
            name,
            temp,
            gateway: None,
        };
        if dev {
            let gateway =
                output(create.args(["--infra-name", &format!("{instance}-gateway-infra")]))?;
            pod.gateway = Some(gateway.clone());
            run(&mut podman(&["pod", "start", &gateway, &pod.id]))?;
            let helper = env::current_exe()?.with_file_name("adularia-host");
            run(Command::new(helper)
                .args(["gateway", &instance])
                .env_remove("ADULARIA_PORT")
                .env_remove("ADULARIA_WEB_PORT"))?;
            let dir = env::var("XDG_RUNTIME_DIR")?;
            cmd.args([
                "-v",
                &format!("{dir}/{instance}-resolv.conf:/etc/resolv.conf:ro,Z"),
            ]);
        }
        cmd.arg("-v")
            .arg(format!("{}:/home/gamer:Z", home.display()))
            .arg("-v")
            .arg(format!("{}:/etc/machine-id:ro,Z", mid.display()));
        if isolated {
            let check = pod.temp.as_ref().unwrap().path().join("check");
            fs::copy(env::current_exe()?, &check)?;
            cmd.arg("-v")
                .arg(format!("{}:/usr/bin/adularia-checks:ro,Z", check.display()));
        } else {
            cmd.args([
                "--device=/dev/dri",
                "--device=/dev/uinput",
                "--device=/dev/uhid",
                "-v",
                "/dev/input:/dev/input",
            ]);
        }
        if dev {
            cmd.args(["--rm", "-it"]);
        } else {
            cmd.arg("-d");
        }
        run(cmd.arg(image))?;
        Ok(pod)
    }
}
// Gather the notices for the locked Linux build, failing closed on new license terms.
fn notices() -> Result<()> {
    let metadata: serde_json::Value =
        serde_json::from_str(&output(Command::new("cargo").args([
            "metadata",
            "--locked",
            "--format-version=1",
            "--filter-platform=x86_64-unknown-linux-musl",
        ]))?)?;
    for pkg in metadata["packages"]
        .as_array()
        .context("missing packages")?
    {
        if pkg["source"].is_null() {
            continue;
        }
        let dir = Path::new(pkg["manifest_path"].as_str().context("missing manifest")?)
            .parent()
            .context("missing crate directory")?;
        let license = pkg["license"].as_str().unwrap_or_default();
        ensure!(
            matches!(
                license,
                "MIT"
                    | "MIT OR Apache-2.0"
                    | "Apache-2.0 OR MIT"
                    | "MIT/Apache-2.0"
                    | "Apache-2.0/MIT"
                    | "Unlicense OR MIT"
                    | "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT"
                    | "BSD-3-Clause"
            ),
            "review {dir:?} license: {license}"
        );
        let chosen = if license == "BSD-3-Clause" {
            license
        } else {
            "MIT"
        };
        println!("{} {} ({chosen})", pkg["name"], pkg["version"]);
        let file = ["LICENSE-MIT", "LICENSE"]
            .map(|name| dir.join(name))
            .into_iter()
            .find(|p| p.is_file())
            .with_context(|| format!("missing notice for {dir:?}"))?;
        println!("{}", fs::read_to_string(file)?);
        for name in ["NOTICE", "NOTICE.md", "NOTICES.md"] {
            let path = dir.join(name);
            if path.try_exists()? {
                println!("{}", fs::read_to_string(path)?);
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    match mode.as_str() {
        "notices" => return notices(),
        "session" => return isolation::session(),
        "inside" => return isolation::inside(),
        "dev" | "isolation" | "pairing" => {}
        _ => bail!("usage: adularia-checks dev|isolation|pairing [image]"),
    }
    let image = args
        .next()
        .unwrap_or_else(|| "localhost/adularia:dev".into());
    let http = if mode == "pairing" {
        env::var("ADULARIA_TEST_PORT")
            .unwrap_or("28989".into())
            .parse()?
    } else {
        47989
    };
    let pod = Pod::start(&image, &mode, http)?;
    let result = match mode.as_str() {
        "isolation" => isolation::check(&pod),
        "pairing" => pairing::check(&pod, http),
        _ => Ok(()),
    };
    if result.is_err() {
        let _ = podman(&["logs", "--tail", "20", &pod.name]).status();
        let _ = pod.exec(&["journalctl", "--no-pager", "-n", "20"]).status();
    }
    result
}

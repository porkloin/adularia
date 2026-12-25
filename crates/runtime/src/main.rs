mod init;
mod library;
mod session;
use adularia_common::arguments;
use anyhow::{Result, bail, ensure};
use std::{
    env,
    ffi::OsString,
    os::unix::process::CommandExt,
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn main() -> Result<std::process::ExitCode> {
    let (cmd, args) = arguments(&[
        ("adularia-session", "session"),
        ("adularia-pair", "pair"),
        ("adularia-host-bundle", "bundle"),
        ("init", "init"),
    ]);
    match cmd.as_str() {
        "init" if args.is_empty() => init::start()?,
        "register-library" if args.is_empty() => library::register()?,
        "session" => return session::start(&args),
        "pair" => pair(&args)?,
        "bundle" if args.is_empty() => {
            return Err(Command::new("/usr/bin/cat")
                .arg("/usr/share/adularia.tar.gz")
                .exec()
                .into());
        }
        "version" => println!("adularia {}", env!("CARGO_PKG_VERSION")),
        _ => bail!(
            "usage: adularia init | session COMMAND ... | pair PIN [uniqueid] | bundle | version"
        ),
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn pair(args: &[OsString]) -> Result<()> {
    let pin = args.first().and_then(|p| p.to_str()).unwrap_or_default();
    ensure!(
        args.len() <= 2 && pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit()),
        "usage: adularia-pair PIN [uniqueid]"
    );
    let wait = env::var("ADULARIA_PAIR_WAIT_SECONDS")
        .unwrap_or_else(|_| "120".into())
        .parse::<u64>()?;
    ensure!(wait <= 9999, "invalid pairing wait");
    let deadline = Instant::now() + Duration::from_secs(wait);
    let mut request = Command::new("/usr/bin/curl");
    request.args([
        "-q",
        "--noproxy",
        "*",
        "-sS",
        "-m",
        "10",
        "-o",
        "/dev/null",
        "-w",
        "%{http_code}",
        "--data-urlencode",
        &format!("pin={pin}"),
    ]);
    if let Some(id) = args.get(1).filter(|s| !s.is_empty()) {
        let mut value = OsString::from("uniqueid=");
        value.push(id);
        request.arg("--data-urlencode").arg(value);
    }
    let port = match env::var("ADULARIA_PAIR_PORT") {
        Ok(value) => value.parse::<std::num::NonZeroU16>()?,
        Err(env::VarError::NotPresent) => std::num::NonZeroU16::new(47989).unwrap(),
        Err(error) => return Err(error.into()),
    };
    request.arg(format!("http://127.0.0.1:{port}/submit-pin"));
    loop {
        let response = request.output()?;
        ensure!(
            response.status.success(),
            "Moonshine request failed: {}",
            String::from_utf8_lossy(&response.stderr)
        );
        match response.stdout.as_slice() {
            b"200" => {
                println!("PIN submitted. Check Moonlight for confirmation.");
                return Ok(());
            }
            b"404" if Instant::now() < deadline => thread::sleep(Duration::from_secs(1)),
            b"404" => bail!("No pending request"),
            b"409" => bail!("Waiting on several devices. Supply a uniqueid."),
            code => bail!("Moonshine returned HTTP {}", String::from_utf8_lossy(code)),
        }
    }
}

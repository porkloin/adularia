// Real Moonlight protocol pairings with disposable client keys and a private server home.
use super::*;
use std::process::{Child, Stdio};

const STATE: &str = "/var/home/gamer/.local/share/moonshine/state.toml";
struct Server<'a> {
    pod: &'a Pod,
    http: u16,
    work: &'a Path,
}
struct Client {
    name: String,
    process: Child,
}
impl Drop for Client {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = podman(&["rm", "-f", "-t", "1", &self.name]).output();
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}
impl Server<'_> {
    fn ready(&self) -> Result<String> {
        for _ in 0..60 {
            let url = format!("http://127.0.0.1:{}/serverinfo", self.http);
            if let Ok(info) = output(Command::new("curl").args(["-fsS", "-m", "2", &url]))
                && info.contains("PairStatus")
                && let Some((_, s)) = info.split_once("<uniqueid>")
                && let Some((id, _)) = s.split_once("</uniqueid>")
                && !id.is_empty()
            {
                return Ok(id.into());
            }
            sleep(Duration::from_secs(2));
        }
        bail!("server did not start")
    }
    fn keys(&self, key: &str) -> String {
        format!("{}/keys-{key}", self.work.display())
    }
    fn client(&self, key: &str, pin: &str, shared: bool) -> Result<Client> {
        let name = format!("{}-gtc-{key}", self.pod.name);
        let keys = self.keys(key);
        if shared {
            fs::create_dir_all(&keys)?;
            fs::write(format!("{keys}/uniqueid.dat"), "0123456789ABCDEF")?;
        }
        let work = self.work.to_str().context("work path")?;
        let process = Command::new("timeout")
            .args([
                "-k",
                "15",
                "240",
                "podman",
                "run",
                "--rm",
                "--network",
                "host",
                "--security-opt",
                "label=disable",
                "-e",
                &format!("HOME={work}"),
                "-v",
                &format!("{work}:{work}"),
                "-w",
                work,
                "--name",
                &name,
                "ghcr.io/porkloin/gamestream-test-client:latest",
                "-H",
                "127.0.0.1",
                "-p",
                &self.http.to_string(),
                "-k",
                &keys,
                "pair",
                pin,
            ])
            .stdout(Stdio::null())
            .spawn()?;
        Ok(Client { name, process })
    }
    fn submit(&self, pin: &str, key: Option<&str>) -> Result<()> {
        let mut cmd = self.pod.exec(&["adularia-pair", pin]);
        if let Some(k) = key {
            cmd.arg(fs::read_to_string(format!("{}/uniqueid.dat", self.keys(k)))?.trim());
        }
        run(&mut cmd)
    }
    fn state(&self) -> Result<String> {
        output(&mut self.pod.exec(&["cat", STATE]))
    }
    fn paired(&self, key: &str) -> Result<bool> {
        let cert = format!("{}/client.pem", self.keys(key));
        let hash = output(Command::new("openssl").args([
            "x509",
            "-in",
            &cert,
            "-fingerprint",
            "-sha256",
            "-noout",
        ]))?;
        let fp = hash
            .split_once('=')
            .context("missing fingerprint")?
            .1
            .replace(':', "")
            .to_ascii_lowercase();
        ensure!(fp.len() == 64, "invalid fingerprint");
        Ok(self.state()?.contains(&format!("\"{fp}\"")))
    }
    fn finish(&self, mut client: Client, key: &str) -> Result<()> {
        let status = client.process.wait()?;
        ensure!(
            status.success() && self.paired(key)?,
            "pairing failed for {key} ({status})"
        );
        Ok(())
    }
    fn pair(&self, key: &str, pin: &str, shared: bool, explicit: bool) -> Result<()> {
        let client = self.client(key, pin, shared)?;
        sleep(Duration::from_secs(8));
        self.submit(pin, explicit.then_some(key))?;
        self.finish(client, key)
    }
    fn ids(&self) -> Result<Vec<String>> {
        let mut ids: Vec<_> = self
            .state()?
            .split('"')
            .skip(1)
            .step_by(2)
            .filter(|s| (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
            .collect();
        ids.sort();
        ensure!(!ids.is_empty(), "no persisted IDs");
        Ok(ids)
    }
}
pub fn check(pod: &Pod, http: u16) -> Result<()> {
    let s = Server {
        pod,
        http,
        work: pod.temp.as_ref().unwrap().path(),
    };
    let uid = s.ready()?;
    s.pair("a", "1234", false, false)?;
    println!("PASS client first");
    let mut early = pod.exec(&["adularia-pair", "4321"]).spawn()?;
    sleep(Duration::from_secs(5));
    let b = s.client("b", "4321", false)?;
    ensure!(early.wait()?.success(), "PIN was rejected");
    s.finish(b, "b")?;
    println!("PASS PIN first");
    let mut c = s.client("c", "5555", true)?;
    sleep(Duration::from_secs(8));
    ensure!(
        c.process.try_wait()?.is_none() && Path::new(&s.keys("c")).join("client.pem").is_file(),
        "client did not start"
    );
    drop(c);
    s.pair("d", "7777", true, false)?;
    ensure!(!s.paired("c")?, "abandoned certificate accepted");
    println!("PASS abandoned request");
    s.pair("e", "8888", false, true)?;
    println!("PASS explicit ID");
    s.pair("f", "2468", true, false)?;
    s.pair("g", "1357", true, false)?;
    println!("PASS shared ID");
    let h = s.client("h", "1111", false)?;
    let i = s.client("i", "2222", false)?;
    sleep(Duration::from_secs(8));
    let refused = pod.exec(&["adularia-pair", "1111"]).output()?;
    ensure!(
        !refused.status.success()
            && String::from_utf8_lossy(&refused.stderr).contains("several devices"),
        "ambiguous request not refused"
    );
    s.submit("1111", Some("h"))?;
    s.submit("2222", None)?;
    s.finish(h, "h")?;
    s.finish(i, "i")?;
    println!("PASS multiple pending requests");
    let ids = s.ids()?;
    run(&mut podman(&["restart", &pod.name]))?;
    ensure!(
        s.ready()? == uid && s.ids()? == ids,
        "identity or clients changed on restart"
    );
    println!("PASS restart persistence");
    Ok(())
}

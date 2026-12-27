//! Custom Proton builds from GitHub releases. The server downloads and unpacks them itself, as gamer, so the files get
//! the right owner and label and no archive is opened on the host.
use crate::instance;
use adularia_common::run;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    ffi::OsString,
    io::{IsTerminal, stderr},
};

const USAGE: &str =
    "usage: adularia proton list [SOURCE] | add SOURCE [VERSION] | remove NAME [--id NAME]
Sources: ge (GE-Proton), cachyos (Proton-CachyOS), dw (DW-Proton)";
/// GitHub's repository numbers. Unlike an owner's name, nobody else can take one over after a rename.
const SOURCES: [(&str, u32); 3] = [
    ("ge", 161428437),      // GloriousEggroll/proton-ge-custom
    ("cachyos", 773292220), // CachyOS/proton-cachyos
    ("dw", 1188358425),     // dawn-winery/dwproton-mirror
];

const LIST: &str = r#"
cd "$HOME/.local/share/Steam/compatibilitytools.d" 2>/dev/null || exit 0
for file in */compatibilitytool.vdf; do
    [ ! -e "$file" ] || echo "${file%/*}"
done"#;

const ADD: &str = r#"
set -eu
url=$1 sha=$2 file=$3 version=$4 progress=$5
steam=$HOME/.local/share/Steam
tools=$steam/compatibilitytools.d
[ -x "$steam/steam.sh" ] || { echo "Start Steam in this server once, then try again." >&2; exit 1; }
for name in "$version" "${file%.tar.*}"; do
    [ ! -e "$tools/$name" ] || { echo "$name is already installed."; exit 0; }
done
mkdir -p "$tools"
tmp=$(mktemp -d "$steam/.proton.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
echo "Downloading $file"
curl -q --fail --show-error "$progress" --location --proto '=https' --retry 2 "$url" -o "$tmp/$file"
echo "$sha  $tmp/$file" | sha256sum --check --quiet -
echo "Unpacking"
mkdir "$tmp/new"
tar -xf "$tmp/$file" -C "$tmp/new"
set -- "$tmp"/new/*
[ $# = 1 ] && [ -f "$1/compatibilitytool.vdf" ] && [ -f "$1/proton" ] || { echo "$file is not a Proton build." >&2; exit 1; }
name=${1##*/}
[ ! -e "$tools/$name" ] || { echo "$name is already installed."; exit 0; }
mv -T "$1" "$tools/$name"
echo "Installed $name. Restart Steam, then select it in the game's Properties > Compatibility.""#;

const REMOVE: &str = r#"
set -eu
cd "$HOME/.local/share/Steam/compatibilitytools.d" 2>/dev/null && [ -f "$1/compatibilitytool.vdf" ] ||
    { echo "$1 is not installed. See adularia proton list" >&2; exit 1; }
rm -rf -- "./$1"
echo "Removed $1. Restart Steam, and select another version for games that used it.""#;

struct Build {
    version: String,
    file: String,
    url: String,
    sha256: String,
}

/// The plain x86-64 archive of a release. Some also have ARM builds, or variants for newer CPUs and other compilers.
fn build(release: &Value) -> Result<Build> {
    let version = release["tag_name"].as_str().context("missing version")?;
    let mut archives = release["assets"]
        .as_array()
        .context("missing files")?
        .iter()
        .filter_map(|asset| Some((asset["name"].as_str()?, asset)))
        .filter(|(name, _)| {
            (name.ends_with(".tar.gz") || name.ends_with(".tar.xz"))
                && !["aarch64", "arm64", "x86_64_v", "llvm"]
                    .iter()
                    .any(|other| name.contains(other))
        });
    let (file, asset) = archives
        .next()
        .with_context(|| format!("{version} has no x86-64 build"))?;
    ensure!(
        archives.next().is_none(),
        "{version} has several x86-64 builds"
    );
    let url = asset["browser_download_url"].as_str().unwrap_or_default();
    ensure!(
        plain(file) && url.starts_with("https://github.com/"),
        "unexpected download address for {version}"
    );
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|sum| sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
        .with_context(|| format!("{version} has no checksum. Choose a newer version"))?;
    Ok(Build {
        version: version.into(),
        file: file.into(),
        url: url.into(),
        sha256: sha256.into(),
    })
}

/// A single file name that cannot be mistaken for an option or a path.
fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
}

fn source(name: &str) -> Result<u32> {
    SOURCES
        .iter()
        .find(|(short, _)| *short == name)
        .map(|(_, repo)| *repo)
        .with_context(|| format!("unknown source {name}\n{USAGE}"))
}

fn releases(id: &str, repo: u32, path: &str) -> Result<Value> {
    let out = instance::gamer()
        .args([id, "curl", "-q", "--fail", "--silent", "--show-error"])
        .args(["--location", "--proto", "=https", "--max-time", "60"])
        .arg(format!(
            "https://api.github.com/repositories/{repo}/releases{path}"
        ))
        .stderr(std::process::Stdio::inherit())
        .output()?;
    ensure!(
        out.status.success(),
        "cannot get this from GitHub. For versions, run adularia proton list SOURCE"
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn script(id: &str, body: &str, args: &[&str]) -> Result<()> {
    run(instance::gamer()
        .args([id, "/bin/bash", "-c", body, "proton"])
        .args(args))
}

pub fn dispatch(args: Vec<OsString>, requested: Option<&str>) -> Result<()> {
    let args: Vec<_> = args.iter().map(|arg| arg.to_str().unwrap_or("")).collect();
    ensure!(args.iter().all(|arg| plain(arg)), USAGE);
    match args[..] {
        ["list"] => {
            let (name, id) = instance::find(requested)?;
            println!("Installed in {name}:");
            script(&id, LIST, &[])?;
            println!("\nSources: ge, cachyos, dw. For versions, run adularia proton list SOURCE");
            Ok(())
        }
        ["list", from] => {
            let repo = source(from)?;
            let (_, id) = instance::find(requested)?;
            let found = releases(&id, repo, "?per_page=20")?;
            let mut text = String::new();
            for release in found.as_array().context("unexpected answer from GitHub")? {
                if let Ok(build) = build(release) {
                    let note = if release["prerelease"] == true {
                        " (prerelease)"
                    } else {
                        ""
                    };
                    text += &format!("{}{note}\n", build.version);
                }
            }
            print!("{text}");
            Ok(())
        }
        ["add", from] | ["add", from, _] => {
            let repo = source(from)?;
            let path = match args.get(2) {
                Some(version) => format!("/tags/{version}"),
                None => "/latest".into(),
            };
            let (_, id) = instance::find(requested)?;
            let build = build(&releases(&id, repo, &path)?)?;
            let progress = if stderr().is_terminal() {
                "--progress-bar"
            } else {
                "--silent"
            };
            script(
                &id,
                ADD,
                &[
                    &build.url,
                    &build.sha256,
                    &build.file,
                    &build.version,
                    progress,
                ],
            )
        }
        ["remove", name] => {
            let (_, id) = instance::find(requested)?;
            script(&id, REMOVE, &[name])
        }
        _ => bail!(USAGE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn choose_the_plain_build_with_a_checksum() {
        let asset = |name: &str| {
            json!({"name": name, "digest": format!("sha256:{}", "a".repeat(64)),
                "browser_download_url": format!("https://github.com/o/r/releases/download/v1/{name}")})
        };
        let release = |assets: Vec<Value>| json!({"tag_name": "v1", "assets": assets});
        let all = [
            "p-arm64.tar.xz",
            "p-x86_64-llvm.tar.xz",
            "p-x86_64.sha512sum",
            "p-x86_64.tar.xz",
            "p-x86_64_v3.tar.xz",
            "p-x86_64.tar.xz.torrent",
        ];
        let found = build(&release(all.map(asset).to_vec())).unwrap();
        assert_eq!(found.file, "p-x86_64.tar.xz");
        let one = asset("p.tar.gz");
        assert!(build(&release(vec![one.clone()])).is_ok());
        assert!(build(&release(vec![one.clone(), asset("q.tar.gz")])).is_err());
        assert!(build(&release(vec![])).is_err());
        let mut unsigned = one;
        unsigned["digest"] = Value::Null;
        assert!(build(&release(vec![unsigned])).is_err());
    }
}

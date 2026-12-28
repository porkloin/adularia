//! Custom Proton builds from GitHub releases. The server downloads and unpacks them itself, as gamer, so the files get
//! the right owner and label and no archive is opened on the host.
use crate::{compat, instance};
use adularia_common::run;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    ffi::OsString,
    io::{IsTerminal, Write, stderr},
    process::Stdio,
};

const USAGE: &str =
    "usage: adularia proton list [SOURCE] | add SOURCE [VERSION] | remove NAME [--id NAME]
       adularia proton default NAME|off [--id NAME]
       adularia proton env [set KEY=VALUE ... | unset KEY ...] [--id NAME]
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
echo "Installed $name. Restart Steam, then select it in the game's Properties > Compatibility, or run adularia proton default $name.""#;

const REMOVE: &str = r#"
set -eu
cd "$HOME/.local/share/Steam/compatibilitytools.d" 2>/dev/null && [ -f "$1/compatibilitytool.vdf" ] ||
    { echo "$1 is not installed. See adularia proton list" >&2; exit 1; }
rm -rf -- "./$1"
echo "Removed $1. Restart Steam, and select another version for games that used it.""#;

const CONFIG: &str = ".local/share/Steam/config/config.vdf";
const ENV: &str = ".config/environment.d/90-proton.conf";
const ENV_HEADER: &str =
    "# Written by adularia proton env. A game's Launch Options override these.\n";

/// Steam writes its settings when it exits, over anything changed while it ran.
const STEAM_CLOSED: &str = r#"
! pgrep -x steam >/dev/null || { echo "Steam is running. Quit it in the stream, then try again." >&2; exit 1; }"#;

/// Installed games as ID|KIND|NAME. Steam does not record which games run natively, so look for Windows programs without
/// Linux libraries. Forcing Proton on a native game would download its Windows version.
const GAMES: &str = r#"
cd "$HOME/.local/share/Steam/steamapps" || exit 1
{ pwd; sed -n 's/^[[:space:]]*"path"[[:space:]]*"\(.*\)"$/\1\/steamapps/p' libraryfolders.vdf; } | sort -u |
while IFS= read -r library; do
    for manifest in "$library"/appmanifest_*.acf; do
        id=${manifest##*/appmanifest_}; id=${id%.acf}
        # Steamworks Shared holds installers for other games.
        [ -e "$manifest" ] && [ "$id" != 228980 ] || continue
        dir=$(sed -n 's/^[[:space:]]*"installdir"[[:space:]]*"\(.*\)"$/\1/p' "$manifest")
        game=$library/common/$dir
        [ -n "$dir" ] && [ -d "$game" ] && [ ! -e "$game/toolmanifest.vdf" ] || continue
        kind=skip
        [ -z "$(find "$game" -maxdepth 6 -iname '*.exe' -print -quit)" ] ||
            [ -n "$(find "$game" -maxdepth 6 -type f \( -name '*.so' -o -name '*.so.*' -o -name '*.x86_64' -o -name '*.x86' \) -print -quit)" ] ||
            kind=windows
        echo "$id|$kind|$dir"
    done
done | sort -u -t '|' -k 1,1"#;

/// Replaces a file with standard input, unless the input was cut short.
const SAVE: &str = r#"
set -eu
file=$HOME/$1
mkdir -p "${file%/*}"
tmp=$(mktemp "$file.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
cat > "$tmp"
[ "$(stat -c %s "$tmp")" = "$2" ] || { echo "Writing $1 was interrupted. Nothing was changed." >&2; exit 1; }
if [ -e "$file" ]; then chmod --reference="$file" "$tmp"; else chmod 644 "$tmp"; fi
mv -T "$tmp" "$file""#;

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

fn read(id: &str, body: &str, args: &[&str]) -> Result<String> {
    let out = instance::gamer()
        .args([id, "/bin/bash", "-c", body, "proton"])
        .args(args)
        .stderr(Stdio::inherit())
        .output()?;
    ensure!(out.status.success(), "reading from the server failed");
    Ok(String::from_utf8(out.stdout)?)
}

fn save(id: &str, before: &str, file: &str, text: &str) -> Result<()> {
    let mut child = instance::gamer()
        .args(["-i", id, "/bin/bash", "-c"])
        .arg(format!("{before}{SAVE}"))
        .args(["proton", file, &text.len().to_string()])
        .stdin(Stdio::piped())
        .spawn()?;
    // A script that stops early explains why itself.
    let sent = child
        .stdin
        .take()
        .context("missing input")?
        .write_all(text.as_bytes());
    ensure!(child.wait()?.success(), "{file} was not changed");
    Ok(sent?)
}

fn default(requested: Option<&str>, build: &str) -> Result<()> {
    let (server, id) = instance::find(requested)?;
    let tool = if build == "off" {
        None
    } else {
        let manifest =
            format!(".local/share/Steam/compatibilitytools.d/{build}/compatibilitytool.vdf");
        let text = read(
            &id,
            r#"cat "$HOME/$1" 2>/dev/null || { echo "$2 is not installed. See adularia proton list" >&2; exit 1; }"#,
            &[&manifest, build],
        )?;
        Some(compat::tool_name(&text).with_context(|| format!("{build} has no name for Steam"))?)
    };
    let config = read(
        &id,
        &format!(
            r#"{STEAM_CLOSED}
cat "$HOME/$1" 2>/dev/null || {{ echo "Start Steam in this server once, then try again." >&2; exit 1; }}"#
        ),
        &[CONFIG],
    )?;
    let listing = match tool {
        Some(_) => read(&id, GAMES, &[])?,
        None => String::new(),
    };
    let games: Vec<(&str, &str, &str)> = listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '|');
            Some((fields.next()?, fields.next()?, fields.next()?))
        })
        .filter(|(id, ..)| id.parse::<u32>().is_ok())
        .collect();
    let windows: Vec<_> = games
        .iter()
        .filter(|(_, kind, _)| *kind == "windows")
        .map(|(id, ..)| *id)
        .collect();
    let (new, kept) = compat::set(&config, tool.as_deref(), &windows)?;
    if new != config {
        save(&id, STEAM_CLOSED, CONFIG, &new)?;
    }
    if tool.is_none() {
        println!(
            "{server}: Steam chooses Proton again, except for games where you chose another version."
        );
        return Ok(());
    }
    println!("{server}: {build} is the default.");
    for (id, kind, name) in games {
        let note = if kind != "windows" {
            "skipped, looks like a Linux game"
        } else if kept.iter().any(|other| other == id) {
            "keeps the version you chose"
        } else {
            build
        };
        println!("  {name}: {note}");
    }
    println!("Run this again after installing games. Valve's choice applies to new ones.");
    Ok(())
}

fn key(line: &str) -> Option<&str> {
    let (key, _) = line.split_once('=')?;
    let mut bytes = key.bytes();
    let valid = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    valid.then_some(key)
}

/// Lines for environment.d, which would expand or strip some characters.
fn variable(arg: &str) -> Result<String> {
    let name = key(arg).with_context(|| format!("expected KEY=VALUE, not {arg}"))?;
    let value = &arg[name.len() + 1..];
    ensure!(
        !value.contains(|c: char| c.is_control() || "$\"'\\`".contains(c)),
        "{name}: quotes, $, backslashes and line breaks are not supported"
    );
    Ok(format!("{name}=\"{value}\""))
}

fn change(text: &str, set: &[&str], unset: &[&str]) -> Result<String> {
    let mut lines: Vec<String> = text.lines().map(Into::into).collect();
    for arg in set {
        let line = variable(arg)?;
        let name = key(arg);
        let at = lines.iter().position(|old| key(old) == name);
        lines.retain(|old| key(old) != name);
        lines.insert(at.unwrap_or(lines.len()), line);
    }
    for name in unset {
        let count = lines.len();
        lines.retain(|old| key(old) != Some(name));
        ensure!(lines.len() < count, "{name} is not set");
    }
    Ok(lines.join("\n") + "\n")
}

fn environment(requested: Option<&str>, args: &[&str]) -> Result<()> {
    let (set, unset) = match args {
        [] => (&[][..], &[][..]),
        ["set", set @ ..] if !set.is_empty() => (set, &[][..]),
        ["unset", unset @ ..] if !unset.is_empty() => (&[][..], unset),
        _ => bail!(USAGE),
    };
    for arg in set {
        variable(arg)?;
    }
    let (server, id) = instance::find(requested)?;
    let mut text = read(&id, r#"[ ! -e "$HOME/$1" ] || cat "$HOME/$1""#, &[ENV])?;
    if !args.is_empty() {
        if text.is_empty() {
            text = ENV_HEADER.into();
        }
        text = change(&text, set, unset)?;
        save(&id, "", ENV, &text)?;
        run(instance::gamer().args([&id, "systemctl", "--user", "daemon-reload"]))?;
    }
    println!("Variables for games in {server}:");
    for line in text.lines().filter(|line| key(line).is_some()) {
        println!("{line}");
    }
    if !args.is_empty() {
        println!("\nThey apply the next time Steam starts.");
    }
    Ok(())
}

pub fn dispatch(args: Vec<OsString>, requested: Option<&str>) -> Result<()> {
    let args: Vec<_> = args
        .iter()
        .map(|arg| arg.to_str().context("arguments must be text"))
        .collect::<Result<_>>()?;
    if let ["env", rest @ ..] = &args[..] {
        return environment(requested, rest);
    }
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
        ["default", name] => default(requested, name),
        _ => bail!(USAGE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn change_variables_and_keep_other_lines() {
        let old = "# mine\nA=1\nB=2\nA=3\n";
        assert_eq!(
            change(old, &["A=x y;z=1", "C="], &["B"]).unwrap(),
            "# mine\nA=\"x y;z=1\"\nC=\"\"\n"
        );
        assert!(change(old, &[], &["C"]).is_err());
        for bad in [
            "A", "=1", "1A=1", "A B=1", "-A=1", "A=$HOME", "A=\"", "A=\\", "A=1\nB=2",
        ] {
            assert!(variable(bad).is_err(), "{bad}");
        }
    }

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

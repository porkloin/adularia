//! Import installed game metadata only. Steam owns updates and user data per server.
use keyvalues_parser::{Obj, Value};
use std::{fs, io, path::Path};

fn scalar<'a>(obj: &'a Obj<'_>, key: &str) -> Option<&'a str> {
    let [value] = obj.get(key)?.as_slice() else {
        return None;
    };
    value.get_str()
}

fn numeric(values: &[Value<'_>]) -> bool {
    matches!(values, [Value::Str(s)] if s.parse::<u64>().is_ok())
}

fn installed(text: &str, id: &str, games: &Path) -> Option<String> {
    let mut doc = keyvalues_parser::parse(text).ok()?.into_vdf();
    if doc.key != "AppState" {
        return None;
    }
    let app = doc.value.get_mut_obj()?;
    let dir = scalar(app, "installdir")?;
    let flags = scalar(app, "StateFlags")?.parse::<u32>().ok()?;
    // Fully installed, optionally with an update pending. Never resume host downloads.
    if scalar(app, "appid")? != id
        || flags & 4 == 0
        || Path::new(dir).file_name()?.to_str()? != dir
        || !games.join(dir).symlink_metadata().ok()?.is_dir()
    {
        return None;
    }
    app.retain(|key, values| match key.as_ref() {
        "name" | "installdir" => matches!(values.as_slice(), [Value::Str(_)]),
        "appid" | "Universe" | "buildid" | "SizeOnDisk" | "LastUpdated" => numeric(values),
        "InstalledDepots" | "SharedDepots" => {
            let [Value::Obj(depots)] = values.as_mut_slice() else {
                return false;
            };
            depots.retain(|depot, data| {
                if depot.parse::<u32>().is_err() {
                    return false;
                }
                if key == "SharedDepots" {
                    return numeric(data);
                }
                let [Value::Obj(fields)] = data.as_mut_slice() else {
                    return false;
                };
                fields.retain(|k, v| {
                    matches!(k.as_ref(), "manifest" | "size" | "dlcappid") && numeric(v)
                });
                fields.contains_key("manifest")
            });
            !depots.is_empty()
        }
        _ => false,
    });
    app.insert(
        "StateFlags".into(),
        vec![Value::Str((flags & 6).to_string().into())],
    );
    Some(doc.to_string())
}

pub fn import(src: &Path, apps: &Path) -> io::Result<()> {
    // A standalone common directory is still usable without readable manifests.
    let Ok(entries) = fs::read_dir(src.parent().unwrap_or(src)) else {
        return Ok(());
    };
    for file in entries.flatten() {
        let name = file.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_prefix("appmanifest_"))
            .and_then(|s| s.strip_suffix(".acf"))
        else {
            continue;
        };
        if id.parse::<u32>().is_err() || !file.file_type()?.is_file() {
            continue;
        }
        if let Ok(text) = fs::read_to_string(file.path())
            && let Some(clean) = installed(&text, id, &apps.join("common"))
        {
            fs::write(apps.join(name), clean)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = r#""AppState" {
        "appid" "42" "installdir" "A Game" "StateFlags" "1030"
        "LastOwner" "private" "LastPlayed" "100" "buildid" "234"
        "UserConfig" { "language" "private" }
        "InstalledDepots" { "7" { "manifest" "89" "size" "12" "extra" "private" } }
        "SharedDepots" { "123" "456" }
    }"#;

    #[test]
    fn keep_only_installed_build_and_depot_data() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("steamapps/common");
        let apps = tmp.path().join("private/steamapps");
        fs::create_dir_all(&src)?;
        fs::create_dir_all(apps.join("common/A Game"))?;
        let manifest = "appmanifest_42.acf";
        fs::write(src.parent().unwrap().join(manifest), GAME)?;
        import(&src, &apps)?;
        let text = fs::read_to_string(apps.join(manifest))?;
        for omitted in ["private", "LastPlayed", "LastOwner", "UserConfig", "extra"] {
            assert!(!text.contains(omitted));
        }
        let doc = keyvalues_parser::parse(&text).unwrap();
        let app = doc.value.get_obj().unwrap();
        assert_eq!(scalar(app, "StateFlags"), Some("6"));
        assert_eq!(scalar(app, "buildid"), Some("234"));
        assert_eq!(
            scalar(app["SharedDepots"][0].get_obj().unwrap(), "123"),
            Some("456")
        );
        let depots = app["InstalledDepots"][0].get_obj().unwrap();
        assert_eq!(
            scalar(depots["7"][0].get_obj().unwrap(), "manifest"),
            Some("89")
        );
        Ok(())
    }

    #[test]
    fn ignore_stale_incomplete_or_unrelated_manifests() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let games = dir.path().join("common");
        fs::create_dir(&games)?;
        assert!(installed(GAME, "42", &games).is_none());
        fs::create_dir(games.join("A Game"))?;
        assert!(installed(GAME, "43", &games).is_none());
        assert!(installed(&GAME.replace("1030", "2"), "42", &games).is_none());
        assert!(installed(&GAME.replace("A Game", "../common"), "42", &games).is_none());
        std::os::unix::fs::symlink("A Game", games.join("shortcut"))?;
        assert!(installed(&GAME.replace("A Game", "shortcut"), "42", &games).is_none());
        Ok(())
    }
}

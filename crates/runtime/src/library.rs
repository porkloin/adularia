//! Steam reads its library list at launch. Run as gamer, before Moonshine starts.
use anyhow::{Context, Result, ensure};
use keyvalues_parser::{Obj, Value};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const STEAM: &str = "/home/gamer/.local/share/Steam";
const IMPORT: &str = "/libraries/main";

pub fn register() -> Result<()> {
    ensure!(
        nix::unistd::Uid::effective().as_raw() == 1000,
        "run as gamer"
    );
    let library = Path::new(IMPORT);
    if library.join("steamapps/common").try_exists()? {
        update(Path::new(STEAM), library)?;
    }
    Ok(())
}

fn read(path: &Path) -> Result<Option<String>> {
    ensure!(!path.is_symlink(), "unexpected link at {}", path.display());
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(path.is_file(), "expected a file at {}", path.display());
    Ok(Some(fs::read_to_string(path)?))
}

fn save(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().context("missing parent")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.persist(path)?;
    Ok(())
}

fn new_id() -> Result<u64> {
    let mut bytes = [0; 8];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(u64::from_ne_bytes(bytes) >> 1)
}

fn object<'a>(text: &'a str, key: &str) -> Result<Obj<'a>> {
    let doc = keyvalues_parser::parse(text)?;
    ensure!(
        doc.key.eq_ignore_ascii_case(key) && doc.bases.is_empty(),
        "expected Steam {key}"
    );
    let Value::Obj(obj) = doc.value else {
        anyhow::bail!("invalid Steam {key}")
    };
    Ok(obj)
}

fn field<'a>(obj: &'a Obj<'_>, key: &str) -> Result<&'a str> {
    obj.get(key)
        .and_then(|v| v.first())
        .and_then(Value::get_str)
        .with_context(|| format!("missing Steam {key}"))
}

fn entry(index: u32, path: &str, label: &str, id: u64) -> String {
    format!(
        r#"    "{index}"
    {{
        "path" "{path}"
        "label" "{label}"
        "contentid" "{id}"
        "totalsize" "0"
        "update_clean_bytes_tally" "0"
        "time_last_update_verified" "0"
        "apps" {{}}
    }}
"#
    )
}

fn update(steam: &Path, library: &Path) -> Result<()> {
    let marker = library.join("libraryfolder.vdf");
    let mut id = match read(&marker)? {
        Some(text) => Some(field(&object(&text, "libraryfolder")?, "contentid")?.parse::<u64>()?),
        None => None,
    };
    let config = steam.join("config/libraryfolders.vdf");
    let apps = steam.join("steamapps/libraryfolders.vdf");
    let a = read(&config)?;
    let b = read(&apps)?;
    let initial = match a.as_ref().or(b.as_ref()) {
        Some(text) => text.clone(),
        None => format!(
            "\"libraryfolders\"\n{{\n{}}}\n",
            entry(0, STEAM, "", new_id()?)
        ),
    };

    // Validate both copies before writing. Preserve each one's other entries verbatim.
    let mut pending = Vec::new();
    for (path, old) in [(&config, a), (&apps, b)] {
        let text = old.as_ref().unwrap_or(&initial);
        let folders = object(text, "libraryfolders")?;
        let mut next = 0;
        let mut found = false;
        for (key, values) in folders.iter() {
            let index = key.parse::<u32>()?;
            next = next.max(index.checked_add(1).context("invalid library index")?);
            ensure!(values.len() == 1, "duplicate library index");
            let folder = values[0].get_obj().context("invalid library entry")?;
            if field(folder, "path")?.trim_end_matches('/') == IMPORT {
                let existing = field(folder, "contentid")?.parse()?;
                ensure!(
                    !found && id.is_none_or(|v| v == existing),
                    "conflicting Steam library IDs"
                );
                id = Some(existing);
                found = true;
            }
        }
        if !found {
            ensure!(
                text.trim_end().ends_with('}'),
                "missing library list terminator"
            );
        }
        if !found || old.is_none() {
            pending.push((path, text.clone(), (!found).then_some(next)));
        }
    }
    let id = match id {
        Some(id) => id,
        None => new_id()?,
    };
    if !marker.exists() {
        save(
            &marker,
            &format!(
                "\"libraryfolder\"\n{{\n\t\"contentid\" \"{id}\"\n\t\"label\" \"Imported games\"\n}}\n"
            ),
        )?;
    }
    for (path, mut text, index) in pending {
        if let Some(index) = index {
            let end = text.trim_end().len() - 1;
            text.insert_str(
                end,
                &format!("\n{}", entry(index, IMPORT, "Imported games", id)),
            );
        }
        save(path, &text)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_library_is_stable_across_restarts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let steam = dir.path().join("Steam");
        let library = dir.path().join("import");
        update(&steam, &library)?;
        let config = steam.join("config/libraryfolders.vdf");
        let apps = steam.join("steamapps/libraryfolders.vdf");
        let first = fs::read_to_string(&config)?;
        assert!(first.contains(STEAM));
        assert_eq!(first.matches(IMPORT).count(), 1);
        let marker = fs::read_to_string(library.join("libraryfolder.vdf"))?;
        assert!(first.contains(field(&object(&marker, "libraryfolder")?, "contentid")?));
        update(&steam, &library)?;
        assert_eq!(first, fs::read_to_string(config)?);
        assert_eq!(first, fs::read_to_string(apps)?);
        Ok(())
    }

    #[test]
    fn preserve_existing_libraries_and_repair_missing_copy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let steam = dir.path();
        let library = steam.join("import");
        let apps = steam.join("steamapps/libraryfolders.vdf");
        let config = steam.join("config/libraryfolders.vdf");
        let old = r#""libraryfolders" {
  "0" { "path" "/home/gamer/.local/share/Steam" "apps" { "42" "12345" } }
  "3" { "path" "/other" "label" "Existing games" }
}"#;
        save(&apps, old)?;
        save(
            &library.join("libraryfolder.vdf"),
            r#""libraryfolder" { "contentid" "123" }"#,
        )?;
        update(steam, &library)?;
        let updated = fs::read_to_string(&config)?;
        assert!(updated.starts_with(old.trim_end_matches('}')));
        assert_eq!(updated, fs::read_to_string(&apps)?);
        let folders = object(&updated, "libraryfolders")?;
        let folder = folders["4"][0].get_obj().unwrap();
        assert_eq!(field(folder, "contentid")?, "123");
        assert_eq!(field(folder, "path")?, IMPORT);
        Ok(())
    }

    #[test]
    fn bad_metadata_leaves_both_lists_untouched() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let steam = dir.path();
        let library = steam.join("import");
        let apps = steam.join("steamapps/libraryfolders.vdf");
        let config = steam.join("config/libraryfolders.vdf");
        let old = r#""libraryfolders" { "0" { "path" "/default" } }"#;
        save(&config, old)?;
        save(&apps, "truncated")?;
        assert!(update(steam, &library).is_err());
        assert_eq!(fs::read_to_string(config)?, old);
        assert_eq!(fs::read_to_string(apps)?, "truncated");
        assert!(!library.exists());
        Ok(())
    }
}

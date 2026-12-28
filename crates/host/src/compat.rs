//! Steam's saved Proton choices. Moonshine runs Steam in its Steam Deck mode, where Valve's pick for a game beats the
//! default from Steam's settings. Only a choice on the game itself beats both.
use anyhow::{Context, Result, ensure};
use keyvalues_parser::{Obj, Value, Vdf};
use std::collections::BTreeMap;

const BLOCK: [&str; 5] = [
    "InstallConfigStore",
    "Software",
    "Valve",
    "Steam",
    "CompatToolMapping",
];

/// Steam's own priorities: its default, and a version forced on one game.
const DEFAULT: &str = "75";
const FORCED: &str = "250";

type Tools = BTreeMap<String, BTreeMap<String, String>>;

/// Takes the mapping out of the document.
fn tools(doc: &mut Vdf) -> Result<Tools> {
    ensure!(doc.key == BLOCK[0], "unexpected Steam settings");
    let mut at = doc.value.get_mut_obj().context("empty Steam settings")?;
    for key in &BLOCK[1..4] {
        at = at
            .get_mut(*key)
            .and_then(|values| values.first_mut())
            .and_then(Value::get_mut_obj)
            .with_context(|| format!("Steam settings have no {key} section"))?;
    }
    let Some(values) = at.remove(BLOCK[4]) else {
        return Ok(Tools::new());
    };
    let text = |obj: &Obj| {
        obj.iter()
            .map(|(key, values)| Some((key.to_string(), values.first()?.get_str()?.to_owned())))
            .collect::<Option<_>>()
    };
    values
        .first()
        .and_then(Value::get_obj)
        .and_then(|all| {
            all.iter()
                .map(|(id, tool)| Some((id.to_string(), text(tool.first()?.get_obj()?)?)))
                .collect()
        })
        .context("unexpected Proton choices in Steam settings")
}

fn parse(text: &str) -> Result<Vdf<'_>> {
    // The parser's error quotes the text, and Steam keeps login tokens in this file.
    keyvalues_parser::parse(text)
        .map(|doc| doc.into_vdf())
        .map_err(|_| anyhow::anyhow!("cannot read Steam settings"))
}

fn render(tools: &Tools) -> String {
    let quote = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    let tab = |depth| "\t".repeat(depth);
    let mut out = format!("{}{}\n{}{{\n", tab(4), quote(BLOCK[4]), tab(4));
    for (id, tool) in tools {
        out += &format!("{}{}\n{}{{\n", tab(5), quote(id), tab(5));
        for (key, value) in tool {
            out += &format!("{}{}\t\t{}\n", tab(6), quote(key), quote(value));
        }
        out += &format!("{}}}\n", tab(5));
    }
    out + &tab(4) + "}\n"
}

/// Replaces the mapping's own lines and leaves every other byte alone.
fn splice(text: &str, block: &str) -> Option<String> {
    let (mut path, mut key) = (Vec::new(), "");
    let (mut at, mut heading, mut start) = (0, 0, None);
    for line in text.split_inclusive('\n') {
        match line.trim() {
            "{" => {
                path.push(key);
                if path == BLOCK {
                    start = Some(heading);
                }
            }
            "}" => {
                let end = at + line.len();
                if path == BLOCK {
                    return Some([&text[..start?], block, &text[end..]].concat());
                }
                if path == BLOCK[..4] {
                    return Some([&text[..at], block, &text[at..]].concat());
                }
                path.pop();
            }
            other => {
                key = other.trim_matches('"');
                heading = at;
            }
        }
        at += line.len();
    }
    None
}

/// Makes `tool` the default and forces it on `games`, or with `None` clears both. Games on another version keep it.
/// Returns the new settings, and the games that kept another version.
pub fn set(text: &str, tool: Option<&str>, games: &[&str]) -> Result<(String, Vec<String>)> {
    let mut rest = parse(text)?;
    let mut tools = tools(&mut rest)?;
    let name = |tools: &Tools, id: &str| {
        let name = tools.get(id)?.get("name")?;
        (!name.is_empty()).then(|| name.clone())
    };
    // Games forced to the previous default follow it to the new one.
    let old = name(&tools, "0");
    if let Some(old) = &old {
        tools.retain(|_, tool| tool.get("name") != Some(old));
    }
    let mut kept = Vec::new();
    if let Some(tool) = tool {
        let choice = |priority: &str| {
            [("name", tool), ("config", ""), ("priority", priority)]
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .into()
        };
        tools.insert("0".into(), choice(DEFAULT));
        for id in games {
            match name(&tools, id) {
                Some(other) if other != tool => kept.push((*id).to_owned()),
                _ => {
                    tools.insert((*id).to_owned(), choice(FORCED));
                }
            }
        }
    }
    let new = splice(text, &render(&tools)).context("cannot find Steam's Proton choices")?;
    let mut check = parse(&new)?;
    ensure!(
        self::tools(&mut check)? == tools && check == rest,
        "Steam settings have an unexpected layout. Nothing was changed"
    );
    Ok((new, kept))
}

/// The name Steam knows a build by, from its compatibilitytool.vdf.
pub fn tool_name(text: &str) -> Option<String> {
    let doc = keyvalues_parser::parse(text).ok()?;
    let tools = doc.value.get_obj()?.get("compat_tools")?.first()?;
    Some(tools.get_obj()?.keys().next()?.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"Token\"\t\t\"a\\\\b\"\n";
    const TAIL: &str = "\t\t\t}\n\t\t}\n\t}\n\t\"Pads\"\t\t\"one,a:b0,\ntwo,a:b1,\n\"\n}\n";

    fn names(text: &str) -> Vec<(String, String, String)> {
        tools(&mut parse(text).unwrap())
            .unwrap()
            .into_iter()
            .map(|(id, tool)| (id, tool["name"].clone(), tool["priority"].clone()))
            .collect()
    }

    fn row(id: &str, name: &str, priority: &str) -> (String, String, String) {
        (id.into(), name.into(), priority.into())
    }

    #[test]
    fn force_follow_and_clear_the_default() {
        let empty = format!("{HEAD}{TAIL}");
        let (one, kept) = set(&empty, Some("A"), &["10", "20"]).unwrap();
        assert!(kept.is_empty() && one.starts_with(HEAD) && one.ends_with(TAIL));
        assert_eq!(
            names(&one),
            [
                row("0", "A", "75"),
                row("10", "A", "250"),
                row("20", "A", "250")
            ]
        );
        assert_eq!(set(&one, Some("A"), &["10", "20"]).unwrap().0, one);

        // The user picks another version for one game in Steam.
        let picked = one.replacen(
            "\"20\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"config\"\t\t\"\"\n\t\t\t\t\t\t\"name\"\t\t\"A\"",
            "\"20\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"config\"\t\t\"\"\n\t\t\t\t\t\t\"name\"\t\t\"Mine\"",
            1,
        );
        assert_ne!(picked, one);
        let (two, kept) = set(&picked, Some("B"), &["10", "20", "30"]).unwrap();
        assert_eq!(kept, ["20"]);
        assert_eq!(
            names(&two),
            [
                row("0", "B", "75"),
                row("10", "B", "250"),
                row("20", "Mine", "250"),
                row("30", "B", "250")
            ]
        );
        let (off, _) = set(&two, None, &[]).unwrap();
        assert_eq!(names(&off), [row("20", "Mine", "250")]);
        assert!(off.starts_with(HEAD) && off.ends_with(TAIL));
    }

    #[test]
    fn refuse_unknown_layouts_without_quoting_them() {
        for text in [
            "",
            "secret",
            "\"Other\"\n{\n}\n",
            "\"InstallConfigStore\" { \"Software\" { \"Valve\" { \"Steam\" { \"secret\" \"1\" } } } }",
        ] {
            let error = format!("{:#}", set(text, Some("A"), &["1"]).unwrap_err());
            assert!(!error.contains("secret"), "{error}");
        }
    }

    #[test]
    fn read_the_name_of_a_build() {
        let text = "\"compatibilitytools\"\n{\n  \"compat_tools\"\n  {\n    \"GE-1\" // Internal name\n    {\n      \"install_path\" \".\"\n    }\n  }\n}\n";
        assert_eq!(tool_name(text).as_deref(), Some("GE-1"));
        assert_eq!(tool_name("x"), None);
    }
}

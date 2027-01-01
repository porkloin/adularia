//! Choose the GPU devices of a new server.
use adularia_helper::gpu::{DEVICE, Hardware, check_cdi, detect};
use anyhow::{Context, Result, bail};
use std::{env, path::Path};

fn select(hw: &Hardware, choice: &str) -> Result<bool> {
    match choice {
        "auto" => Ok(hw.nvidia && !hw.mesa),
        "nvidia" => Ok(true),
        "mesa" => Ok(false),
        _ => bail!("ADULARIA_GPU must be auto, mesa or nvidia"),
    }
}

pub fn configure(data: Vec<u8>) -> Result<Vec<u8>> {
    let hw = detect(Path::new("/sys/bus/pci/devices"))?;
    let choice = env::var_os("ADULARIA_GPU").unwrap_or_else(|| "auto".into());
    if !select(&hw, choice.to_str().context("invalid ADULARIA_GPU")?)? {
        return Ok(data);
    }
    check_cdi()?;
    let unit = String::from_utf8(data)?;
    let (before, after) = unit
        .split_once("\n# GPU, plus virtual input.")
        .and_then(|(before, rest)| {
            Some((before, rest.split_once("\nVolume=/dev/uhid:/dev/uhid\n")?.1))
        })
        .context("missing devices in the bundled game Quadlet")?;
    println!("Experimental NVIDIA support: requesting {DEVICE} via Podman CDI");
    // CDI adds its devices to the container's own /dev, so these servers cannot use the host's folder.
    println!("Native Steam Controller support is not available with NVIDIA yet");
    Ok(format!(
        "{before}\n# GPU, plus virtual input. /dev/input is a folder because Moonshine creates gamepads at runtime.\n\
         AddDevice={DEVICE}\nAddDevice=/dev/uinput\nAddDevice=/dev/uhid\n{after}"
    )
    .into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn automatic_selection_only_uses_nvidia_for_display_devices() {
        let dir = tempfile::tempdir().unwrap();
        let add = |id: &str, class: &str, vendor: &str| {
            let dev = dir.path().join(id);
            fs::create_dir_all(&dev).unwrap();
            fs::write(dev.join("class"), class).unwrap();
            fs::write(dev.join("vendor"), vendor).unwrap();
        };
        add("audio", "0x040300", "0x10de");
        assert!(!select(&detect(dir.path()).unwrap(), "auto").unwrap());
        add("gpu", "0x030200", "0x10de\n");
        let hw = detect(dir.path()).unwrap();
        assert!(select(&hw, "auto").unwrap());
        assert!(!select(&hw, "mesa").unwrap());
        for vendor in ["0x8086", "0x1002"] {
            add("integrated", "0x030000", vendor);
            let hw = detect(dir.path()).unwrap();
            assert!(!select(&hw, "auto").unwrap());
            assert!(select(&hw, "nvidia").unwrap());
            assert!(select(&hw, "invalid").is_err());
        }
    }
}

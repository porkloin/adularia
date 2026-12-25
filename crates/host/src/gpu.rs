//! The host supplies NVIDIA driver libraries through CDI, not the image.
use anyhow::{Context, Result, bail, ensure};
use std::{env, fs, path::Path, process::Command};

const DEVICE: &str = "nvidia.com/gpu=all";

#[derive(Default)]
struct Hardware {
    nvidia: bool,
    mesa: bool,
}

fn detect(pci: &Path) -> Result<Hardware> {
    let mut hw = Hardware::default();
    if !pci.exists() {
        return Ok(hw);
    }
    for entry in fs::read_dir(pci)? {
        let path = entry?.path();
        let class = fs::read_to_string(path.join("class")).unwrap_or_default();
        if !class.starts_with("0x03") {
            continue;
        }
        match fs::read_to_string(path.join("vendor"))
            .unwrap_or_default()
            .trim()
        {
            "0x10de" => hw.nvidia = true,
            "0x1002" | "0x8086" => hw.mesa = true,
            _ => {}
        }
    }
    Ok(hw)
}

fn select(hw: &Hardware, choice: &str) -> Result<bool> {
    match choice {
        "auto" => Ok(hw.nvidia && !hw.mesa),
        "nvidia" => Ok(true),
        "mesa" => Ok(false),
        _ => bail!("ADULARIA_GPU must be auto, mesa or nvidia"),
    }
}

fn check_cdi() -> Result<()> {
    let out = Command::new("nvidia-ctk")
        .args(["cdi", "list"])
        .output()
        .context("install NVIDIA Container Toolkit and run nvidia-ctk cdi list")?;
    ensure!(
        out.status.success()
            && String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|l| l.trim() == DEVICE),
        "missing {DEVICE}. Check the NVIDIA driver and refresh the toolkit CDI specification with nvidia-cdi-refresh.service"
    );
    Ok(())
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

pub fn doctor() -> Result<()> {
    let hw = detect(Path::new("/sys/bus/pci/devices"))?;
    if !hw.nvidia {
        return Ok(());
    }
    let check = || -> Result<()> {
        ensure!(
            Path::new("/dev/nvidiactl").exists(),
            "missing /dev/nvidiactl. Check the NVIDIA host driver"
        );
        check_cdi()?;
        if let Ok(cache) = Command::new("ldconfig").arg("-p").output()
            && cache.status.success()
            && !String::from_utf8_lossy(&cache.stdout).lines().any(|line| {
                line.trim_start().starts_with("libGLX_nvidia.so.0 ") && !line.contains("x86-64")
            })
        {
            eprintln!(
                "No 32-bit NVIDIA GLX library found in the host loader cache. Check multilib driver support for Steam."
            );
        }
        println!(
            "NVIDIA control device and {DEVICE} CDI entry present. Vulkan encoding is untested."
        );
        Ok(())
    };
    match check() {
        Err(err) if hw.mesa => {
            eprintln!(
                "Optional NVIDIA GPU unavailable: {err:#}. Server creation defaults to Mesa on mixed systems."
            );
            Ok(())
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

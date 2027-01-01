//! The host supplies NVIDIA driver libraries through CDI, not the image.
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

pub const DEVICE: &str = "nvidia.com/gpu=all";

#[derive(Default)]
pub struct Hardware {
    pub nvidia: bool,
    pub mesa: bool,
}

pub fn detect(pci: &Path) -> Result<Hardware> {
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

pub fn check_cdi() -> Result<()> {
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

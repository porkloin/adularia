<p align="center">
  <img src="docs/moon.svg" width="384" alt="Three moons above ADULARIA">
</p>

Run multiple container-isolated [Moonshine](https://github.com/hgaiser/moonshine) game streaming servers on Linux with rootless Podman.

## Prerequisites

- Linux x86-64 with systemd, sudo and rootless Podman 5.4+. Install any missing packages for your distro.
  - **Fedora 44** (SELinux) `sudo dnf install curl tar podman passt skopeo nftables iproute shadow-utils container-selinux policycoreutils libselinux-utils`
  - **Ubuntu 26.04** (AppArmor) `sudo apt install curl tar podman passt skopeo nftables iproute2 uidmap apparmor`
- AMD RDNA 2+ or Intel Arc with Vulkan video encoding and working GPU drivers
  - NVIDIA RTX with 32-bit driver libraries and NVIDIA Container Toolkit 1.20.3+ (experimental, untested, [open an issue](https://github.com/porkloin/adularia/issues/new) if you try it)
- [Moonlight](https://moonlight-stream.org/) 6.0+
- Controllers: ordinary Moonlight gamepads work on every supported host. Two features depend on it:
  - **Steam Input** (layouts, remapping) needs SELinux. Without it, as on Ubuntu, games do not see the controllers Steam creates.
  - **Native Steam Controller** (Steam Deck through [Nightjar](https://github.com/RamazanKara/nightjar)) needs AMD or Intel graphics. On NVIDIA, choose another controller type in the client.
- Optional for remote play and the web UI: a [Tailscale tailnet](https://tailscale.com/pricing) (free for personal use)

## Quick start

### 1. Install and create a host

```bash
# Install Adularia as your regular user. Host setup asks for sudo.
# sudo is only required to install the CLI and configure the host. Containers run rootless.
curl -fsSL https://raw.githubusercontent.com/porkloin/adularia/main/install.sh | sh

# Create and start your first server.
adularia add bigbrother

# Optional: install other software in your home directory so it survives updates.
adularia shell --id bigbrother
```

> [!NOTE]
> Steam installs on first launch. You may see a black screen for about 30 seconds while it downloads.

### 2. Pair Moonlight

```bash
# Show the addresses to add in Moonlight.
adularia info

# Replace 1234 with the PIN Moonlight shows.
adularia pair 1234
```

You may need to allow the streaming ports through your firewall.

For remote play and the web UI, run `adularia tailscale` and follow the login link. Then add the Tailscale host from `adularia info` in Moonlight.

### 3. Import games you already have

```bash
# Quit desktop Steam and end the stream first.
adularia mount "$HOME/.local/share/Steam/steamapps/common" --id bigbrother
adularia restart --id bigbrother
```

### 4. Add another server

```bash
# This one has its own Steam login and library, on the same GPU.
adularia add littlebrother
adularia info --id littlebrother
```

### 5. Update

```bash
# Update the CLI and all servers.
adularia update
```

If a release changes the host setup, this stops before touching any server. Run the installer from step 1 again, then repeat it.

See [docs/usage.md](docs/usage.md) for Proton versions, pairing and web settings, removing servers and development builds, and [host/README.md](host/README.md) for what the installer sets up.

## Isolation + trust

| Layer | What it protects | What stays accessible |
| --- | --- | --- |
| Rootless Podman | Container users map to unprivileged host IDs. The container root filesystem is read-only. | Servers share the kernel, GPU, virtual input devices and UID mapping. There are no default resource limits. |
| Bubblewrap | Moonshine provides app sandboxing through Bubblewrap. | Apps can read that server’s Steam credentials and Moonshine keys. |
| Storage | Each server gets its own home and library. Imported games use a private copy. | Games can change their own copies and saved data. |
| Gateway | Filters private IPv4 destinations and blocks IPv6 forwarding. | Client replies, gateway DNS and public TCP/UDP, including proxies. |
| Pairing | `adularia pairing off` blocks new Moonlight pairings. | Paired clients keep access. Use `adularia pairing on` to add another device. |

- The [installer](install.sh) verifies the image against the [Cosign public key](cosign.pub) before running it.
- Keep the host’s `adularia` account out of the `input` group to protect physical input devices.

## Roadmap

- Set each server’s share of CPU and GPU time by percentage.

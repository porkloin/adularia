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

### 2. Pair a client and choose remote access settings

```bash
# Show Moonlight addresses and any available web URLs.
adularia info

# For LAN play, allow the streaming ports through your firewall if needed.
# Add a listed host in Moonlight, then replace 1234 with its PIN.
adularia pair 1234

# Optional: follow the login link for remote play and the web UI.
adularia tailscale

# Add the Tailscale host in Moonlight. If prompted, pair again in the web UI.
adularia info

# Optional: block new pairings once all your devices are connected.
adularia pairing off --id bigbrother
```

### 3. Import existing game downloads from the host

```bash
# Quit desktop Steam and end the stream. Steam detects installed games on restart.
adularia mount "$HOME/.local/share/Steam/steamapps/common" --id bigbrother
adularia restart --id bigbrother
```

### 4. Install other Proton versions

```bash
# Get the newest GE-Proton. Other sources: cachyos and dw (DW-Proton).
adularia proton add ge --id bigbrother

# Or choose a version.
adularia proton list ge --id bigbrother
adularia proton add ge GE-Proton11-19 --id bigbrother

# See what is installed, and remove one.
adularia proton list --id bigbrother
adularia proton remove NAME --id bigbrother
```

Restart Steam, then select the version in the game's **Properties > Compatibility**, or use it for every Windows game:

```bash
# Quit Steam first. Games where you chose another version keep it. Run this again after installing games.
adularia proton default NAME --id bigbrother

# Let Steam choose again.
adularia proton default off --id bigbrother

# Set variables for all games, see them, and remove one. They apply the next time Steam starts.
adularia proton env set PROTON_FSR4_UPGRADE=1 PROTON_FSR4_INDICATOR=1 --id bigbrother
adularia proton env --id bigbrother
adularia proton env unset PROTON_FSR4_INDICATOR --id bigbrother
```

Servers run Steam in its Steam Deck mode, where Valve's choice for a game beats the default in Steam's settings.

### 5. Set up and secure a second streaming container

```bash
# Create a second server with a separate Steam login and library on the same GPU.
adularia add littlebrother

# Give the second server its own Tailscale node.
adularia tailscale --id littlebrother

# Show the second server’s connection details.
adularia info --id littlebrother

# Turn off the second server’s web UI.
adularia web off --id littlebrother
```

### 6. Restart, stop or clean up

```bash
# Restart the second server.
adularia restart --id littlebrother

# Stop it and start it again.
adularia stop --id littlebrother && sleep 5 && adularia start --id littlebrother

# Rename the CLI instance. This stops it and keeps the Moonshine display name.
adularia rename arcade --id littlebrother

# Remove the second server. Its games, settings and logins stay on disk.
adularia delete --id arcade
```

### 7. Updates and versions

`latest` tracks signed releases. `edge` tracks development builds of Adularia and Moonshine.

```bash
# Show the CLI version and the selected and running image digests.
adularia version

# Update the CLI and all servers. If a release changes the host setup, this stops before
# touching any server. Run the installer from step 1 again, then repeat it.
adularia update

# Try Moonshine development builds on the first server. Use latest to switch back.
adularia tag edge --id bigbrother
```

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

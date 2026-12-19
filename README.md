<p align="center">
  <img src="docs/moon.svg" width="384" alt="Three moons above ADULARIA">
</p>

Run one or more container-isolated [Moonshine](https://github.com/hgaiser/moonshine)
game streaming servers for trusted players on Linux with rootless Podman.

## Prerequisites

- Linux x86-64 with systemd, sudo and rootless Podman 5.4+. Install any missing packages for your distro.
  - **Fedora 44** (SELinux) `sudo dnf install podman passt skopeo nftables iproute shadow-utils container-selinux policycoreutils libselinux-utils`
  - **Ubuntu 26.04** (AppArmor) `sudo apt install podman passt skopeo nftables iproute2 uidmap apparmor`
- AMD RDNA 2+ or Intel Arc with Vulkan video encoding and working GPU drivers
  - NVIDIA RTX with 32-bit driver libraries and NVIDIA Container Toolkit 1.20.3+ (experimental, untested, [open an issue](https://github.com/porkloin/adularia/issues/new) if you try it)
- [Moonlight](https://moonlight-stream.org/) 6.0+
- Optional for remote play and the web UI: a [Tailscale tailnet](https://tailscale.com/pricing) (free for personal use)

## Quick start

Run these commands as your regular user in an empty directory. `quickstart` uses sudo to install the CLI, configure virtual input and set up SELinux or AppArmor. No manual Quadlet or policy edits are needed.

### 1. Install and create a host

For optional image verification, download [cosign.pub](cosign.pub) to this directory first.

```bash
# Pull the container image.
image=ghcr.io/porkloin/adularia:latest && podman pull "$image"

# Optional verification with Cosign and the repository’s cosign.pub.
cosign verify --key ./cosign.pub "$(podman image inspect --format '{{index .RepoDigests 0}}' "$image")"

# Install the CLI and host tools for rootless Quadlets.
podman container runlabel install "$image" | tar -xz && \
  PATH="$PWD/adularia/host:$PATH" adularia quickstart

# Create and start your first server.
adularia add bigbrother

# Install Steam.
adularia application add steam
```

> [!NOTE]
> The first time you launch Steam on a new server, you may see a black screen for up to 30 seconds.

For other software, use `adularia shell --id bigbrother`. Install into your home directory to keep it across updates.

### 2. Pair a client and choose remote access settings

> [!WARNING]
> Anyone with web UI access can run commands without Moonlight pairing.
> Enable HTTPS on your tailnet and restrict panel access to trusted clients.
> Run `adularia web off` before Tailscale login to skip the panel.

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
# Quit desktop Steam and import your games. In Steam, add /libraries/main under Settings → Storage.
adularia mount "$HOME/.local/share/Steam/steamapps/common" && adularia restart --id bigbrother
```

### 4. Set up and secure a second streaming container

```bash
# Create a second server with a separate Steam login and library on the same GPU.
adularia add littlebrother
adularia application add steam --id littlebrother

# Give the second server its own Tailscale node.
adularia tailscale --id littlebrother

# Show the second server’s connection details.
adularia info --id littlebrother

# Turn off the second server’s web UI.
adularia web off --id littlebrother
```

### 5. Restart, stop or clean up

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

### 6. Updates and versions

`latest` tracks signed releases. `edge` tracks development builds of Adularia and Moonshine.

```bash
# Show the CLI version and the selected and running image digests.
adularia version

# Update the CLI and all servers.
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

- Keep the host’s `adularia` account out of the `input` group to protect physical input devices.

## Roadmap

- Set each server’s share of CPU and GPU time by percentage.

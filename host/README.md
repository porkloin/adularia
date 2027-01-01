# Host setup

Follow the [quick start](../README.md#quick-start) as a regular user.
You need systemd, cgroup v2, Podman 5.4+ with pasta supporting `--no-splice`, `setpriv`, `getent`,
`ip`, `nft`, `nsenter`, `sysctl`, and kernel support for `uinput` and `uhid`.
Check that both `/etc/subuid` and `/etc/subgid` allocate your user at least 65,536 IDs.

The installer records the Quadlet owner in `/etc/adularia/host.conf`, enables
lingering for boot startup and configures Podman to require signed Adularia images.
It creates a non-login `adularia` account for virtual input devices and installs
boot and udev rules. On SELinux hosts it also installs a policy module and enables
`container_manage_cgroup` system-wide.
At boot it raises `fs.inotify.max_user_instances` to 1024 if it is lower.

Steam Input makes its own controllers on the host. On SELinux hosts, a small root
service labels each one so only the server that made it can open it. Elsewhere the
servers cannot be kept apart, so games do not get Steam Input's controllers.

Servers use `/dev/adularia` as their `/dev`. The host setup creates it at boot with a few
basic devices, and a second service adds the `hidraw` nodes of Moonshine's own
controllers while they exist. Native Steam Controllers need it.

## Hosts with a desktop

The host's own keyboards, mice and controllers stay out of the servers. What the servers
create stays off the desktop: udev puts it on a separate seat, `seat-adularia`, and silences
the virtual keyboards and mice that Steam makes there. While a server runs, udev asks
a root service, `adularia-origin`, who made each virtual input device. Desktop Steam keeps working.
Bluetooth keyboards and controllers share `/dev/uhid` with the servers, so the host's Bluetooth service keeps its access to it.

Moonshine's microphone port is not forwarded.

## Existing servers

Install new host files before updating servers from 0.2.0 or earlier: run the
[installer](../README.md#1-install-and-create-a-host) again, then `adularia update`.
It keeps servers, data and settings. `adularia update --id NAME` in 0.1.0 does not check this.

Servers created by 0.1.0 keep working, without native Steam Controllers. To add them on AMD
or Intel graphics, save this as `~/.config/containers/systemd/NAME.container.d/devices.conf`:

```ini
[Container]
# Clear the device list from the original Quadlet.
AddDevice=
Volume=/dev/adularia:/dev:ro
Mount=type=devpts,destination=/dev/pts
Volume=/dev/dri:/dev/dri
Volume=/dev/uinput:/dev/uinput
Volume=/dev/uhid:/dev/uhid
```

Then run `systemctl --user daemon-reload` and `adularia restart --id NAME`. Remove the file
to go back. Do not use it on NVIDIA servers.

## Ubuntu and AppArmor

On hosts that restrict unprivileged user namespaces, install the `apparmor` package
and run `adularia quickstart`. The installer loads `/etc/apparmor.d/adularia-game`.
It applies to the image’s `/usr/libexec/adularia/init` and its children so Moonshine
and Steam can create nested sandboxes. The host-wide restriction stays enabled.

Check it with `sudo adularia doctor`.

## NVIDIA

Install the NVIDIA driver with 32-bit graphics libraries for Steam and the
[NVIDIA Container Toolkit](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/cdi-support.html).
Use [1.20.3 or newer](https://docs.nvidia.com/datacenter/cloud-native/container-toolkit/latest/release-notes.html)
for rootless containers. Check that `nvidia-ctk cdi list` includes `nvidia.com/gpu=all`.

On NVIDIA-only systems, server creation requests all NVIDIA GPUs through CDI.
With AMD or Intel graphics present, server creation defaults to Mesa. To choose
NVIDIA for a new server, run `ADULARIA_GPU=nvidia adularia add bigbrother`.
Use `ADULARIA_GPU=mesa` to skip NVIDIA detection.

For manually maintained Quadlets, replace the `/dev/adularia`, `/dev/dri`, `/dev/uinput`
and `/dev/uhid` volumes in each gaming Quadlet with `AddDevice=nvidia.com/gpu=all`,
`AddDevice=/dev/uinput` and `AddDevice=/dev/uhid`. These servers do not get native
Steam Controller support yet: choose another controller type in the client.
Keep SELinux confinement enabled. Run `sudo adularia doctor` to check the host driver
and CDI registration.

## Maintenance

Root runs a small program of its own, `/var/lib/adularia/adularia-host-setup`, for the boot setup and the devices.
Your commands run from `~/.local/lib/adularia/adularia`. `/usr/local/bin/adularia` starts either one.
Run `sudo adularia doctor` to check setup.

On image-based systems such as Bazzite and Silverblue, Easy Anti-Cheat's Linux version makes
`/usr/local` read-only and hides its contents. Servers keep working. If the `adularia` command
is gone, run the [installer](../README.md#1-install-and-create-a-host) again: it links the command from `~/.local/bin`.
`sudo` does not look there, so use `sudo ~/.local/bin/adularia doctor`.
`pair` and `mount` detect running servers using the published image and matching pod
and container names. Pass `--id NAME` to select one.

Older mounts and permissions granted by `share-library` can still allow host writes.
Review the existing Quadlet, its drop-ins and library ACLs before upgrading.

**Updates.** Run `adularia update` as your regular user. Use `update --id NAME` for one server or `update-cli` for the CLI alone.
Updates fetch signed images by digest. The CLI stays on `latest`. Server updates pin the game and its optional
web relay in `90-adularia-image.conf`. Only running containers on an older image
restart. If a restart fails, the updater attempts to restore that unit's previous
selection. Completed updates stay in place.

Update commands leave Tailscale and base Quadlets alone.

**Host updates without sudo.** Some releases change the files that root owns. `adularia update` passes them to a root
service, `adularia-update`, which installs them only if Adularia's release key signed them and they are newer than the
installed ones. It answers only the Quadlet owner and has no network access. To approve these updates with sudo
instead, add this line to `/etc/adularia/host.conf`:

```ini
UPDATES=sudo
```

Local builds are not signed, so they ask for sudo. Updating from 0.4.0 or earlier asks for it one last time.

**Remove.** Stop the pods, remove their user Quadlets and run
`systemctl --user daemon-reload`. Run `sudo adularia uninstall`
and reboot. Data, library permissions, the account,
`host.conf`, signature trust, lingering and `~/.local/lib/adularia` remain. For image-managed installs,
remove the integration from the image instead.

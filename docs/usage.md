# Usage

These examples use the servers from the [quick start](../README.md#quick-start). `--id` picks the server.

## Proton versions

```bash
# Install the newest GE-Proton. Other sources: cachyos and dw (DW-Proton).
adularia proton add ge --id bigbrother

# Or choose a version.
adularia proton list ge --id bigbrother
adularia proton add ge GE-Proton11-19 --id bigbrother

# See what's installed, and remove one.
adularia proton list --id bigbrother
adularia proton remove NAME --id bigbrother
```

Restart Steam, then pick the version in the game's **Properties > Compatibility**.

To use one version for every Windows game, quit Steam and set a default. Games where you chose another version keep it. Run this again after installing games.

```bash
adularia proton default NAME --id bigbrother

# Let Steam choose again.
adularia proton default off --id bigbrother
```

This is needed because servers run Steam in its Steam Deck mode, where Valve's choice for a game beats the default in Steam's settings.

## Variables for all games

These apply the next time Steam starts.

```bash
adularia proton env set PROTON_FSR4_UPGRADE=1 PROTON_FSR4_INDICATOR=1 --id bigbrother
adularia proton env --id bigbrother
adularia proton env unset PROTON_FSR4_INDICATOR --id bigbrother
```

## Pairing and remote access

```bash
# Block new pairings once your devices are connected.
adularia pairing off --id bigbrother

# Give the second server its own Tailscale node.
adularia tailscale --id littlebrother

# Turn off its web UI.
adularia web off --id littlebrother
```

A Tailscale host may ask you to pair again. You can do that in the web UI.

## Managing servers

```bash
adularia restart --id littlebrother
adularia stop --id littlebrother
adularia start --id littlebrother

# This stops the server, and keeps its name in Moonlight.
adularia rename arcade --id littlebrother

# Games, settings and logins stay on disk.
adularia delete --id arcade
```

## Versions

```bash
# Show the CLI version and each server's image.
adularia version

# Try development builds of Adularia and Moonshine. Use latest to switch back.
adularia tag edge --id bigbrother
```

`latest` tracks signed releases.

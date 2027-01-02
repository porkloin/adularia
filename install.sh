#!/bin/sh
set -eu

main() {
    check_host
    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    repo=ghcr.io/porkloin/adularia
    pull_signed_image
    extract_installer

    # Only quickstart invokes sudo, to install the CLI and configure the host.
    "$tmp/adularia/host/adularia-host" quickstart
    link_command
    adularia --help >/dev/null
}

# Host setup links /usr/local/bin/adularia. That folder may be read-only, or not on PATH.
link_command() {
    [ "$(command -v adularia || :)" != /usr/local/bin/adularia ] || return 0
    target=/var/lib/adularia/adularia-host-setup
    [ -x "$target" ] || target=/usr/local/bin/adularia
    mkdir -p "$HOME/.local/bin"
    ln -sfT "$target" "$HOME/.local/bin/adularia"
    echo "Linked $HOME/.local/bin/adularia"
    case ":$PATH:" in
        *:"$HOME/.local/bin":*) ;;
        *) fail "Installed. Add $HOME/.local/bin to PATH to use the adularia command." ;;
    esac
}

fail() { echo "$*" >&2; exit 1; }

check_host() {
    [ "$(id -u)" != 0 ] || fail "Run as your regular user."
    for tool in podman skopeo tar sudo; do
        command -v "$tool" >/dev/null || fail "Install $tool first."
    done

    cli=$HOME/.local/bin/adularia
    if [ -e "$cli" ] || [ -L "$cli" ]; then
        case "$(readlink "$cli")" in
            /usr/local/bin/adularia|/var/lib/adularia/adularia-host-setup) ;;
            *) fail "Refusing to replace $cli." ;;
        esac
    fi
    current=$(command -v adularia || :)
    case "$current" in
        ''|/usr/local/bin/adularia|"$cli") ;;
        *) fail "Another adularia is on PATH at $current." ;;
    esac
}

extract_installer() {
    # Run the exact image Skopeo verified, even if latest changes.
    podman run --rm --pull=never --network=none --read-only --cap-drop=all \
        --security-opt=no-new-privileges --entrypoint=adularia-host-bundle \
        "$repo@$(cat "$tmp/digest")" >"$tmp/bundle.tar.gz"
    tar -xzf "$tmp/bundle.tar.gz" -C "$tmp" adularia/host
}

pull_signed_image() {
    # The first pull needs its own trust policy. Host setup installs the permanent one.
    cat >"$tmp/key" <<'KEY'
-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEc8jN3hoWML1qEcIop8dp4EMaQTRY
u1y/kK1iFUfqSgrEaxQWgDhUGryVywqOsJm2XhHkyDvLiUkW7CfxTdX0Fg==
-----END PUBLIC KEY-----
KEY
    cat >"$tmp/registry.yaml" <<REGISTRY
docker:
  $repo:
    use-sigstore-attachments: true
REGISTRY
    cat >"$tmp/policy.json" <<POLICY
{
  "default": [{"type": "reject"}],
  "transports": {"docker": {"$repo": [{
    "type": "sigstoreSigned",
    "keyData": "$(base64 -w0 "$tmp/key")",
    "signedIdentity": {"type": "matchRepository"}
  }]}}
}
POLICY
    echo "Downloading and verifying $repo:latest"
    # Ubuntu lets Podman create a user namespace, but not Skopeo.
    podman unshare skopeo --registries.d "$tmp" --policy "$tmp/policy.json" copy --quiet \
        --digestfile "$tmp/digest" "docker://$repo:latest" "containers-storage:$repo:latest"
}

main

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
    "$tmp/adularia-host" quickstart
    if [ "$cli" = "$HOME/.local/bin/adularia" ] && [ ! -L "$cli" ]; then
        mkdir -p "$HOME/.local/bin"
        ln -sT /usr/local/bin/adularia "$cli"
    fi
    adularia --help >/dev/null
}

fail() { echo "$*" >&2; exit 1; }

check_host() {
    [ "$(id -u)" != 0 ] || fail "Run as your regular user."
    for tool in podman skopeo tar sudo; do
        command -v "$tool" >/dev/null || fail "Install $tool first."
    done

    case ":$PATH:" in
        *:/usr/local/bin:*) cli=/usr/local/bin/adularia ;;
        *:"$HOME/.local/bin":*) cli=$HOME/.local/bin/adularia ;;
        *) fail 'Add /usr/local/bin to PATH and run the installer again.' ;;
    esac
    if [ "$cli" = "$HOME/.local/bin/adularia" ] && { [ -e "$cli" ] || [ -L "$cli" ]; }; then
        [ "$(readlink "$cli")" = /usr/local/bin/adularia ] || fail "Refusing to replace $cli."
    fi
    current=$(command -v adularia || :)
    [ -z "$current" ] || [ "$current" = "$cli" ] || fail "Another adularia is on PATH at $current."
}

extract_installer() {
    # Run the exact image Skopeo verified, even if latest changes.
    podman run --rm --pull=never --network=none --read-only --cap-drop=all \
        --security-opt=no-new-privileges --entrypoint=adularia-host-bundle \
        "$repo@$(cat "$tmp/digest")" >"$tmp/bundle.tar.gz"
    tar -xzOf "$tmp/bundle.tar.gz" adularia/host/adularia-host >"$tmp/adularia-host"
    chmod 700 "$tmp/adularia-host"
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
    skopeo --registries.d "$tmp" --policy "$tmp/policy.json" copy --quiet \
        --digestfile "$tmp/digest" "docker://$repo:latest" "containers-storage:$repo:latest"
}

main

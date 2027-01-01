#!/bin/sh
# Sign the root-owned helper in IMAGE, so that installed hosts take it without sudo. Adds the signature as a layer.
# Takes the key from COSIGN_PRIVATE_KEY and COSIGN_PASSWORD, and checks the result with PUBLIC_KEY.
set -eu
image=$1
public=$2
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
podman run --rm --network none --entrypoint adularia-host-bundle "$image" |
    tar -xz -C "$dir" adularia/host/adularia-host-setup adularia/host/revision
host=$dir/adularia/host
# The same text as statement() in crates/helper/src/updates.rs.
printf 'adularia host helper\nrevision %s\nsha256 %s\n' "$(cut -d' ' -f1 "$host/revision")" \
    "$(sha256sum "$host/adularia-host-setup" | cut -d' ' -f1)" >"$dir/statement"
# No transparency log: hosts check the signature offline.
cosign sign-blob -y --tlog-upload=false \
    --key env://COSIGN_PRIVATE_KEY --output-signature "$dir/sig" "$dir/statement"
base64 -d "$dir/sig" >"$dir/der"
openssl dgst -sha256 -verify "$public" -signature "$dir/der" "$dir/statement"
printf 'FROM %s\nCOPY --chmod=0644 sig /usr/share/adularia-host-setup.sig\n' "$image" >"$dir/Containerfile"
podman build --pull=never -t "$image" "$dir"

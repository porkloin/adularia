image := "localhost/adularia:dev"

# Build the app container locally.
build:
    podman build -t {{image}} .

# Run in the foreground with ./dev-home.
run: build
    cargo build --locked -p adularia-host
    cargo run --locked -p adularia-checks -- dev {{image}}

# No GPU, input devices or published ports.
test-isolation: build
    cargo run --locked -p adularia-checks -- isolation {{image}}

# Moonshine's own health check, inside the running container.
health:
    podman exec -u gamer adularia bash -lc 'XDG_RUNTIME_DIR=/run/user/1000 moonshine healthcheck'

# Submit a Moonlight pairing PIN (run before or after starting the pairing in Moonlight; it goes to the
# pairing request that waits for one; with several waiting, pass the device's unique ID too).
pair PIN:
    podman exec adularia adularia-pair {{quote(PIN)}}

# Follow Moonshine's log. (Not --user-unit: with no system manager, journald files the unit's
# output under _SYSTEMD_UNIT, and the syslog identifier is the wrapper script's name.)
logs:
    podman exec adularia journalctl -f -t start-moonshine.sh

# Pairing end-to-end test: throwaway container + gamestream-test-client instances.
# Uses ports 2898x by default (ADULARIA_TEST_PORT overrides the HTTP port).
test-pair: build
    cargo run --locked -p adularia-checks -- pairing {{image}}

# Exercise rootless gateway startup and loss without gaming devices.
test-gateway:
    cargo test --locked -p adularia-host --test gateway -- --ignored

# Optional Tailscale sidecar (install quadlet/adularia-tailscale.container first; see README.md).
# Start/stop it:
ts-up:
    systemctl --user start adularia-tailscale.service
ts-down:
    systemctl --user stop adularia-tailscale.service
# One-time tailnet auth (prints the login URL):
ts-login:
    podman exec -it adularia-tailscale tailscale login
ts-status:
    podman exec adularia-tailscale tailscale status

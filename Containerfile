# adularia: headless gaming as an app container.
# Moonshine streams Steam (Big Picture + scanned games) to Moonlight clients. No display, no desktop.
#
ARG FEDORA_VERSION=44
ARG MOONSHINE_CHANNEL=release
FROM registry.fedoraproject.org/fedora:${FEDORA_VERSION} AS moonshine-release
ARG MOONSHINE_VERSION=0.23.0
ARG MOONSHINE_SHA256=bf9dbe46cd18a808cc5e5925e9cb2bbeef4ecd1cce824d70b2dc1f612415d5c5
RUN curl -fsSL -o /moonshine.rpm \
        "https://github.com/hgaiser/moonshine/releases/download/v${MOONSHINE_VERSION}/moonshine-${MOONSHINE_VERSION}-1.x86_64.rpm" && \
    echo "${MOONSHINE_SHA256}  /moonshine.rpm" | sha256sum -c -

# Build the upstream RPM at the commit resolved by CI.
FROM registry.fedoraproject.org/fedora:${FEDORA_VERSION} AS moonshine-edge
ARG MOONSHINE_REF=main
ARG NFPM_VERSION=2.47.0
ARG NFPM_SHA256=0660ca602b2d2d2ae4781a06c692b3eeb9d437ffea05b831d76e41f4a3188783
RUN --mount=type=cache,dst=/var/cache/libdnf5 \
    dnf5 config-manager setopt keepcache=1 && \
    dnf5 -y --setopt=install_weak_deps=False install \
        git cargo rust clang clang-devel gcc gcc-c++ cmake pkgconf jq patchelf \
        libcxx-devel libcxxabi-devel libdrm-devel libevdev-devel mesa-libgbm-devel opus-devel \
        wayland-devel libxkbcommon-devel pipewire-devel && \
    curl -fsSL -o /tmp/nfpm.tar.gz \
        "https://github.com/goreleaser/nfpm/releases/download/v${NFPM_VERSION}/nfpm_${NFPM_VERSION}_Linux_x86_64.tar.gz" && \
    echo "${NFPM_SHA256}  /tmp/nfpm.tar.gz" | sha256sum -c - && \
    tar -xzf /tmp/nfpm.tar.gz -C /usr/local/bin nfpm && \
    rm /tmp/nfpm.tar.gz
WORKDIR /src
RUN --mount=type=cache,dst=/root/.cargo/registry \
    --mount=type=cache,dst=/root/.cargo/git \
    git init -q . && \
    git fetch -q --depth 1 https://github.com/hgaiser/moonshine.git "${MOONSHINE_REF}" && \
    git checkout -q FETCH_HEAD && \
    version="$(cargo metadata --format-version 1 --no-deps --locked | jq -r '.packages[] | select(.name == "moonshine") | .version')+git$(git rev-parse --short=7 HEAD)" && \
    cargo build --release --locked && \
    DESTDIR=./target/wsi-stage ./dist/install-wsi.sh && \
    strip ./target/release/moonshine ./target/wsi-stage/usr/lib/ferriscope/libferriscope_wsi.so && \
    VERSION="${version}" nfpm package --config nfpm.yaml --packager rpm --target /moonshine.rpm && \
    rm -rf target

FROM moonshine-${MOONSHINE_CHANNEL} AS moonshine

# Build static binaries. The administration tool is distributed only in the host archive.
FROM docker.io/library/rust:1.96-slim-trixie AS builder
WORKDIR /build
RUN rustup target add x86_64-unknown-linux-musl
COPY Cargo.toml Cargo.lock LICENSE cosign.pub ./
COPY crates/ crates/
COPY host/ host/
COPY quadlet/ quadlet/
ARG ADULARIA_REVISION
RUN cargo test --locked --workspace && \
    cargo build --locked --release --target x86_64-unknown-linux-musl --workspace
RUN mkdir -p /bundle/adularia/licenses && \
    cp LICENSE /bundle/adularia/ && \
    cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" /bundle/adularia/licenses/ && \
    cargo run --locked -q -p adularia-checks -- notices > /bundle/adularia/licenses/crates.txt && \
    cp -r host quadlet /bundle/adularia/ && cp cosign.pub /bundle/adularia/host/ && \
    cp target/x86_64-unknown-linux-musl/release/adularia-host /bundle/adularia/host/ && \
    cd /bundle/adularia/host && \
    ln -s adularia-host adularia && ln -s adularia-host install.sh && \
    ln -s adularia-host adularia-host-setup && tar -C /bundle -czf /adularia.tar.gz adularia


FROM builder AS checked
RUN cd target/x86_64-unknown-linux-musl/release && ln -s adularia adularia-session && \
    PATH="$PWD:$PATH" timeout 20 ./adularia-checks session

FROM registry.fedoraproject.org/fedora-minimal:${FEDORA_VERSION}

# Terra supplies the Open Gaming Collective Mesa builds used for Vulkan video.
RUN --mount=type=cache,dst=/var/cache/libdnf5 \
    dnf5 -y install --nogpgcheck \
        --repofrompath 'terra,https://repos.fyralabs.com/terra$releasever' \
        terra-release-mesa

# Multilib pairs need explicit .x86_64: given `foo foo.i686`, dnf5 resolves both to i686.
# Init, session plumbing, audio (Moonshine captures from PipeWire's Pulse server), Mesa and Steam runtime libraries (both architectures).
# bubblewrap: Moonshine (0.20+) runs every application in its own sandbox; the RPM requires it, installed here to keep
# the requirement visible and the layer cache keyed on it.
RUN --mount=type=cache,dst=/var/cache/libdnf5 \
    dnf5 -y --enable-repo=terra-mesa --setopt=terra-mesa.priority=1 --setopt=install_weak_deps=False install \
        catatonit shadow-utils util-linux procps-ng findutils file which xdg-utils \
        glibc-langpack-en default-fonts-core-sans xkeyboard-config dbus-daemon pipewire-alsa \
        systemd \
        systemd-pam \
        dbus-broker \
        bubblewrap \
        pipewire \
        pipewire-pulseaudio \
        wireplumber \
        xorg-x11-server-Xwayland \
        mesa-dri-drivers.x86_64 mesa-dri-drivers.i686 \
        mesa-vulkan-drivers.x86_64 mesa-vulkan-drivers.i686 \
        mesa-libGL.x86_64 mesa-libGL.i686 \
        mesa-libEGL.x86_64 mesa-libEGL.i686 \
        mesa-libgbm \
        libglvnd-opengl.x86_64 libglvnd-opengl.i686 \
        libglvnd-gles.x86_64 libglvnd-gles.i686 \
        egl-wayland.x86_64 egl-wayland.i686 \
        vulkan-loader.x86_64 vulkan-loader.i686 \
        NetworkManager-libnm.x86_64 NetworkManager-libnm.i686 \
        SDL3.x86_64 SDL3.i686 \
        bzip2-libs.x86_64 bzip2-libs.i686 \
        fontconfig.x86_64 fontconfig.i686 \
        libICE.x86_64 libICE.i686 \
        libXext.x86_64 libXext.i686 \
        libXinerama.x86_64 libXinerama.i686 \
        libXtst.x86_64 libXtst.i686 \
        libatomic.x86_64 libatomic.i686 \
        libdrm.x86_64 libdrm.i686 \
        libglvnd-glx.x86_64 libglvnd-glx.i686 \
        libnsl.x86_64 libnsl.i686 \
        libva.x86_64 libva.i686 \
        libvdpau.x86_64 libvdpau.i686 \
        nss.x86_64 nss.i686 \
        openal-soft.x86_64 openal-soft.i686 \
        pipewire-libs.x86_64 pipewire-libs.i686 \
        pulseaudio-libs.x86_64 pulseaudio-libs.i686 \
        binutils tar xz zenity xdg-desktop-portal \
        curl

ARG MOONSHINE_CHANNEL
LABEL org.opencontainers.image.licenses="BSD-2-Clause"
LABEL io.github.porkloin.adularia.moonshine-channel=${MOONSHINE_CHANNEL} io.github.porkloin.adularia.runtime=v2
RUN --mount=type=cache,dst=/var/cache/libdnf5 \
    --mount=type=bind,from=moonshine,src=/moonshine.rpm,dst=/tmp/moonshine.rpm \
    dnf5 -y --setopt=install_weak_deps=False install /tmp/moonshine.rpm

COPY --from=checked /bundle/adularia/LICENSE /usr/share/licenses/adularia/LICENSE
COPY --from=checked /bundle/adularia/licenses/ /usr/share/licenses/adularia/
COPY system_files/ /
COPY --from=checked /build/target/x86_64-unknown-linux-musl/release/adularia /usr/bin/adularia
COPY --from=checked /adularia.tar.gz /usr/share/adularia.tar.gz
# AppArmor attaches to the init executable path. A symlink resolves to the CLI path.
RUN ! rpm -q steam && \
    ln -s /home/gamer/.local/share/adularia/steam/bin_steam.sh /usr/bin/steam && \
    chmod 0600 /usr/share/adularia.tar.gz && mkdir -p /usr/libexec/adularia && \
    ln /usr/bin/adularia /usr/libexec/adularia/init && \
    ln -s adularia /usr/bin/adularia-session && ln -s adularia /usr/bin/adularia-pair && \
    ln -s adularia /usr/bin/adularia-host-bundle
LABEL install="podman run --rm --network=none --entrypoint adularia-host-bundle IMAGE"


# Preserve absolute paths in existing Steam libraries and Proton prefixes.
RUN ln -s /home /var/home && \
    useradd --uid 1000 --create-home --groups input,moonshine gamer && \
    systemctl --global enable moonshine.service pipewire.socket pipewire-pulse.socket wireplumber.service && \
    systemctl --global mask mpris-proxy.service

# The Quadlet supplies a machine ID, read-only root and writable runtime mounts.
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/libexec/catatonit/catatonit", "--", "/usr/libexec/adularia/init"]

# syntax=docker/dockerfile:1

# Thunderhead backend image: the Rust server (`crates/thunderhead` → the
# `thunderhead` binary) on an Ubuntu 26.04 X11/Xfce desktop.
#
#   docker build -t thunderhead-backend:latest ./backend     (or ./build.sh)
#
# Stages:
#   whisper  — whisper.cpp's CPU-only HTTP server (local voice input),
#   builder  — rustup 1.100.0 + `cargo build --release -p thunderhead`,
#   runtime  — the desktop (Xvfb + Xfce), start.sh, the binary at /app/main.
#
# The live binary from `./backend/live-build.sh` is bind-mounted over
# /app/bin (start.sh prefers /app/bin/main over /app/main and restarts only
# the app when its mtime changes).

# whisper.cpp's CPU-only HTTP server (used for local voice input).
FROM ubuntu:26.04 AS whisper
ENV DEBIAN_FRONTEND=noninteractive
RUN rm -f /etc/apt/apt.conf.d/docker-clean \
    && echo 'Binary::apt::APT::Keep-Downloaded-Packages "true";' > /etc/apt/apt.conf.d/keep-cache
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && rm -f /var/cache/apt/archives/*.deb && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    build-essential \
    cmake
ARG WHISPER_CPP_TAG=v1.9.6
RUN curl -4 -fsSL --retry 8 --retry-all-errors --retry-delay 2 --connect-timeout 8 \
      "https://github.com/ggml-org/whisper.cpp/archive/refs/tags/${WHISPER_CPP_TAG}.tar.gz" \
      | tar -xz -C /tmp \
    && mv "/tmp/whisper.cpp-${WHISPER_CPP_TAG#v}" /tmp/whisper.cpp \
    && cmake -S /tmp/whisper.cpp -B /tmp/whisper.cpp/build \
       -DCMAKE_BUILD_TYPE=Release \
       -DWHISPER_BUILD_TESTS=OFF \
       -DBUILD_SHARED_LIBS=OFF \
    && cmake --build /tmp/whisper.cpp/build --target whisper-server -j"$(nproc)" \
    && install -m 0755 /tmp/whisper.cpp/build/bin/whisper-server /usr/local/bin/whisper-server

# The Rust toolchain and build dependencies alone (no source): the
# `live-build` service of docker-compose.dev.yml runs `./live-build.sh
# --watch` in this image with the checkout bind-mounted, so the dev stack
# rebuilds the binary inside Docker.
FROM ubuntu:26.04 AS rustdev
ENV DEBIAN_FRONTEND=noninteractive
RUN rm -f /etc/apt/apt.conf.d/docker-clean \
    && echo 'Binary::apt::APT::Keep-Downloaded-Packages "true";' > /etc/apt/apt.conf.d/keep-cache
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && rm -f /var/cache/apt/archives/*.deb && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    build-essential \
    cmake

# Rust toolchain: pinned to the rustc the backend is built and tested with.
# (1.101.0 segfaults in rustc_privacy::NamePrivacyVisitor::visit_expr while
# compiling the `syn` proc-macro crate — a rustc recursion crash, not ours.)
RUN curl -4 -fsSL --retry 8 --retry-all-errors --retry-delay 2 --connect-timeout 8 \
      https://sh.rustup.rs -o /tmp/rustup-init.sh \
    && sh /tmp/rustup-init.sh -y --profile minimal --default-toolchain 1.100.0 \
    && rm /tmp/rustup-init.sh
ENV PATH=/root/.cargo/bin:$PATH

WORKDIR /src

FROM rustdev AS builder
COPY . .

# The release build of the whole dependency graph (the engine is one large
# crate). `cargo target` lives in a cache mount so rebuilds are incremental;
# the binary is copied out inside the same step to keep it in the layer.
# The version stamp is the build time (pass --build-arg BUILD_TIME=… to
# override; the binary stores it via build.rs — THUNDERHEAD_BUILD_TIME).
ARG BUILD_TIME=
RUN --mount=type=cache,target=/root/.cargo/registry \
    --mount=type=cache,target=/src/target \
    THUNDERHEAD_BUILD_TIME="${BUILD_TIME:-$(date -u +%Y%m%dT%H%M%S)}" \
      cargo build --release -p thunderhead --bin thunderhead \
    && cp target/release/thunderhead /out-thunderhead

# Runtime: the desktop (Xvfb + Xfce), the app binary and its start script.
FROM ubuntu:26.04 AS runtime

ENV DEBIAN_FRONTEND=noninteractive
ENV DISPLAY=:2

RUN rm -f /etc/apt/apt.conf.d/docker-clean \
    && echo 'Binary::apt::APT::Keep-Downloaded-Packages "true";' > /etc/apt/apt.conf.d/keep-cache

# Install X11, XFCE, and runtime dependencies in a single layer
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && rm -f /var/cache/apt/archives/*.deb && apt-get install -y --no-install-recommends \
    ca-certificates \
    libgomp1 \
    dbus-x11 \
    xvfb \
    x11-utils \
    x11-xserver-utils \
    wmctrl \
    xdotool \
    galculator \
    mousepad \
    dmz-cursor-theme \
    xfce4 \
    xfce4-terminal \
    && (apt-get remove -y xfce4-screensaver || true) \
    && apt-get autoremove -y

WORKDIR /app

# Create persistent data directories
# XDG base directories (the container runs as root, HOME=/root):
#   config ~/.config/thunderhead, data ~/.local/share/thunderhead,
#   state ~/.local/state/thunderhead (logs), cache ~/.cache/thunderhead
RUN mkdir -p /root/.config/thunderhead /root/.local/share/thunderhead/artifacts /root/.local/state/thunderhead/logs /root/.cache/thunderhead
ENV XDG_CONFIG_HOME=/root/.config
ENV XDG_DATA_HOME=/root/.local/share
ENV XDG_STATE_HOME=/root/.local/state
ENV XDG_CACHE_HOME=/root/.cache

# Startup script: Xvfb + desktop, then the app under a supervisor that restarts
# only the app when its binary changes or it exits.
COPY start.sh /app/start.sh
RUN chmod +x /app/start.sh

# The compiled Rust backend binary.
COPY --from=builder /out-thunderhead /app/main

# whisper.cpp server for local CPU-only English speech-to-text (voice input)
COPY --from=whisper /usr/local/bin/whisper-server /usr/local/bin/whisper-server

EXPOSE 8080

ENTRYPOINT ["/app/start.sh"]

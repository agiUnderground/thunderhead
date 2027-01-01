# syntax=docker/dockerfile:1

# Rust backend image — the port of backend/ (crates/thunderhead builds the
# `thunderhead` binary).
#
# The runtime half is the already-built runtime image thunderhead-backend:latest
# (Ubuntu 26.04 + X11/Xfce + whisper-server + start.sh, built by ./build.sh):
# this Dockerfile only replaces /app/main with the Rust binary. Build the
# runtime image once, then:
#
#   docker build -f backend-rs/Dockerfile -t thunderhead-backend-rust:latest backend-rs
#   docker compose -f docker-compose.yml -f docker-compose.rust.yml up -d
#
# The build context is backend-rs/ (see .dockerignore: target/ is excluded).

FROM ubuntu:26.04 AS builder
ENV DEBIAN_FRONTEND=noninteractive

RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && rm -f /var/cache/apt/archives/*.deb && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    build-essential \
    cmake

# Rust toolchain: pinned to the rustc the port is built and tested with.
# (1.101.0 segfaults in rustc_privacy::NamePrivacyVisitor::visit_expr while
# compiling the `syn` proc-macro crate — a rustc recursion crash, not ours.)
RUN curl -4 -fsSL --retry 8 --retry-all-errors --retry-delay 2 --connect-timeout 8 \
      https://sh.rustup.rs -o /tmp/rustup-init.sh \
    && sh /tmp/rustup-init.sh -y --profile minimal --default-toolchain 1.100.0 \
    && rm /tmp/rustup-init.sh
ENV PATH=/root/.cargo/bin:$PATH

WORKDIR /src
COPY . .

# The release build of the whole dependency graph (the engine is one large
# crate). `cargo target` lives in a cache mount so rebuilds are incremental;
# the binary is copied out inside the same step to keep it in the layer.
# The version stamp is the build time (the Go build stamped it with
# -ldflags -X); pass --build-arg BUILD_TIME=YYYYMMDDTHHMMSS to override.
ARG BUILD_TIME=
RUN --mount=type=cache,target=/root/.cargo/registry \
    --mount=type=cache,target=/src/target \
    THUNDERHEAD_BUILD_TIME="${BUILD_TIME:-$(date -u +%Y%m%dT%H%M%S)}" \
      cargo build --release -p thunderhead --bin thunderhead \
    && cp target/release/thunderhead /out-thunderhead

# The runtime image from ./build.sh: X11/Xfce desktop, whisper-server,
# start.sh (which runs /app/main, or /app/bin/main when the dev override
# mounts a rebuilt binary there).
FROM thunderhead-backend:latest
COPY --from=builder /out-thunderhead /app/main
# The base image is the dev stage of backend/Dockerfile (`.build.sh` tags
# `--target dev` as thunderhead-backend:latest), whose entrypoint starts the
# Go source watcher. The Rust image runs the plain runtime entrypoint: start.sh
# (which prefers the live /app/bin/main from live-build.sh, else /app/main).
ENTRYPOINT ["/app/start.sh"]

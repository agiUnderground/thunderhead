# syntax=docker/dockerfile:1

# Build stage
FROM ubuntu:26.04 AS builder

ENV DEBIAN_FRONTEND=noninteractive

RUN rm -f /etc/apt/apt.conf.d/docker-clean \
    && echo 'Binary::apt::APT::Keep-Downloaded-Packages "true";' > /etc/apt/apt.conf.d/keep-cache

RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt,sharing=locked \
    apt-get update && rm -f /var/cache/apt/archives/*.deb && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    build-essential \
    cmake \
    git \
    libx11-dev \
    libxrandr-dev \
    libxtst-dev \
    libxi-dev

# Build whisper.cpp's CPU-only HTTP server (used for local voice input).
# Pinned tag; the runtime and dev stages copy the static binary below.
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

# Install Go 1.27.4 (matching go.mod requirement)
RUN curl -4 -fsSL --retry 8 --retry-all-errors --retry-delay 2 --connect-timeout 8 https://go.dev/dl/go1.27.4.linux-amd64.tar.gz | tar -C /usr/local -xz

ENV GOPATH=/go
ENV PATH=/usr/local/go/bin:$GOPATH/bin:$PATH

WORKDIR /app

# Copy Go module manifests first to cache dependency downloads
COPY go.mod go.sum ./
COPY internal/x11/go.mod ./internal/x11/
COPY internal/vision/go.mod ./internal/vision/

RUN --mount=type=cache,target=/go/pkg/mod \
    go mod download

# Copy source code and build with persistent Go/CGO build cache
COPY . .

RUN --mount=type=cache,target=/go/pkg/mod \
    --mount=type=cache,target=/root/.cache/go-build \
    go build -trimpath -ldflags="-s -w -X 'thunderhead/internal/buildinfo.BuildTime=$(date -u +%Y%m%dT%H%M%S)'" -o /app/main ./cmd/server

# Runtime stage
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
RUN mkdir -p /data/logs /data/artifacts
ENV DATA_DIR=/data
ENV CONFIG_PATH=/data/config.json
ENV ARTIFACTS_DIR=/data/artifacts

# Startup script: Xvfb + desktop, then the app under a supervisor that restarts
# only the app when its binary changes or it exits.
COPY start.sh /app/start.sh
RUN chmod +x /app/start.sh

# Copy compiled binary from builder stage
COPY --from=builder /app/main /app/main

# whisper.cpp server for local CPU-only English speech-to-text (voice input)
COPY --from=builder /usr/local/bin/whisper-server /usr/local/bin/whisper-server

EXPOSE 8080

ENTRYPOINT ["/app/start.sh"]

# Development stage: the runtime image plus the Go toolchain, so the source
# tree mounted at /src is rebuilt into the shared /app/bin volume on every
# change and the app restarted (see docker-compose.dev.yml). Disposable
# containers share that volume and follow along.
FROM runtime AS dev

ENV DEBIAN_FRONTEND=noninteractive GOPATH=/go
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked     --mount=type=cache,target=/var/lib/apt,sharing=locked     apt-get update && apt-get install -y --no-install-recommends     ca-certificates curl build-essential git     libx11-dev libxrandr-dev libxtst-dev libxi-dev
RUN curl -4 -fsSL --retry 8 --retry-all-errors --retry-delay 2 --connect-timeout 8 https://go.dev/dl/go1.27.4.linux-amd64.tar.gz | tar -C /usr/local -xz
ENV PATH=/usr/local/go/bin:$GOPATH/bin:$PATH
COPY dev-build.sh dev-entry.sh /app/
ENTRYPOINT ["/app/dev-entry.sh"]

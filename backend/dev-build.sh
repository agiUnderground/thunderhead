#!/bin/bash
# Development watcher: rebuilds the server into the shared /app/bin volume
# whenever the source tree (mounted at /src) changes. start.sh restarts the
# app when the binary changes; disposable containers mount the same volume,
# so they pick the new binary up too.
#
# Changes are detected by polling mtimes (find -newer), not inotify: on a
# bind mount the host's writes may not reach the container as inotify events
# (the frontend dev server polls for the same reason). Test files do not
# trigger a rebuild: the server is not made of them.
cd /src || exit 1
OUT=/app/bin/main
STAMP=/tmp/.dev-last-build
mkdir -p /app/bin
touch "$STAMP"

build() {
    echo "[dev] building ($(date +%T))"
    # The build time goes into the binary's version (GET /api/version).
    if go build -ldflags "-X useless-agent/internal/buildinfo.BuildTime=$(date -u +%Y%m%dT%H%M%S)" -o "$OUT.tmp" ./cmd/server 2>&1; then
        mv -f "$OUT.tmp" "$OUT"
        echo "[dev] build ok"
    else
        rm -f "$OUT.tmp"
        echo "[dev] build failed (errors above); keeping the previous binary"
    fi
    touch "$STAMP"
}

build
while true; do
    sleep 1
    changed=$(find /src -type f -newer "$STAMP" \( \( -name '*.go' ! -name '*_test.go' \) -o -name 'go.mod' -o -name 'go.sum' \) -not -path '*/.git/*' 2>/dev/null | head -1)
    [ -z "$changed" ] && continue
    sleep 1   # debounce: editors write several files in a row
    build
done

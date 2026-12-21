#!/bin/bash
# Development watcher: rebuilds the server into the shared /app/bin volume
# whenever the source tree (mounted at /src) changes. start.sh restarts the
# app when the binary changes; disposable containers mount the same volume,
# so they pick the new binary up too.
cd /src || exit 1
OUT=/app/bin/main
mkdir -p /app/bin

build() {
    echo "[dev] building ($(date +%T))"
    if go build -o "$OUT.tmp" ./cmd/server 2>&1; then
        mv -f "$OUT.tmp" "$OUT"
        echo "[dev] build ok"
    else
        rm -f "$OUT.tmp"
        echo "[dev] build failed (errors above); keeping the previous binary"
    fi
}

build
while true; do
    inotifywait -qq -r -e close_write,move,create,delete,attrib --excludei '\.git(/|$)|node_modules' /src 2>/dev/null || sleep 2
    sleep 1   # debounce: editors write several files in a row
    build
done

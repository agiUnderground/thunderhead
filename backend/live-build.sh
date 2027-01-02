#!/bin/sh
# Live rebuild of the Rust backend for the compose stack.
#
# Builds the release `thunderhead` binary and publishes it as
# target/live-bin/main, which docker-compose.yml bind-mounts at /app/bin in
# the backend container (and docker-controller shares with the disposable
# copies via SHARED_MOUNTS). start.sh prefers /app/bin/main over the baked
# /app/main and restarts only the app process when its mtime changes, so a
# rebuild is live in about a second.
#
#   ./backend/live-build.sh          # build once and publish
#   ./backend/live-build.sh --watch  # rebuild on every .rs change (polling)
#
# Run it from the checkout the stack was started from (docker-compose.yml
# resolves ./backend/target/live-bin relative to the repo root).
set -e
cd "$(dirname "$0")"

# The th-engine crate is huge and rustc segfaults (stack overflow) when it
# codegens it with the default 8 MB stack (see test.sh, same guard): raise it.
ulimit -s 524288 2>/dev/null || true

OUT=target/live-bin/main

build() {
    echo "[live] building ($(date +%T))"
    # The build time is the version stamp (Go: -ldflags -X buildinfo.BuildTime).
    # A fresh value every time makes build.rs rerun and the version change.
    if THUNDERHEAD_BUILD_TIME=$(date -u +%Y%m%dT%H%M%S) \
        cargo build --profile reload -p thunderhead --bin thunderhead "$@"; then
        mkdir -p target/live-bin
        cp target/reload/thunderhead "$OUT.tmp"
        mv -f "$OUT.tmp" "$OUT"
        echo "[live] published $(date +%T) -> container /app/bin/main"
    else
        echo "[live] build failed — keeping the previous binary"
    fi
}

# The script only builds and publishes the binary; the stack has to be up
# already (and the container restarts its app when the binary changes).
if [ -z "${THUNDERHEAD_LIVE_IN_CONTAINER:-}" ] && command -v docker >/dev/null 2>&1 \
    && ! docker ps --format '{{.Names}}' 2>/dev/null | grep -q '^thunderhead-backend-1$'; then
    echo "[live] WARNING: thunderhead-backend-1 is not running — start the stack first:" >&2
    echo "[live]   docker compose up -d" >&2
fi

if [ "$1" != "--watch" ]; then
    build
    exit
fi
shift
STAMP=target/live-bin/.stamp
mkdir -p target/live-bin
touch "$STAMP"
build "$@"
while true; do
    sleep 1
    changed=$(find crates Cargo.toml -type f -newer "$STAMP" \( -name '*.rs' -o -name 'Cargo.toml' \) 2>/dev/null | head -1)
    [ -z "$changed" ] && continue
    sleep 1   # debounce: editors write several files in a row
    touch "$STAMP"
    build "$@"
done

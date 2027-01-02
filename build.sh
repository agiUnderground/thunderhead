#!/bin/bash
# Builds the stack images without compose's bake step (which stalls on
# "resolving provenance" when the registry is slow) and starts everything.
set -e
cd "$(dirname "$0")"
export BUILDX_NO_DEFAULT_ATTESTATIONS=1
export COMPOSE_BAKE=false

# Where ./backend/live-build.sh publishes the live binary. Created here (owned
# by the user) so docker's read-only bind mount never creates it as root.
mkdir -p backend/target/live-bin

# docker-controller: tiny Go image.
docker build -t thunderhead-docker-controller:latest ./docker-controller

# backend: the Rust server (thunderhead) + the X11/Xfce runtime.
docker build -t thunderhead-backend:latest ./backend
# dev image for the live-build service: the same toolchain stage only (cached
# layers of the backend build — no source), it rebuilds the binary on change.
docker build -t thunderhead-backend-dev:latest --target rustdev ./backend

docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d --no-build backend frontend docker-controller live-build

# Rebuilding a tag leaves the previous image untagged (dangling) and unused:
# remove those so repeated builds do not fill the disk (tagged images stay).
docker image prune -f >/dev/null 2>&1 || true
echo "done — backend on :8080, frontend on :3001, live rebuild on (docker compose logs -f live-build)"

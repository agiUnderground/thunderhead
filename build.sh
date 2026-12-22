#!/bin/bash
# Builds the stack images without compose's bake step (which stalls on
# "resolving provenance" when the registry is slow) and starts everything.
set -e
cd "$(dirname "$0")"
export BUILDX_NO_DEFAULT_ATTESTATIONS=1
export COMPOSE_BAKE=false

# docker-controller: tiny Go image.
docker build -t useless-agent-docker-controller:latest ./docker-controller

# backend: the dev stage builds and runs from the mounted source.
docker build --target dev -t useless-agent-backend:latest ./backend

docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d --no-build backend frontend docker-controller
echo "done — backend on :8080, frontend on :3001"

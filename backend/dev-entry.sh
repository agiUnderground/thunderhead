#!/bin/bash
# Dev entrypoint: the source watcher in the background, then the normal start.
/app/dev-build.sh &
exec /app/start.sh

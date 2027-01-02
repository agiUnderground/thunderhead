# Docker Setup for Thunderhead

This document explains how to build and run Thunderhead using Docker.

## Prerequisites

- Docker installed on your system
- Docker Compose (optional, but recommended)
- An API key for your preferred LLM provider (DeepSeek, Z.AI, Google Gemini, OpenAI, Anthropic, Qwen.AI, or MiniMax)

## Building the Docker Image

### Option 1: Using Docker Compose (Recommended)

1. Configure your LLM provider credentials using **either**:
   - **`~/.config/thunderhead/config.json` (recommended for multiple providers / model switching in the UI):**
     Copy `config.example.json` to `~/.config/thunderhead/config.json` and fill in your API key(s):
     ```bash
     mkdir -p ~/.config/thunderhead
     cp config.example.json ~/.config/thunderhead/config.json
     ```
     *(If the file does not exist on first run, the backend automatically generates a starter `~/.config/thunderhead/config.json` along with its data/state directories without overwriting existing files.)*
   - **Environment variables:** pass `PROVIDER`, `API_KEY`, `BASE_URL`, `MODEL` in `docker-compose.yml` or your shell (these override `config.json` for that provider).

2. Build and run the container:
   ```bash
   docker compose -f docker-compose.yml up -d --build
   ```
   (Plain `docker compose up -d` loads `docker-compose.override.yml` → the live-reload
   development stack, see "Live reload (development)" below. Passing `-f` disables
   the automatic override.)

### Option 2: Using Docker directly

1. Build the image:
   ```bash
   docker build -t thunderhead-backend ./backend
   ```

2. Run the container:
   ```bash
   docker run -d \
     --name thunderhead-server \
     -p 8080:8080 \
     -e PROVIDER=deepseek \
     -e BASE_URL=https://api.deepseek.com/v1 \
     -e API_KEY=your_actual_api_key_here \
     -e MODEL=deepseek-flash \
     -e BIND_IP=0.0.0.0 \
     -e PORT=8080 \
     -e DISPLAY=:1 \
     thunderhead-backend
   ```

## Configuration

The container can be configured using the following environment variables:

### LLM Provider Configuration

- `PROVIDER`: The LLM provider to use (`deepseek`, `zai`, `gemini`, `openai`, `anthropic`, `qwen`, or `minimax`)
- `BASE_URL`: The API base URL for your provider
- `API_KEY`: Your API key for the provider
- `MODEL`: The model to use (e.g., `deepseek-flash`, `glm-5.3-flash`, `gemini-4-neon`, `gpt-6.2-sol`, `claude-sonnet-5-5`, `qwen4-max`, `MiniMax-M3.1-Flash`)

### Server Configuration

- `BIND_IP`: The IP address to bind to (default: `127.0.0.1`)
- `PORT`: The port to listen on (default: `8080`)
- `DISPLAY`: The X11 display (default: `:2` in Docker Compose, `:1` standalone)

### Video transport (HTTP / WebRTC)

The session video stream can travel over two transports, picked in the Connection panel
next to the Full | Delta mode toggle — `http[n] | webrtc[n]` shows the measured latency of
each (milliseconds):

- **webrtc** (default): the same frames/deltas over a WebRTC data channel (unreliable,
  unordered, `maxRetransmits: 0`), negotiated on `/ws/webrtc` (offer/answer/trickle over
  the same HTTP port). Frames are dropped, never queued, when the channel backs up. The
  session falls back to http automatically if the data channel cannot be established.
- **http** (the explicit fallback): full frames (`/screenshot`) or tile deltas over the
  `/ws/video` WebSocket. Works through any TCP port forward (including `ssh -L`).

WebRTC needs one UDP port that the browser can reach: the backend picks an ephemeral
UDP port per session and advertises the container's own address as the ICE candidate
(`webrtc-rs` has no fixed-port/UDP-mux option yet). On a Linux Docker host the browser
reaches the container IP directly, so it works out of the box; behind an SSH tunnel or
any other TCP-only forward, use the http transport. No TURN/STUN server is used and
the data channel is not encrypted beyond DTLS-SRTP (same policy as the rest of the
stream: tunnel it if it leaves the machine).

### Telegram bot integration

Connect a private Telegram bot to drive Thunderhead from Telegram (workspaces,
inventory, concepts, tasks in a session, screenshots):

1. In the UI open the sidebar **Settings → Integrations → Telegram** (a submenu under
   Integrations, with a Telegram tab), follow the @BotFather steps shown there
   (`/newbot`, copy the access token), paste the token and press **Save token**. It is
   written into `~/.config/thunderhead/config.json` — encrypted at rest with your
   Thunderhead account password (PBKDF2-HMAC-SHA256 + AES-256-GCM).
2. Press **Turn on globally** to run the bot on this backend and include the token in
   the config of every new session (disposable containers get the plain seed config
   built from the unlocked values). Turned off, you can enable it per session in that
   session's **Settings → Integrations → Telegram** tab.
3. Send `/start` to the bot from your Telegram account: the first user to message it
   becomes its owner (id in `~/.local/state/thunderhead/telegram-owner`). The bot acts
   as the Thunderhead account that saved the token; `allowedUserIds` in `config.json`
   can allow more Telegram accounts.
4. The bot menu: Home, Workspaces (open/create), Inventory (sessions/containers),
   Concepts, plus `/status`, `/screenshot` and plain messages sent as tasks to the
   selected session.

The token can still be set without the UI: `TELEGRAM_BOT_TOKEN` in the environment
(a `.env` next to `docker-compose.yml`) is used when `config.json` has no token saved;
a token in the config file wins over the environment. The token is never returned by
the API (only whether it is set and its last four characters).

`config.json` at rest holds API keys and the bot token: it is encrypted with the
password of the account that logged in when it was plaintext (the first login
after install encrypts it). After a backend restart it unlocks at the next UI
login with that password; until then the environment / CLI overrides apply and the
LLM providers have no keys.

**Corruption resilience.** The encrypted envelope is stored in a fixed-size
24064-byte container (`THCFG1` magic): 40 data + 6 parity 512-byte blocks with a
Reed–Solomon Cauchy code over GF(256), per-block CRC32 (the CRC table and the
header are each stored twice) — any 6 blocks anywhere in the file (more than a
4 KiB sector) can be lost or corrupted and are rebuilt on read, and the repaired
file is written back. The AES-GCM tag still authenticates the payload. On top of
that the previous good encrypted generation is kept as `config.json.prev`
(never a plaintext file) and a mirror copy is written on every save to
`<data dir>/config.mirror` (a different directory/inode; for an account:
`~/.local/share/thunderhead/users/<hash>/config.mirror`, for a `DATA_DIR` root:
`<data-dir>/config.mirror`). When `config.json` is missing, truncated or too
damaged to decode, the backend falls back to the mirror copy, then to `.prev`,
and rewrites `config.json` from the copy that worked.

### Persistent Storage & Config File

Docker Compose mounts the host's XDG base directories into the backend container (the container runs as root, so inside it they are `/root/.config/thunderhead`, `/root/.local/share/thunderhead`, `/root/.local/state/thunderhead`, `/root/.cache/thunderhead`):

| Host (`XDG_*_HOME` overrides the default) | Container | Contents |
| --- | --- | --- |
| `~/.config/thunderhead` | `/root/.config/thunderhead` | `users/<hash>/config.json` (per account) |
| `~/.local/share/thunderhead` | `/root/.local/share/thunderhead` | `thunderhead.db` (shared accounts/workspaces DB) + `users/<hash>/{concept-space.db, concept-space/, artifacts/, models/}` |
| `~/.local/state/thunderhead` | `/root/.local/state/thunderhead` | `users/<hash>/{logs/, telegram-owner}` |
| `~/.cache/thunderhead` | `/root/.cache/thunderhead` | `users/<hash>/` regenerable caches |

**Per-account directories.** Each Thunderhead account gets its own directories under every XDG root: `<root>/users/<hash>/`, where `<hash>` is the first 16 bytes of SHA-256("thunderhead-user:<username>") as 32 lowercase hex characters (deterministic, filesystem-safe — no separators, no case folding). The account is activated at login (the last logged-in account is the active one for the single-desktop backend); its `config.json`, concept-space database, artifacts, models, session logs and Telegram owner file live there. The shared accounts database `~/.local/share/thunderhead/thunderhead.db` (users, workspaces, inventory, auth sessions) stays in the base directory. The first login after the per-account layout existed moves the pre-account config/data into that account (the config only when the password opens it).

Nothing is kept inside the repository directory. The container honours `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME`; `DATA_DIR` / `CONFIG_PATH` / `ARTIFACTS_DIR` still work as single-root overrides (an account's directories hang under that root too).

## Accessing the Application

### Finding the Container IP

To get the IP address of the running container:

```bash
# Method 1: Using docker inspect
docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' thunderhead-server

# Method 2: Using docker exec
docker exec thunderhead-server hostname -I

# Method 3: If running on Docker Desktop (Mac/Windows), use localhost
# The container is accessible via localhost:8080
```

### Connecting to the Application

1. Once the container is running, open `main.html` in your web browser
2. Enter the IP address obtained from the commands above
   - If running Docker on Linux: Use the container IP from the commands above
   - If running Docker Desktop on Mac/Windows: Use `localhost` or `127.0.0.1`
3. Click "Connect" to establish a connection
4. Start giving tasks to the agent through the LLM Chat interface

## Disposable Containers (Inventory)

When the app runs with Docker Compose, the **Inventory** page gets a second button,
**"+ Disposable container"**. It starts a fresh copy of the `backend` container in
about a second and adds it to the inventory as a highlighted row with a `TEMP` badge.
Click **Connect** to use it in a workspace like any other server. Click **Destroy**
to remove the container, its data volume and the inventory entry together (the row
turns grey and stops responding while that is in progress).

The copy is cheap because it reuses the backend image's layers (copy-on-write) and
gets the same image, environment variables, command and entrypoint as the `backend`
service. It also starts with a copy of the backend's `config.json`, so all
configured providers, API keys and the default model are available inside it.

It does **not** get the backend's volumes or published ports:

- a private `/data` volume per disposable container holds its whole XDG layout
  (`/data/config/thunderhead/config.json` — the copied config — plus its own
  data, state and cache in `/data/share`, `/data/state`, `/data/cache`), so it
  has its own database, users and settings and never touches the template's.
- It is reached by its Docker IP on the compose network, so this works from a browser
  on the Docker host (Linux). Remote browsers cannot reach those IPs.

### Setup

There is nothing to configure. The `docker-controller` service generates the shared
secret it uses with the backend on first start and keeps it in the `controller-token`
volume. The button is enabled automatically when the controller can reach Docker,
and disabled otherwise (for example when the backend runs outside Compose).

Optional settings, all in `.env`:

| Variable | Purpose |
|---|---|
| `CONTROLLER_TOKEN` | Use your own shared secret instead of the generated one |
| `CONTROLLER_UID`, `CONTROLLER_GID`, `DOCKER_GID` | Run the controller as another user than the socket's owner |

### Where the containers are

Disposables are created directly through the Docker API, not as Compose services, so
`docker compose ps` does not list them. Use:

```bash
docker ps --filter label=thunderhead.disposable=true
```

They are named `thunderhead-disp-<id>`. Containers whose inventory entry was lost (for
example a deleted user account) can be removed with:

```bash
docker ps -q --filter label=thunderhead.disposable=true | xargs -r docker rm -f
```

### Security

Only the `docker-controller` service mounts the Docker socket. It exposes just two
operations (create a copy of `backend`, destroy one by id); callers cannot pass an
image, command or mounts, only the `config.json` to start with. It runs with a
read-only filesystem and all capabilities dropped. Note that access to the Docker
socket is still equivalent to root on the host, so treat that service as privileged.

## Example Usage

### Using DeepSeek

```bash
docker run -d \
  --name thunderhead-server \
  -p 8080:8080 \
  -e PROVIDER=deepseek \
  -e BASE_URL=https://api.deepseek.com/v1 \
  -e API_KEY=your_deepseek_api_key \
  -e MODEL=deepseek-flash \
  thunderhead-backend
```

### Using Z.AI

```bash
docker run -d \
  --name thunderhead-server \
  -p 8080:8080 \
  -e PROVIDER=zai \
  -e BASE_URL=https://api.z.ai/api/paas/v4 \
  -e API_KEY=your_zai_api_key \
  -e MODEL=glm-5.3-flash \
  thunderhead-backend
```

### Using Google Gemini

```bash
docker run -d \
  --name thunderhead-server \
  -p 8080:8080 \
  -e PROVIDER=gemini \
  -e BASE_URL=https://generativelanguage.googleapis.com/v1beta/openai/ \
  -e API_KEY=your_gemini_api_key \
  -e MODEL=gemini-4-neon \
  thunderhead-backend
```

### Using OpenAI

```bash
docker run -d \
  --name thunderhead-server \
  -p 8080:8080 \
  -e PROVIDER=openai \
  -e BASE_URL=https://api.openai.com/v1 \
  -e API_KEY=your_openai_api_key \
  -e MODEL=gpt-6.2-sol \
  thunderhead-backend
```

### Using Anthropic

```bash
docker run -d \
  --name thunderhead-server \
  -p 8080:8080 \
  -e PROVIDER=anthropic \
  -e BASE_URL=https://api.anthropic.com/v1/ \
  -e API_KEY=your_anthropic_api_key \
  -e MODEL=claude-sonnet-5-5 \
  thunderhead-backend
```

### Using Qwen.AI

```bash
docker run -d \
  --name thunderhead-server \
  -p 8080:8080 \
  -e PROVIDER=qwen \
  -e BASE_URL=https://dashscope-intl.aliyuncs.com/compatible-mode/v1 \
  -e API_KEY=your_qwen_api_key \
  -e MODEL=qwen4-max \
  thunderhead-backend
```

### Using MiniMax

```bash
docker run -d \
  --name thunderhead-server \
  -p 8080:8080 \
  -e PROVIDER=minimax \
  -e BASE_URL=https://api.minimax.io/v1 \
  -e API_KEY=your_minimax_api_key \
  -e MODEL=MiniMax-M3.1-Flash \
  thunderhead-backend
```

## Troubleshooting

### Viewing Logs

To view the logs of the running container:

```bash
docker logs thunderhead-server
```

Or with Docker Compose:

```bash
docker compose logs -f
```

### Stopping the Container

To stop the container:

```bash
docker stop thunderhead-server
```

Or with Docker Compose:

```bash
docker compose down
```

`docker compose down` stops and removes the whole stack and its networks — including
the `live-build` dev container, and the disposable containers the docker-controller
manages (the controller removes them on `SIGTERM` so the compose network is freed;
the internal `thunderhead-disposable-internal` network is deleted too). Named
volumes (cargo + target caches, `controller-token`, frontend `node_modules`) are
kept. For the baked-image stack use `docker compose -f docker-compose.yml down`.

### Rebuilding the Image

If you make changes to the source code, you'll need to rebuild the image:

```bash
docker compose build --no-cache
```

Or with Docker:

```bash
docker build --no-cache -t thunderhead-backend ./backend
```

## Notes

- The container includes Xvfb (X Virtual Framebuffer) and an XFCE4 desktop session; the application itself only needs Linux + X11, so any desktop environment or window manager works (XFCE is just what the image ships with)
- No OCR package is installed: text is read from raw pixels by the Concept space engine (the image ships Xvfb + XFCE and the X11 helpers the engine uses: `wmctrl`, `xdotool`, `x11-utils`, `x11-xserver-utils`)
- The application runs on port 8080 inside the container
- The image also builds whisper.cpp's `whisper-server` (CPU-only, English-only speech-to-text for the chat microphone); the GGML models are not baked in — download one (default `base.en`, ~141 MB; `tiny.en` 74 MB, `small.en` 465 MB, `medium.en` 1.4 GB) from Settings → Voice, stored in `/root/.local/share/thunderhead/models/whisper`
- The Rust backend binary (`thunderhead`, built from `backend/`) is compiled during the build process and installed to `/app/main`
- The container uses a simple startup script (`start.sh`) to manage Xvfb, the desktop session (XFCE by default, KDE when `DESKTOP=kde`) and the app
- No special privileges are required to run this container

## Live reload (development)

`docker-compose.dev.yml` is symlinked as `docker-compose.override.yml`, so compose
loads it automatically: one command starts everything with live reload and the same
plain command stops it again.

```sh
docker compose up -d       # backend + frontend + docker-controller + live-build
docker compose down        # stops and removes all of them, their networks, disposables
```

The generated frontend/backend images are still the baked ones — the override swaps the
frontend for the Vite dev server and adds the `live-build` service. The baked stack
without live reload stays one explicit `-f` away:

```sh
docker compose -f docker-compose.yml up -d
docker compose -f docker-compose.yml down
```

(`docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d` still works
and is what `./build.sh` uses.)

- **Frontend**: Vite's dev server on the mounted `./frontend` (hot reload), port 3001.
- **Backend**: the container runs the binary from `./backend/target/live-bin`
  (`start.sh` restarts only the app when the file changes, ~1 s) instead of the
  baked `/app/main`.
- **live-build**: a `live-build` service (the `rustdev` stage of
  `backend/Dockerfile`: apt build deps + rustup, with `./backend` mounted and
  the cargo registry + target dir in named volumes) runs
  `./live-build.sh --watch` and publishes the rebuilt binary into
  `./backend/target/live-bin` on every `.rs` change. Watch it with
  `docker compose logs -f live-build`.
- Disposable containers share the same binary (`SHARED_MOUNTS=/app/bin`), so
  they pick the new build up too.

On the host you can still run `./backend/live-build.sh [--watch]` yourself
instead (same script; it publishes into the checkout it is run from).
`./build.sh` builds the images and starts this same dev stack.

### Untagged images

Rebuilding an image tag (backend, KDE app image, `docker compose build`) leaves the
previous image untagged (*dangling*) — the KDE app image is ~4 GB. Untagged images
are not needed by anything, so they are removed automatically: the docker-controller
prunes dangling images at startup and after every image it builds, and `./build.sh`
runs `docker image prune -f` at the end. To reclaim manually (and see the space):

```sh
docker image prune -f      # untagged images only; tagged images are kept
docker system df           # what is using disk (images, volumes, build cache)
docker builder prune -f    # optional: build cache (rebuilds get slower once)
```

### Resolvers

Every compose service uses `1.1.1.1` and `9.9.9.9` (`dns:` in `docker-compose.yml`;
disposable copies inherit the backend's list). Image **builds** take their
resolvers from the Docker daemon, so the same servers are set there too:
`/etc/docker/daemon.json` → `{"dns": ["1.1.1.1", "9.9.9.9"]}` (restart Docker
after changing it). Without it, builds resolve through the host's flaky chain.

### If a build hangs at "resolving provenance for metadata file"

BuildKit resolves base-image provenance online; on a flaky resolver that step
can stall forever. Run builds with attestations off (it only disables build
metadata, not the image):

```sh
BUILDX_NO_DEFAULT_ATTESTATIONS=1 docker compose -f docker-compose.yml -f docker-compose.dev.yml up -d --build
```

Never run two builds at once — a second build waits on the one holding the
builder, which looks exactly like this hang.

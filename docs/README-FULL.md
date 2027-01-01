# Thunderhead — Full Documentation

**Thunderhead** (formerly *useless-agent*) is an autonomous computer-use agent for `Linux + X11` that tries to move away from the idea that reasoning is only possible through LLMs. Its engine reasons with entropy, probability and a concept space built from raw pixels; it falls back to an LLM only for knowledge about concepts it does not have yet, or when it has a hard time understanding something. You give it a task in the web UI; it looks at the screen, acts on the desktop, verifies the result and asks for help only when it cannot resolve something.

**Why is it interesting?**

* **Reasons without an LLM in the loop**: entropy, probability and a concept space drive recognition, planning and verification; an LLM is only a fallback for knowledge the engine lacks.
* Reads the screen from raw pixels through a probabilistic **concept space** (geometric primitives, entropy, probers): no OCR, no Tesseract, no window-manager hints, no per-application integration.
* When it does consult a model, a text-only LLM is enough — no vision model needed.
* Runs on a headless `Linux + X11` display — Xvfb plus any desktop environment or window manager.
* Full web UI: workspaces, multi-session, user-assist, inventory, disposable containers, session recording, kill switch, engine view.
* No telemetry, no bullshit.
* IPv4 & IPv6.

> [!NOTE]
> It is super slow. Right now, speed is not a priority. If your only problem is speed, you have already won the agents game.

**Environment:** `Linux + X11` only. Any desktop environment or window manager on an X11 display works (a headless Xvfb display too).

> The project was renamed from *useless-agent*: the code, module, Docker images, labels and database file now use the Thunderhead name. Only compatibility with old data remains — a legacy `useless-agent.db` in the data directory (and old `useless-agent-*` Docker images or `uagent.disposable` containers) is renamed/migrated or cleaned up on startup.

## Supported LLM providers and models

LLMs are optional in Thunderhead: the Concept space engine resolves, plans and verifies locally and only falls back to a model for knowledge it is missing (see [How it works](#how-it-works-the-concept-space-engine)). When it does, any of these providers can be used:

| Provider | ID | Models |
| --- | --- | --- |
| DeepSeek | `deepseek` | `deepseek-flash`, `deepseek-chat`, `deepseek-reasoner` |
| Z.AI | `zai` | `glm-5.3`, `glm-5.3-flash`, `glm-4-flash` |
| Google Gemini | `gemini` | `gemini-4-hydrogen`, `gemini-3.8-flash`, `gemini-4-neon`, `gemini-4-carbon` |
| OpenAI | `openai` | `gpt-6.2-sol`, `gpt-4o`, `o3-mini` |
| Anthropic | `anthropic` | `claude-sonnet-5-5`, `claude-opus-4-6` |
| Qwen.AI | `qwen` | `qwen4-max`, `qwen-vl-max`, `qwen3.8-flash` |
| MiniMax | `minimax` | `MiniMax-M3.1-Flash`, `MiniMax-M3.1` |
| Groq | `groq` | `openai/gpt-oss-120b`, `moonshotai/kimi-k2-instruct`, `qwen/qwen3.8-27b`, `openai/gpt-oss-20b` |
| OpenRouter | `openrouter` | `z-ai/glm-5.3:free`, `nvidia/nemotron-3-ultra-550b-a55b:free`, `nvidia/nemotron-3.5-super-vl:free`, `meta/muse-ember-1.1:free`, `nvidia/nemotron-3.5-lightning:free`, `google/gemma-4-31b-it:free` |

Models tagged `FREE` in the model picker are free by their model ID only (OpenRouter `:free`). A model whose "free tier" merely depends on the account's billing or plan (the same model ID is billed on the paid tier, e.g. Gemini or Groq) is treated as a paid model and is not tagged. If a model is free for **your** account, tag it yourself with the `freeModels` array of its provider in `config.json`. The `models` and `freeModels` arrays in `config.json` **add to** the built-in catalog (they never replace it), so models added by updates always show up; custom models you list there simply come first. Star (☆) your favorite models in the picker to keep them at the top of the list; stars are saved per user.

## Features

![](/assets/img/multi-session-feature.png)
<p align="center">Multi-session <i>(screenshot from an older UI)</i></p>

![](/assets/img/user-assist-feature.png)
<p align="center">User-assist <i>(screenshot from an older UI)</i></p>

* **Concept space engine** — the only execution engine (the old LLM-per-move *Default* engine is gone). It recognizes what is on the screen from raw pixels, learns from its own outcomes and can be taught; see [How it works](#how-it-works-the-concept-space-engine).
* **Multi-session workspaces** — several sessions side by side, each connected to a server; tasks are queued per session. Workspaces, sessions and settings are persisted per user.
* **User-assist** — send the engine additional guidance while a task is running, or take over the mouse cursor yourself (`Ctrl+U`).
* **Inventory & disposable containers** — a saved list of servers to connect to. When running under Docker Compose, **+ Disposable container** starts a fresh copy of the backend — Xfce by default, KDE Plasma on request (built on demand the first time) — in about a second, listed as a `TEMP` row; **Destroy** removes the container, its volume and the row. See [DOCKER_README.md](../DOCKER_README.md#disposable-containers-inventory).
* **Engine view** — session frames can show the engine's latest observation instead of the raw screenshot: every prober's evidence outlined and every recognized concept labeled, optionally with the pixels the probers read.
* **Delta video stream (default)** — only changed 64×64 tiles are sent as JPEG over a WebSocket; unchanged frames cost nothing. A **Full / Delta** toggle next to the FPS selector switches back to full-screenshot polling. The FPS selector (default 15) is the capture/diff rate and is remembered per workspace.
* **Question & answer** — the engine can answer questions about the screen ("what time does the clock show?", "how many windows are open?") and shows the answer on the screen in an auto-dismissing message box.
* **Per-session recording** — the `Rec` button records the session stream at exactly the session's FPS; finished videos are saved as `$XDG_DATA_HOME/thunderhead/artifacts/session-recording/<start-time>_<session-ip>.webm` (default `~/.local/share/thunderhead/artifacts/…`).
* **Kill switch** — cancels every queued and running task across all workspaces.
* **Accounts & persistence** — local register/login; workspaces, inventory, preferences and task history live in SQLite (`~/.local/share/thunderhead/thunderhead.db`), learned concepts in `~/.local/share/thunderhead/concept-space.db`.
* **Model picker** — providers, thinking levels, `FREE` badges and starred favorites.
* **Local voice input** — the chat microphone transcribes with `whisper.cpp` on the backend's CPU (English only). Pick and download a model in **Settings → Voice**, or test the whole capture → Whisper → task pipeline without a microphone by feeding it an audio file there. In a VM without a microphone, see [Microphone in a remote VM](#microphone-in-a-remote-vm-ssh).
* **Versions in the UI** — the frontend and backend print `v<release>.<UTC build time>` under the chat header, so a live update is visible.

For version history, see [CHANGELOG.md](../CHANGELOG.md).

## How it works: the Concept space engine

Everything visual the engine knows is derived from raw pixels — no OCR, no per-app integration. When the X11 window manager is available its list contributes the real stacking order and hidden windows; the pixel layer model remains an independent fallback (and detects client-side overlays the WM does not list).

* **Concepts** are the things the engine knows: a window, a desktop, a panel, a button, a digit, a calculator display, a color, … Each one has a description, parts, approximate geometry, an approximate entropy value and relations to other concepts.
* **Layers and occlusion** — a z-ordered layer model turns the frame into a desktop, panels, icons, windows, dialogs, menus and cursor. The visible part of a layer is what remains after subtracting the opaque layers above it: a dialog behind a window crossing its middle has two separate visible fragments; a fully covered dialog is known to exist but is not reported gone. Window menus and context menus are overlays, with working-area coverage (and icons covered) measured; a browser tab switch replaces the working area while the chrome stays and is not mistaken for a new window. Click targets land in a visible fragment, or the action is refused when the target is fully covered.
* **Probers** read pixels through a counted reader: they sample where a concept is most probable, refine candidates by probing their edges, and stop as soon as a sequential probability ratio test confirms or refutes them.
* **Recognition** walks the probability-ordered requirement chain: a concept is identified when no hard requirement is unconfirmed and the posterior clears the threshold. Text is recognized as geometric letter forms confirmed by an entropy validator; the identity of a label is a learned pixel prototype, not a word.
* **Sentinel** — a background goroutine probes the screen continuously, measures entropy per screen square and keeps concepts alive through time until an entropy spike forces revalidation.
* **Semantics** — a message is read into a semantic frame: its kind (command, question, goal, preference, constraint, remember, feedback, follow-up), the roles of its words (name, path, query, text, key, count, location, destination, value, …), its references ("it", "the other one", "the folder I created"), the goals, preferences and constraints it states, and the elements worth remembering with an importance score. A statement ("my goal is to…", "I prefer…", "never…", "remember that…") is kept in memory, not executed; "continue" runs the next goal left undone; "what are my goals?" / "what was I doing?" are answered from memory.
* **Memory & goals** — working memory holds tracked concepts, facts, the world timeline, importance-ranked semantic elements (working / short-term / long-term, the last durable in SQLite) and a goal tree (long-term goals, tasks, subgoals) whose progress follows its completed children and survives restarts. A task that works toward a long-term goal becomes one of its subgoals.
* **Acting** — requests are tokenized locally into an object concept and a goal ("close a menu" → `desktop.menu` + `act.close`). The engine performs no action specific to a concept: a goal is reached through `means` edges of the graph (tried most-probable first) and verified against `expect` edges within their time windows. A described look ("the little blue rectangle") becomes approximate visual hints (color family any shade, shape, size) that order candidates and softly nudge prober confidence — never force a match.
* **LLM fallback (rare)** — a model is consulted only when the local tokenizer cannot map a request, or when the graph has no way and no knowledge to reach a goal. It is asked for the missing concepts and ways, which are added marked `trust: llm`, verified like any other way, and critical actions are never taken on its word. The engine runs without any provider credentials.
* **Reaching what is not on screen** — through `icon —represents→ program` and the ways the graph offers (`act.open —means→ act.click`). When no representative of a program is known, the engine refuses to guess and asks you to open the target once; while the request is pending it watches and learns from your demonstration.
* **Learning** — prober scores and concept weights are updated from runtime outcomes (and from your thumbs up/down on task cards); prototypes store what a label looks like.
* **Versioning (revisions)** — everything the engine knows is versioned. A concept's attributes and outgoing relations/probabilities, the facts and semantic elements of working memory, tracked entities and the desktop background each keep an append-only history of numbered revisions with when, cause/source, reason, confidence, the old → new field change and optional anomaly score. Learning a newer value ("the latest Firefox is 1.5", a recolored background) updates the live knowledge at once and appends a revision, leaving older ones readable; a structure observed to contradict its expectation (a calculator without its 5 key) lowers the missing part's probability and records an anomaly equal to how strongly it was expected, with the missing element in the revision metadata. The engine can reconstruct state at any time or version, diff two revisions, revert to an earlier one, search history and report "what changed"; history is bounded in memory, stored in SQLite and replayed at startup.

**Teaching.** Drag a box around a concept on the observation in the UI; or put PNG samples with a `labels.json` in `~/.local/share/thunderhead/concept-space/samples/` (imported when the environment is first seen, or on demand); or use the CLI tools `go run ./cmd/concept-space-teach -samples <dir>` (`-capture <png>` saves the current screen to label).

**Looking at what the detectors see.** Enable **Engine view** in Settings → Engine debug: session frames become the engine's observation with every prober's evidence outlined and recognized concepts labeled. For a close look at a region:

```bash
curl -s -X POST 'localhost:8080/concept-space/observe?concept=desktop.window' >/dev/null
curl -s 'localhost:8080/concept-space/frame?overlay=1&crop=990,290,1740,360&scale=2' -o crop.png
```

`GET /concept-space/evidence[?concept=…&prober=…]` lists the raw evidence with the window list; `GET /concept-space/x11` is the window list alone; `GET /concept-space/layers` is the z-ordered layer model (full rects, visible fragments, occlusion, menu coverage, inferred covered windows); `GET /concept-space/revisions[?scope=concept&entity=app.firefox&limit=50]` is the version history (also `?version=`, `?at=`, `?from=&to=`, `?anomalies=1`); `go run ./cmd/concept-space-resolve "…"` shows how a request resolves (`PLANS=1` prints the ways, `CHAIN=<id>` prints what a concept is made of). The live state is served under `/concept-space/*` and shown in Settings → Execution engine.

More details, the engine contract and how to add an engine: [backend/internal/execution-engine/README.md](../backend/internal/execution-engine/README.md).

## Quick start (Docker)

Requirements: Docker with Docker Compose.

```bash
docker compose up -d --build
```

* Backend: `http://localhost:8080`
* Frontend: `http://localhost:3001`

Open the frontend, register a local account, add the backend in **Inventory** (or click **+ Disposable container**), connect to it in a workspace and send a task in the chat.

For disposable containers, live reload, DNS resolvers and build troubleshooting, see [DOCKER_README.md](../DOCKER_README.md). If a build hangs at "resolving provenance for metadata file", use `./build.sh` (or set `BUILDX_NO_DEFAULT_ATTESTATIONS=1`).

> [!WARNING]
> Docker is not a sufficient level of isolation and it is risky.

## Standalone backend binary (no Docker)

The backend is a single Go binary. Since OCR/Tesseract is gone, nothing extra is needed beyond Go and the X11 development headers (the input/screen libraries are used through CGO).

### Build

Prerequisites on the build machine (Ubuntu/Debian):

```bash
sudo apt install -y build-essential libx11-dev libxrandr-dev libxtst-dev libxi-dev
```

Install Go **1.27.4** (the version required by `backend/go.mod`, see https://go.dev/dl/).

Then build from `backend/`:

```bash
cd backend
go build -trimpath \
  -ldflags="-s -w -X 'thunderhead/internal/buildinfo.BuildTime=$(date -u +%Y%m%dT%H%M%S)'" \
  -o thunderhead ./cmd/server
```

The result is one executable, `backend/thunderhead`. The stamped build time is what `GET /api/version` reports and what the UI shows under the chat header.

> The binary is not fully static: CGO links it against `libX11` and `libXtst` (present on any X11 system). Everything else — including the font — is embedded.

### Benchmarks

`./bench.sh` from the repo root measures the engine on synthetic, deterministic inputs (full
observation of a desktop and of a browser page, the page-text prober, the letter reader, region
entropy, prompt resolution, semantic parsing, a whole observe/act/verify task, the revision
ledger) and prints machine info + a Go benchmark table, then the parallel unit-test wall time.
It also records the baseline and explains how a port to another language would be compared —
see [BENCHMARKS.md](BENCHMARKS.md). The feasibility assessment for moving the backend to Rust is
in [RUST-PORT-ASSESSMENT.md](RUST-PORT-ASSESSMENT.md).

### Runtime

On the target machine you need an X11 display (a real session or `Xvfb` + any desktop/WM, see [Headless VM](#headless-vm)) and the X11 runtime libraries (`libx11-6`, `libxtst6`; installed together with X11). These CLI tools are optional but help the engine when present: `wmctrl`, `xdotool`, `xclip`, `x11-utils`, `x11-xserver-utils`.

```bash
./thunderhead \
  -display=:2 \
  -ip=127.0.0.1 -port=8080
```

Flags (all optional):

| Flag | Environment | Default | Meaning |
| --- | --- | --- | --- |
| `-ip` | — | `127.0.0.1` | Bind address |
| `-port` | — | `8080` | Listen port |
| `-display` | — | `:0` | X11 display to control |
| `-data-dir` | `DATA_DIR` | — | Single-root override: keep `config.json`, `logs/` and `artifacts/` under this directory (default: the XDG base directories below) |
| `-config` | `CONFIG_PATH` | `$XDG_CONFIG_HOME/thunderhead/config.json` | JSON configuration file |
| `-session-logs` | — | `true` | Write session logs to `$XDG_STATE_HOME/thunderhead/logs` |
| `-provider`, `-key`, `-model`, `-base-url` | — | — | Override provider credentials for one run |

### Frontend

The frontend is a separate static app:

```bash
cd frontend
npm ci
npm run build                 # static files in frontend/build
npx vite preview --host 0.0.0.0 --port 3001
```

Serve `frontend/build` with any web server (the Docker image uses nginx). The UI talks to the backend at `VITE_API_URL` (default `http://localhost:8080`) for accounts, workspaces and inventory; individual sessions connect to the server IP you enter (the port comes from the same backend URL). To bake another default backend address in:

```bash
VITE_API_URL=http://192.168.1.10:8080 npm run build
```

## Headless VM

Any desktop environment or window manager can run on a virtual X11 display; `assets/scripts` ships example systemd units for Xvfb and an XFCE session (`xfce4.service` is just one example session and can be replaced by the session of your choice).

```bash
sudo apt update && sudo apt install -y xvfb
sudo systemctl enable --now xvfb.service
```

To run the example XFCE session from `assets/scripts`:

```bash
sudo apt install -y xfce4 xfce4-terminal galculator mousepad \
  wmctrl xdotool xclip x11-utils x11-xserver-utils
sudo apt remove -y xfce4-screensaver
sudo systemctl enable --now xfce4.service
```

If you build the standalone backend binary, run it against that display (`-display=:1` for the example units) and open the frontend locally.

## Configuration

### `$XDG_CONFIG_HOME/thunderhead/config.json`

Configure multiple LLM providers and switch models in the UI. Default location: `~/.config/thunderhead/config.json`.

1. On first run the backend creates its directories and a starter `~/.config/thunderhead/config.json` (never overwriting existing data).
2. Or copy [config.example.json](../config.example.json) to `~/.config/thunderhead/config.json` and fill in your provider API keys.
3. `--data-dir` / `DATA_DIR` (single-root override), `--config` / `CONFIG_PATH` and `--session-logs` change where data lives.

CLI flags (`--provider`, `--key`, `--model`, `--base-url`) remain supported and override `config.json` for the specified provider.

### Data directories (XDG Base Directory Specification)

The backend keeps its files in the standard XDG locations (each `XDG_*_HOME` variable overrides its default):

| Path | `$XDG_…` | Contents |
| --- | --- | --- |
| `~/.config/thunderhead/config.json` | `XDG_CONFIG_HOME` (default `~/.config`) | Providers, API keys, default model |
| `~/.local/share/thunderhead/thunderhead.db` | `XDG_DATA_HOME` (default `~/.local/share`) | SQLite: users, workspaces, inventory, preferences (a legacy `useless-agent.db` is migrated on startup) |
| `~/.local/share/thunderhead/concept-space.db` | `XDG_DATA_HOME` | SQLite: learned concepts, weights, prototypes, prober scores |
| `~/.local/share/thunderhead/concept-space/samples/` | `XDG_DATA_HOME` | Teaching samples (PNG + `labels.json`) |
| `~/.local/share/thunderhead/artifacts/` | `XDG_DATA_HOME` | Task artifacts; recordings in `artifacts/session-recording/` |
| `~/.local/share/thunderhead/models/` | `XDG_DATA_HOME` | Downloaded models (e.g. `models/whisper/` for voice input) |
| `~/.local/state/thunderhead/logs/` | `XDG_STATE_HOME` (default `~/.local/state`) | Session logs, history, state |
| `~/.cache/thunderhead/` | `XDG_CACHE_HOME` (default `~/.cache`) | Regenerable caches |

`-data-dir` / `DATA_DIR` switches back to a single root directory (`config.json`, `logs/`, `artifacts/` inside it); `-config` / `CONFIG_PATH` names the config file directly.

### Example run (standalone)

```bash
./thunderhead --provider=deepseek --base-url="https://api.deepseek.com/v1" \
  --key=YOUR-API-KEY --model='deepseek-flash' \
  --display=:1 --ip=127.0.0.1 --port=8080
```

The other provider base URLs are in [config.example.json](../config.example.json).

## Using the UI

1. **Register / log in** — accounts are local to the backend's SQLite database; there is no external auth.
2. **Inventory** — add a server by its IP address (IPv4 or IPv6; the port is the backend port, by default `8080`). Quick-connect is also available from the workspace connection bar.
3. **Workspaces** — create a workspace, connect a session to a server, and add as many sessions as you like (one server per session; the same IP cannot be connected twice at the same time). `Alt+W` toggles the zoomed-out workspace overview.
4. **Run a task** — pick the engine (**Concept space**) and a model (with its thinking level, shown as `model · effort`) next to the chat, type the task and press `Enter`. Tasks run one at a time per session; further tasks are queued.
5. **While it runs** — `Ctrl+U` toggles user-assist (send guidance or move the cursor yourself), the task card has cancel and feedback controls, and the **Kill switch** at the bottom of the Workspaces sidebar cancels every task in every workspace.
6. **Streaming** — choose **Full** or **Delta** and the FPS next to the session toolbar; **Engine view** is in Settings → Engine debug.
7. **Hotkeys** — `F` fullscreen the selected session, `M` maximize it, `S` settings, `C` focus chat, `T` maximize tasks, `Ctrl+U` user-assist, `Ctrl+L` clear chat input, `Ctrl+h/j/k/l` session navigation, `Space+H/L` switch settings tabs.

### Secure tunnel to a remote server

```bash
ssh -p 22 -fN -o IPQoS=ef USERNAME@REMOTE-HOST-PUBLIC-IP -L 127.0.0.1:8080:127.0.0.1:8080
```

The video stream and everything else (except the LLM API queries) are not encrypted. If connecting to a remote machine, use an SSH tunnel or a private network. Streaming a full desktop at a high FPS is heavy on internet traffic — Delta mode is the default and sends only changed tiles.

### Microphone in a remote VM (SSH)

A headless VM has no microphone input device. To use the microphone of the
machine you are sitting at (the host) in Thunderhead running on the VM, run
[`assets/scripts/ssh-mic.sh`](../assets/scripts/ssh-mic.sh) **on the host**
(the Linux machine that has the microphone):

```bash
# on the host, from the repo checkout (or copy ssh-mic.sh there and run ./ssh-mic.sh):
./assets/scripts/ssh-mic.sh USERNAME@VM-HOST
```

The first run (or `./assets/scripts/ssh-mic.sh --setup USERNAME@VM-HOST`) makes one normal
SSH connection to the VM to copy a small receiver script to
`~/.cache/ssh-mic-recv.sh` and to add a dedicated SSH key
(`~/.ssh/ssh_mic_ed25519`) to the VM's `authorized_keys` with
`command="$HOME/.cache/ssh-mic-recv.sh",restrict,no-pty`. Streaming then uses
that key with `-T` and **no remote command**: the connection cannot run a
shell or any other command, open port forwards or allocate a terminal. The
audio is raw 16 kHz mono 16-bit PCM (32 KB/s); the SSH connection is marked
`-o IPQoS=ef` (DSCP Expedited Forwarding, low delay) with compression off.
That is packet marking — routers have to honour DSCP — not a hard realtime
guarantee (SSH runs over TCP).

On the VM the receiver feeds the stream into a virtual microphone named
`sshmic` (PipeWire/PulseAudio `module-pipe-source`) and makes it the default
source. Reload the Thunderhead UI and press the mic button — or pick `sshmic`
in the browser's microphone picker. `Ctrl-C` on the host stops the stream and
the VM removes `sshmic` and restores the previous default source.

Requirements:

* **VM**: PipeWire with `pipewire-pulse` (or PulseAudio) and its tools `pactl`
  and `pw-record` — any Linux desktop install has them.
* **Host**: a Linux mic capture tool (`pw-record`, `parec` or `arecord` —
  auto-detected) and plain SSH access (key or password) to the VM for the
  one-time setup.
* **Browser on the VM**: Chromium/Brave and Firefox both speak the PulseAudio
  protocol, so they see `sshmic` automatically. If the VM's desktop session
  was started without `XDG_RUNTIME_DIR` (common for VNC/headless sessions —
  `pavucontrol` then hangs on "Establishing connection to PulseAudio…", and
  Chromium/Brave see no audio devices at all), set it in the session
  (e.g. `~/.vnc/xstartup`):

  ```bash
  export XDG_RUNTIME_DIR="/run/user/$(id -u)"
  ```

  For the already-running session, `~/.config/pulse/client.conf` works
  without a logout (restart the browser afterwards):

  ```
  default-server = unix:/run/user/1000/pulse/native
  ```

No microphone or host at hand? Use **Settings → Voice → Emulate a microphone
(test with an audio file)** on the VM: an audio file is decoded in the browser
and fed through the same capture → Whisper → chat field → task pipeline at
real-time pace.

## Q&A

* **Can I use a local model?** Yes. Set the provider's `baseUrl` in `config.json` (or pass `--base-url`) to any OpenAI-compatible endpoint, e.g. `http://127.0.0.1:11434/v1`.
* **Does the engine need an LLM at all?** No — it can run without provider credentials. It resolves, plans and verifies locally and consults an LLM only as a fallback for knowledge it lacks or for requests it cannot map. If it does ask a model, a text-only one is enough — no vision model.
* **Does it need Tesseract or any OCR package?** No. It was removed; text is read from pixels via geometric letter forms and entropy.
* **Where does the name *useless-agent* still appear?** Only in compatibility for old installs (a legacy `useless-agent.db` is renamed to `thunderhead.db` on startup; old disposable containers labeled `uagent.disposable` are purged) and in the changelog.

## Demos

> [!NOTE]
> These recordings are from the earlier *useless-agent* era — old UI and the removed LLM-per-move *Default* engine. They show what the agent can do, not how the current UI looks.

`Prompt`: Open a web browser and go to deepseek.com

https://github.com/user-attachments/assets/6299f1b5-3c2e-493e-b67a-145487e14ffa

`Prompt`: Very detailed prompt to create a ping pong tcp client and server (neovim)

https://github.com/user-attachments/assets/370bdd7e-0955-4b1e-8e81-8ee3eb913e90

## Todo list

- [X] Standalone backend binary (no Tesseract; see [Standalone backend binary](#standalone-backend-binary-no-docker)).
- [X] Add stats about burned tokens.
- [X] Build a unified concept space (the **Concept space** engine, now the only engine).
- [X] Allow intervention in the execution process and provide guidance/additional instructions (user-assist).
- [ ] Allow LLM to spawn local 'thoughts', which would do/monitor something and then allow them to interrupt the main loop and inject their results into the thinking loop.
- [ ] Pause task execution.

## Problems & Ideas

* LLMs' context window/input size is so limiting; I want to shuffle in 100M tokens at each iteration.
* How to do reliable OCR? Don't do it at all — text is read from pixels as geometric letter forms confirmed by an entropy validator. The original idea was to find a single point where Linux renders fonts for the whole system and intercept it, to set something like an eBPF hook and get all text for free. `Turns out there is no single point of font rendering in Linux!` Each X11 client app is allowed to render fonts itself.
* How hard could it be to write a single function to recognize windows? They have unified patterns, right? `Wrong. Each window is allowed to draw its own header however they like.` I'm looking at you, Firefox.

# Thunderhead → Rust: porting guide

The Go backend in `backend/` is the reference. `backend-rs/` is the Rust port. **Do not
modify the Go code** — it is the specification and the side-by-side reference while the
port is in progress.

## Baseline

The Go backend at commit **`0b1a88b`** ("docs: name the benchmark baseline commit",
2027-01-01 11:10 UTC) is the frozen reference for the port — the **last commit before the
Rust port**. The port itself starts at `061178f` (workspace skeleton). `backend/` in this
tree is that Go code, unchanged; every `.rs` module maps to the matching Go file at
`0b1a88b`.

## Workspace

```
backend-rs/
  Cargo.toml                 workspace: all crates + pinned [workspace.dependencies]
  crates/
    th-core/                 Rect, Point, Rgb, Frame (RGBA image), Ctx (cancellation)
    th-config/               XDG paths + config.json            <- backend/internal/config
    th-storage/              data/state/cache dirs, artifacts    <- backend/internal/storage
    th-db/                   SQLite: users, sessions, inventory  <- backend/internal/db
    th-llm/                  LLM providers (HTTP + SSE)          <- backend/internal/llm
    th-x11/                  X11 windows, input, screen capture  <- internal/x11, xconn, mouse, screenshot
    th-vision/               image helpers                       <- internal/vision, internal/image
    th-video/                screen video tiles/delta            <- internal/video
    th-whisper/              whisper server manager              <- internal/whisper
    th-engine/               the concept-space engine            <- internal/execution-engine/concept-space/v1
    th-action/               action registry + executor          <- internal/action
    th-task/                 task manager, task state            <- internal/task, internal/execution-engine, internal/token
    thunderhead/             HTTP + WS API + `thunderhead` bin   <- internal/http, websocket, disposable, cmd/server
```

Dependencies are declared once in the workspace `Cargo.toml`; a crate uses
`foo.workspace = true`. Add new external crates to `[workspace.dependencies]` (tell the
coordinator in the notes file if you add one).

## The engine crate layout

Every Go file has one Rust module:

```
th-engine/src/
  lib.rs           `pub mod graph; pub mod space; ...` + `pub use <group>::*;`
  graph/mod.rs     concept, concept_revisions, revisions, memory, memory_recall,
                   semantic_memory, episode, goals, undo, teach, prototype
  graph/seed/      every seed*.go file
  space/           space, store, store_sqlite, artifacts, debug
  probe/           prober, probe, probers, pixels, prober_synth, letters, digits,
                   glyph_model, glyph_entropy, reference, entropy, scoring, layers, desktopdelta
  reason/          resolve, resolve_fs, semantic, semantic_engine, visual_hints, look,
                   look_resolve, followup, compound, think, plan, planner, eval, qa, sentinel, mistake
  apps/            terminal*, browser*, pagebar, cookiebanner, calc, calculator, editor,
                   neovim, image_editor, fmdepth, fmops, download_program, install_docs,
                   official_website, distro, privacy
  ui/              windowgeom, titlebar, taskbar, menuentry, pager, padlayout,
                   closedialog, savedialog, obstruction, reach
  runner/          engine, x11, x11mouse, x11say, x11win, interrupt, crash, crashdialog,
                   crashwatch, background_verify, bidir, health, root_launch
```

Every module starts with `use crate::*;` and every module is re-exported at the crate root
(`lib.rs`), so the crate behaves like the flat Go package: any module can use any item of
any other module without long paths. **Only the coordinator edits `lib.rs` / `mod.rs`** —
a module per Go file already exists as a stub, replace the stub's body.

## Naming: keep the Go names

Predictable names let parallel agents call each other's code without asking.

| Go | Rust |
|---|---|
| `type Concept struct{...}` | `pub struct Concept { ... }` (PascalCase) |
| `func (g *Graph) AddConcept(c *Concept)` | `pub fn add_concept(&self, c: &Concept)` (snake_case, receiver first) |
| fields `ConceptID`, `X0` | `concept_id`, `x0` |
| `const KindAction = "action"` | `pub const KIND_ACTION: &str = "action";` |
| package-level `func fooBar(...)` | `pub fn foo_bar(...)` |
| unexported Go func used across files (same package) | `pub fn`/`pub(crate) fn` |
| `map[string]any` | `HashMap<String, serde_json::Value>` |
| `[]string`, `[]T` | `Vec<String>`, `Vec<T>` |
| `nil` slice / map | empty `Vec`/`HashMap` (or `Option<...>` where nil is meaningful) |
| `*T` field that can be nil | `Option<Arc<T>>` / `Option<Box<T>>` |
| `time.Time` | `chrono::DateTime<chrono::Utc>` |
| `time.Duration` | `std::time::Duration` |
| `image.Point` | `th_core::Point` |
| `Rect` | `th_core::Rect` |
| `color.RGBA` | `[u8; 4]` (or `th_core::Rgb` for an RGB triple) |
| `image.Image` / `*image.RGBA` | `th_core::Frame` (RGBA, `w`/`h`/`data`), shared as `Arc<Frame>` |
| `ctx context.Context` | `ctx: &Ctx` (`th_core::Ctx`) |
| `ctx.Err() == nil` / `!= nil` | `ctx.is_live()` / `ctx.is_done()` |
| `context.Background()` | `Ctx::background()` |
| `context.WithTimeout(ctx, d)` | `ctx.with_timeout(d)` (returns a child `Ctx`; `child.cancel()` cancels) |
| `context.WithCancel(ctx)` | `ctx.with_cancel()` |
| `error` | `anyhow::Result<T>` (engine) or a `thiserror` enum (leaf crates) |
| `errors.New("x")`, `fmt.Errorf("...", a)` | `anyhow::anyhow!("...")`, `anyhow::bail!` |

Strings stay strings for concept/edge ids, kinds and relations (they are data in the
graph and on the wire) — do **not** turn them into enums.

## Ownership, sharing, concurrency (engine)

The Go engine shares `*Space`, `*Graph`, `*Observation` across goroutines and mutates
them through pointers. Rust version:

- `Space`, `Graph`, `Observation`, `LayerModel`, `ConceptMemory`, `StepState` are shared
  values: they use **interior mutability** — their public methods take `&self` and lock a
  private `std::sync::Mutex`/`RwLock` for the short critical section. Never hold a guard
  across a call to another method of the same object (locks are not re-entrant).
- Getters return cheap clones: `Graph::concept(id) -> Option<Arc<Concept>>`,
  `Graph::concepts() -> Vec<Arc<Concept>>`, `Graph::out(id, rel) -> Vec<Arc<Edge>>`.
  `Concept`/`Edge` are `Arc`-shared, mutated with `Arc::make_mut` (or through
  `Graph::update_*` helpers) and stored back.
- `Runner` (`runner/engine.rs`) belongs to one task: its methods take `&mut self` where
  the Go receiver mutates fields. It is never shared across threads.
- `Observation` is created per frame and shared as `Arc<Observation>` (evidence map,
  caches behind its own mutexes).
- Threads: `std::thread::spawn`; timeouts via `ctx`; sleeping via `std::thread::sleep`.
  The engine is **synchronous** (no async/await, no tokio) — the server runs it on
  dedicated threads.
- Deterministic iteration: use `BTreeMap`/ordered iteration wherever the Go code iterates
  a map to produce output that tests compare (Go maps are random; the Go tests must pass
  deterministically, so where Go iterates a map and the result is compared, the Go code
  sorts or the result is order-insensitive — mirror Go).
- Go `rand` → `rand` crate; the engine's deterministic rng seed (`Seed`) must be honoured.

## Images and fonts

- `th_core::Frame` is the owned RGBA image (row-major, 4 bytes/pixel); `at(x, y)` returns
  `[u8; 4]` (transparent black outside), `rgb(x, y)` returns `Rgb`.
- Fonts: Go uses `golang.org/x/image/font/opentype` + `golang.org/x/image/font` to
  rasterise glyphs into the reference glyph bank (`glyph_model.go`, `reference.go`).
  Rust uses `ab_glyph` (it parses the same TTF files). The embedded font
  `backend/internal/config/assets/fonts/JetBrainsMono-Regular.ttf` is copied to
  `backend-rs/crates/th-engine/assets/fonts/` and included with `include_bytes!`; system
  fonts are read from the same paths (`/usr/share/fonts/truetype/...`).
- Image decoding/encoding (`image::open`, `image::save_buffer`) uses the `image` crate.

## Leaf crates

- Public API with doc comments; typed errors via `thiserror`; `anyhow` only at the
  boundary.
- X11: `x11rb` (pure Rust). Window list/geometry/state/activation via EWMH
  (`_NET_CLIENT_LIST`, `_NET_WM_STATE`, `_NET_WM_NAME`, `_NET_ACTIVE_WINDOW`, ...);
  input via the XTEST extension (`x11rb::protocol::xtest::fake_input`); capture via
  `GetImage` on the root window (or `xwd` fallback).
- SQLite: `rusqlite` with `bundled` (no system dependency). Keep the exact schema of
  `backend/internal/db/db.go` and the engine's `store_sqlite.go` so a database file is
  interchangeable between the Go and Rust builds.
- Config: same `config.json` keys and the same XDG locations
  (`$XDG_CONFIG_HOME/thunderhead/config.json`, data/state/cache under
  `~/.local/share|state|cache/thunderhead`, `--data-dir` single-root override).
- HTTP API: same paths and JSON payloads as `backend/internal/http`.

## Tests

- Port the Go tests next to the code (`#[cfg(test)] mod tests`) — the 772 Go tests are the
  specification. Keep the Go test names (`TestCloseWindow` → `fn close_window()` inside
  `mod tests`, or `test_close_window`).
- Run tests with `./test.sh -p <crate> [--lib] [name] [-- --exact --test-threads=N]` from
  `backend-rs/` (a thin wrapper around `cargo test`). It raises the stack limit: rustc
  segfaults inside LLVM's debug-info codegen with the default 8 MB stack when it compiles
  the 170k-line `th-engine` test crate, so the test profile builds with
  `debug = "line-tables-only"` and `incremental = false` (incremental + debuginfo also
  crashed rustc). Plain `cargo test -p <crate>` works for the small crates.
- Crashes leave a backtrace: the test profile has line-table debug info, `RUST_BACKTRACE=1`
  is exported by `./test.sh`, and `test_support::crash_handler` installs a SIGSEGV / SIGBUS /
  SIGILL / SIGABRT / SIGFPE handler that prints a file:line stack trace on an alternate
  stack before the process dies with the same signal. A test that segfaults prints
  `=== th-engine test crashed: SIGSEGV ===` and the frames — read the topmost
  `th_engine::…` frame instead of guessing; `test_support::tests::segfault_prints_backtrace`
  (`#[ignore]`d) exercises the handler by hand.
- Timings: the Go tests use `waitScale = 0.5` (`TH_TEST_TIME_SCALE`). Rust tests must use
  the same scale knob and stay fast.
- Live/X11 tests are `#[ignore]`d by default (like the Go `-tags live` tests).

## Working in the shared checkout

- All agents share this checkout (`backend-rs/` inside the T3 worktree). **Only touch the
  files you own**; if a shared file must change, make the minimal change and note it in
  `/tmp/thunderhead-coord/rust-port.md`.
- Do **not** run git commands (no commit, no push) — the coordinator commits and merges.
- Don't run `cargo build` for the whole workspace repeatedly; use
  `cargo check -p <crate>` / `cargo test -p <crate>` (the shared `target/` dir is reused).
- Never read `assets/demos/`, `assets/img/`, `data/`, or any real credential file
  (`~/.config/thunderhead/config.json`, `~/.git-credentials`).
- Status: append a short status line to your section in `/tmp/thunderhead-coord/rust-port.md`
  when you finish a file/crate (what is done, what is left, blockers).

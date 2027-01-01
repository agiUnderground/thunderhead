# Rust port assessment

Question: can the Thunderhead backend (the Go code) be moved to Rust, and how would we know it
got faster?

> **Baseline for the port:** the Go backend at commit `0b1a88b` ("docs: name the benchmark
> baseline commit", 2027-01-01 11:10 UTC) — the last commit before the Rust port. The port
> started at `061178f` (workspace skeleton `backend-rs/`, since renamed to `backend/`); the Go backend stands at `0b1a88b` in git history — the frozen reference.

Short answer: **yes, it is feasible** — the dependency list is small and every dependency has a
mature Rust equivalent, and there is no exotic platform code beyond X11. It is not a small port
though: the backend is ~109 000 lines of Go (~96 000 of them the concept-space execution engine),
and most of that is tuned, rule-based pixel/text interpretation whose behaviour is pinned by 772
tests. The benchmarks added with this report (`docs/BENCHMARKS.md`) are the yardstick for a port.

## What would move

| Part | Lines (non-test) | Notes |
|---|---:|---|
| `internal/execution-engine/concept-space/v1` | 96 234 | the engine: observation, probers, letter/glyph reading, thinking, resolution, semantics, terminal/browser/editor knowledge, revision ledger. 115 files, 125 test files |
| `internal/http` | 2 286 | REST + WebSocket API the frontend talks to |
| `internal/llm` | 2 001 | 6 LLM providers (all OpenAI-compatible HTTP + SSE) |
| `internal/db` | 1 033 | SQLite schema/queries (revisions, tasks, users) |
| `internal/task`, `internal/action`, `internal/execution-engine` | 1 712 | task runner, action dispatch |
| `internal/whisper` | 802 | spawns an external whisper binary + model catalogue |
| `internal/config`, `storage` | 1 067 | JSON config in XDG dirs |
| `internal/video`, `image`, `screenshot`, `mouse`, `websocket`, `disposable`, `token` | ~1 500 | ffmpeg pipeline, image ops, robotgo wrappers |
| `internal/x11` (+ `pkg/x11`), `internal/vision` | ~1 200 | window list/geometry/activation, OCR/vision helpers |
| `cmd/*` | ~1 000 | server + small debug CLIs |
| `docker-controller` | 1 525 | separate small Go program (container lifecycle) |
| frontend (TypeScript/React) | 15 872 | stays TypeScript — out of scope |

## Dependencies → Rust

| Go dependency | Used for | Rust crate | Notes |
|---|---|---|---|
| `github.com/go-vgo/robotgo` | mouse/keyboard (XTest), screen capture, clipboard | `x11rb` (+ `xtest` extension) or `enigo`; capture via `x11rb` `GetImage` or `xcap` | **the only cgo dependency today**; Rust could drop the C toolchain requirement |
| `BurntSushi/xgb`, `jezek/xgb`, `xgbutil` | X11 window list, geometry, titles, activation (EWMH) | `x11rb` | pure-Rust X11 protocol client |
| `gorilla/websocket` + `net/http` | HTTP + WS server | `axum` (HTTP + ws) or `hyper` + `tokio-tungstenite` | same JSON protocol, so the frontend is untouched |
| `openai-go`, `deepseek-go` | LLM calls (streaming) | `reqwest` + `serde_json` (+ `eventsource-stream` for SSE) | all six providers are OpenAI-compatible chat-completions; no SDK needed |
| `golang.org/x/crypto` | bcrypt | `bcrypt` (or `argon2`) | |
| `golang.org/x/image` (`font/opentype`) | glyph rasterisation for the text reader / reference bank | `ab_glyph`, `fontdue` or `swash` | subtle fidelity risk — rasterisers differ by a few pixels; the pixel fixtures/tests are the check |
| `modernc.org/sqlite` | SQLite | `rusqlite` (bundled) or `sqlx` | same schema file, same queries |
| `gopsutil` | process/load info | `sysinfo` (or read `/proc`) | |
| `tidwall/gjson`, `sjson` | ad-hoc JSON edits | `serde_json`, `json-patch` | |
| std `regexp` | ~50 patterns for request/semantics parsing | `regex` | both RE2-style (no lookaround/backrefs), syntax compatible |

No C libraries are linked directly (no `import "C"` anywhere) — cgo only comes from robotgo's X11
calls. Everything else is ordinary: files, processes, sockets, JSON, SQLite, images.

## What is easy, what is hard

**Easy (mechanical, low risk):** config/XDG paths, storage, db, http/ws server, llm providers,
whisper wrapper, video/image plumbing, command-line tools, the revision ledger
(`concept_revisions.go`, ~1.3k lines, pure data structures).

**Medium:** X11 layer (window enumeration/geometry/activation, input injection) — small surface,
`x11rb` covers it, and a fallback of shelling out to `xdotool`/`import` is possible at first.

**Hard (most of the work and most of the risk):** the concept-space engine heuristics. The large
files are `engine.go` (7.7k), `think.go` (4.9k), `resolve.go` (4.7k), `probers.go` (4.4k),
`terminalfs.go` (3.7k), `browserui.go` (3.6k), `letters.go` (3.0k), `qa.go` (2.2k), `layers.go`
(2.2k), `semantic.go` (2.2k), `windowgeom.go` (1.8k), `glyph_model.go` (1.6k), `seed*.go` (~4k),
plus ~30 smaller files. They are dense `if`-rules, string/regex parsing, map lookups and pixel
loops — nothing Rust can't express, but it is a line-by-line translation of logic tuned by 772
tests and many captured screenshots. Rust's `regex`, `HashMap`, string handling and integer
arithmetic map cleanly onto this; the risk is behavioural drift, not language limits.

## Risks and mitigations

1. **Glyph/text reading fidelity** — the letter reader and glyph model match against a glyph
   reference bank rendered with `golang.org/x/image/font/opentype`. A different rasteriser
   (`ab_glyph`/`fontdue`) can shift a glyph by a pixel and change matches. Mitigation: keep the
   captured PNG fixtures (`testdata/bench/`, plus the existing testdata screens) and require the
   port to match the Go engine's readings on all of them before switching.
2. **Reasoning/heuristics drift** — the 772 tests (125 test files) are the specification;
   run them under `cargo test` as a golden suite, plus differential runs (same screen + prompt →
   same resolution/plan) against the Go binary on live captures.
3. **Concurrency** — the runner uses goroutines with per-step timeouts and polling
   (`PollBase/PollMax/MaxTime`). Rust needs `tokio` with the same timeouts; the test scale knob
   (`TH_TEST_TIME_SCALE`) must be kept so tests stay fast.
4. **LLM streaming** — replace `openai-go`/`deepseek-go` streaming with `reqwest` + SSE parser;
   verify each provider's response shape and JSON-mode quirks (the deepseek JSON-mode workaround is
   documented in `deepseek_provider.go`).
5. **Effort** — expect Rust to be roughly the same size (~90–120k lines, not a big reduction).
   A one-engineer full rewrite is ~3–4 months; a parallel team/agents ~4–8 weeks.

## Strategies

- **A. Incremental (recommended).** Put a Rust backend behind the same HTTP/WS API, same SQLite
  schema and same XDG directories. Port leaf packages first (config, storage, db, llm, whisper,
  x11, http), then the concept-space engine module by module, each one compared against the Go
  engine on the test fixtures, the 772 tests and the benchmark suite. Switch the compose service
  to the Rust binary once parity is reached; keep Go as the reference until then.
- **B. Full rewrite in one go.** Highest risk: no usable intermediate state, and all regression
  risk lands at one switch. Only worth it if we accept a long freeze of the engine's heuristic
  work (which is where the product still improves every round).
- **C. Stay on Go, use the benchmarks.** The benchmark already paid off: profiling
  `BenchmarkResolveLocal` showed tokenisation caching thrashed and resolving 30 prompts took
  4.4 s / 18.6 M allocs; fixing the cache made it 0.37 s / 2.65 M (12×). That was an algorithmic
  bug, not a language limit — more of those may be cheaper wins than a port.

## What to expect from the port (performance)

From the baseline in `docs/BENCHMARKS.md` (Ryzen 5 3600, Go 1.27.4):

- one full observation of a 1920×1080 desktop: 255 ms, 244 MB allocated, 659k allocs
- one full observation of a maximised browser page: 216 ms, 385 MB allocated, 1.18 M allocs
- page-text prober alone: 13 ms; letter reader per line: 61 µs; region entropy full frame: 76 µs
- resolution of 30 prompts: 387 ms (after the cache fix); semantics: 391 ms
- one end-to-end task on the fake desktop (`close the calculator`): 850 ms

The cost is dominated by pixel scanning + glyph matching algorithms, not by Go's runtime. A
faithful Rust port should be ~1.5–3× faster on the pixel loops (no bounds checks, tighter
allocation) and allocate far less per observation, but not 10× — a 10× win needs algorithmic
changes (fewer scans, better caches, early exits), which can be done in Go too. The benchmark
suite is the only way to tell the difference; run `./bench.sh` before and after.

## Recommendation

Feasible, worth doing only as an **incremental** port, and only after deciding whether the engine
work should continue in Go in parallel. Start by (1) keeping the benchmark suite as the contract,
(2) porting the small leaf packages + an empty Rust server that answers the same HTTP/WS API, and
(3) porting the engine's non-pixel core (resolve/semantics/ledger) first, measuring each step
against the baseline table.

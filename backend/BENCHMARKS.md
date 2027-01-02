# Rust engine benchmarks

`crates/th-engine/benches/engine.rs` is a port of the Go benchmark suite
(`backend/internal/execution-engine/concept-space/v1/bench_test.go` and the
revision-ledger benchmarks of `revisions_test.go`, see `docs/BENCHMARKS.md`):
the same 14 workloads, the same synthetic 1920x1080 screens drawn by the same
code, the same 30 `benchPrompts`, and the same revision primitives. No X
server, no clock, no network, so the numbers are directly comparable with the
Go baseline.

```sh
cd backend
cargo bench -p th-engine                       # ~1 s per benchmark
TH_BENCH_TIME_MS=500 cargo bench -p th-engine  # quick run (used below)
TH_BENCH_OPS=3 cargo bench -p th-engine        # fixed op count
```

The bench prints one line per workload: name, ns/op, ops/s.  `ResolveLocal`
also prints a sanity line (`ResolveLocal sanity: N/30 prompts resolved`).

## Baseline

Same machine for both columns: AMD Ryzen 5 3600 (6 cores / 12 threads), Linux
x86-64. Go: 1.27.4, `-benchtime=300ms`, commit `c9fcba9` (docs/BENCHMARKS.md,
one run). Rust: `--release` (opt-level 3, LTO off), `TH_BENCH_TIME_MS=500`.

The Rust bench reports `ns/op` **per prompt** for `ResolveLocal` and
`ParseSemantics` (the iteration resolves all 30 prompts, `ops_per_iter = 30`),
while the Go baseline's `ns/op` is for all 30 prompts in one operation — the
table below converts both to the same unit.

| Benchmark | Go | Rust port first run (ffdf908) | Rust now |
|---|---:|---:|---:|
| ObserveDesktop | 255 ms | 264 ms | **187 ms** ¹ |
| ObserveBrowserPage | 216 ms | 212 ms | **46 ms** |
| PageTextProber | 13.1 ms | 17.9 ms | **7.1 ms** |
| ReadLine | 61.2 µs | 86.1 µs | **0.16 µs** ² |
| RegionEntropy | 75.8 µs | 72.0 µs | **63.4 µs** |
| ResolveLocal (30 prompts) | 387 ms | 757 ms (25.2 ms/prompt) | **35 ms** (1.17 ms/prompt) |
| ParseSemantics (30 prompts) | 391 ms | 814 ms (27.1 ms/prompt) | **82 ms** (2.72 ms/prompt) |
| RunCloseWindowTask | 850 ms | 1252 ms | **184 ms** |
| RevisionRecord | 628.9 ns | 1 927.7 ns | 1 927.7 ns |
| RevisionRecordDedupe | 313.6 ns | 509.6 ns | 509.6 ns |
| ConceptAttributeRevision | 11 235 ns | 3 245.0 ns | 3 245.0 ns |
| FactSetUnchanged | 317.1 ns | 1 746.9 ns | 1 746.9 ns |
| RevisionStateAtVersion | 847.6 ns | 1 279.4 ns | 1 279.4 ns |
| RevisionSearch | 2 246 ns | 2 936.3 ns | 2 936.3 ns |

¹ 150 ms of it is the `3 × 50 ms` sleep in `Runner::observe` when the window
list comes back empty ("the X connection may not be up yet") — the bench's
fake window list is empty and Go has the same loop (its 255 ms includes it
too); the pixel work of an observation is ~37 ms.
² memo hit: the read box's content hash is memoised per observation (the
uncached path was made allocation-lean too, and the bench makes only a
handful of uncached calls).

Notes:

- **Observation**: the pixel work of a full 1920×1080 observation went from
  ~264 ms to ~37 ms on the desktop screen (entropy stamped histograms instead
  of a 2 KB memset per tile, row-major text bands, bulk pixel scans, vectorised
  `to_rgb`, memcmp `pix_equal`), and the browser page from 212 ms to 46 ms
  (letter-reading memo, single-pass page text bands, bulk PxScan loops).
- **Resolution / semantics**: the alias table (every alias tokenised and
  lemmatised once per graph state), lazy typo candidates, compiled regexes and
  precomputed on-screen programs took 30 prompts from 757 ms to 35 ms and from
  814 ms to 82 ms.
- **RunCloseWindowTask** (one whole task on the fake desktop) is 184 ms — the
  close path reuses the fresh full frame (two observations per task instead of
  five).
- **Revision ledger**: `ConceptAttributeRevision` is 3.5× faster than Go; the
  small per-record primitives (Record/Dedupe/FactSetUnchanged/StateAtVersion/
  Search) are slower in Rust (hash/clone of JSON `Value` payloads) — they are
  sub-2 µs operations, irrelevant next to observation cost.

### Debug bookkeeping and the engine-view snapshot

`Space::debug_active()` turns the engine's debug data collection off unless a UI
is looking at the engine's internals (a `/concept-space/state` or
`/concept-space/debug` request in the last 15 s, or the probed-pixels overlay).
The bench opens an in-memory test space, which keeps the recording **on** (like
a watching UI) — this is the "debug on" column below.

A/B run with the recording forced off (`Space::stop_debug()`, temporary switch),
3 rounds each, same machine:

| workload | debug on | debug off | delta |
|---|---:|---:|---:|
| RunCloseWindowTask (whole loop) | 186 ms | **160 ms** | ~−26 ms (~−14%) |
| ObserveDesktop (150 ms of it is the window-list retry sleep) | 184 ms | 176 ms | ~−7 ms (~−4%) |
| ObserveBrowserPage | 48 ms | 47.6 ms | within noise |

Most of the full-loop gap is `Runner::emit()`: it used to build the whole
`Snapshot` (on-screen instances with chains, episode, beliefs, memory view,
prober table) and serialise it on every observation/verify/finish, and broadcast
it to every `/ws` client (~253 KB each) — it is now built and sent only while
the UI is looking. **These numbers are dirty**: measured on a VM that shares the
host with other VMs and had the live stack running during the runs.

_Timing_ caveats: one run per benchmark on an idle machine; the Go numbers are
from `-benchtime=300ms`, the Rust numbers from `TH_BENCH_TIME_MS=500`.  The
observation workloads run only 1–3 ops per sample.

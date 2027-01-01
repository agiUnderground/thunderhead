# Engine benchmarks

`bench.sh` measures the execution engine (`backend/internal/execution-engine/concept-space/v1`)
on synthetic, deterministic inputs: no X server, no clock, no network, no LLM. The same inputs
therefore give directly comparable numbers across builds — and across languages, if the engine is
ever ported (see `docs/RUST-PORT-ASSESSMENT.md`).

```sh
./bench.sh                                  # everything, -benchtime 1s, plus the unit-test wall time
BENCHTIME=200ms SKIP_TESTS=1 ./bench.sh     # quick run
./bench.sh -run BenchmarkObserve            # pick workloads (a -bench regexp)
BENCH_OUT=docs/bench-results.txt ./bench.sh # save it
```

Each run prints the commit, host, CPU and Go version above the `ns/op`, `B/op`, `allocs/op`
table, so a result file is self-describing.

## Workloads

| Benchmark | What it measures (one op) |
|---|---|
| `BenchmarkObserveDesktop` | one full observation of a 1920×1080 desktop: panel with applications button, two windows with title bars and window buttons, two text labels — every prober and evaluator runs |
| `BenchmarkObserveBrowserPage` | one full observation of a maximised browser page: tab strip, toolbar, address bar, nav bar, heading, three gold buttons with red text, a three-column paragraph row (this is the `pixel.page-text` + `pixel.browser` path) |
| `BenchmarkPageTextProber` | the page text/link/button prober alone (`pixel.page-text`) on that page rect |
| `BenchmarkReadLine` | the letter reader (`readLine`) on one rendered text line |
| `BenchmarkRegionEntropy` | `RegionEntropy` sampling over a full 1920×1080 frame |
| `BenchmarkResolveLocal` | request → concept/action/params resolution (`ResolveLocalCtx`) for 30 representative prompts (menus, windows, workspace, calculator, browser page, tabs, terminal, files, follow-ups) with a browser page in context |
| `BenchmarkParseSemantics` | semantic frame parsing (`ParseSemantics`) of the same 30 prompts |
| `BenchmarkRunCloseWindowTask` | one whole task end to end on the fake desktop (`close the calculator`): observe → recognise → act → verify, including painting the fake screen |
| `BenchmarkRevisionRecord` / `RevisionRecordDedupe` / `ConceptAttributeRevision` / `FactSetUnchanged` / `RevisionStateAtVersion` / `RevisionSearch` | the revision ledger primitives (append, dedupe, attribute revision, fact-set unchanged, state at version, search) |

The 30 prompts are the `benchPrompts` slice at the top of
`backend/internal/execution-engine/concept-space/v1/bench_test.go`; a port must drive the same
list.

## Baseline

AMD Ryzen 5 3600 (6 cores / 12 threads), 12 cores visible, Go 1.27.4, `-benchtime=300ms`, commit
`c9fcba9` (includes the tokenize-memo fix below), one run per benchmark (the observation and
resolution workloads are heavy, so a single `-benchtime` iteration is the sample). `ns/op` are wall-clock per operation; `B/op` and
`allocs/op` are Go heap allocation counts (a port only needs to match `ns/op`).

| Benchmark | ns/op | B/op | allocs/op |
|---|---:|---:|---:|
| ObserveDesktop | 255 279 838 | 244 260 252 | 659 209 |
| ObserveBrowserPage | 215 602 914 | 385 112 148 | 1 175 082 |
| PageTextProber | 13 132 680 | 329 553 | 981 |
| ReadLine | 61 234 | 0 | 0 |
| RegionEntropy | 75 813 | 0 | 0 |
| ResolveLocal (30 prompts) | 387 373 322 | 118 847 616 | 2 654 601 |
| ParseSemantics (30 prompts) | 390 914 359 | 129 492 896 | 2 880 694 |
| RunCloseWindowTask | 850 464 496 | 339 954 680 | 2 363 888 |
| RevisionRecord | 628.9 | 559 | 6 |
| RevisionRecordDedupe | 313.6 | 208 | 2 |
| ConceptAttributeRevision | 11 235 | 2 454 | 29 |
| FactSetUnchanged | 317.1 | 0 | 0 |
| RevisionStateAtVersion | 847.6 | 384 | 3 |
| RevisionSearch | 2 246 | 7 840 | 15 |

Observation is the hot path: one observation of a full-screen browser page costs ~0.2 s of CPU and
allocates ~360 MB (short-lived; the heap itself stays bounded). Resolution was 4.4 s / 18.6 M
allocs for 30 prompts before the tokenize-memo fix below — the single largest cost in the engine.

## What the benchmarks already found

Profiling `BenchmarkResolveLocal` (`-cpuprofile`) put 59% of the time in `normalizeMeasures` ←
`tokenizeUncached`, because `Tokenize`'s memo table (`tokenizeMemoLimit = 8192`) was *cleared*
whenever it filled: the ontology has more than 8192 distinct alias strings, so the table thrashed
and every resolve re-tokenized every alias (all four `reMeasure*` regexes over and over).
Not clearing the table (stop inserting when full) and raising the limit to 65536:

* `ResolveLocal` 4.41 s → 0.37 s for 30 prompts (12×), allocs 18.6 M → 2.65 M
* `ParseSemantics` 4.93 s → 0.40 s (12×), allocs 21.2 M → 2.88 M

Next hotspot after that fix: `Graph.Ancestors` map lookups (~28% of the remaining resolve time).
The same technique — profile, find a hotspot the synthetic benchmark exposes, fix, re-measure — is
the intended workflow for this suite.

## Comparing a port

`backend/internal/execution-engine/concept-space/v1/testdata/bench/` holds golden inputs for the
two observation workloads (`desktop-1920x1080.png`, `browser-page-1920x1080.png`,
`browser-window.json`); the benchmarks draw the same pictures procedurally (font-dependent text) so
the PNGs are the exact images to replay from another language. To compare a Rust port:

1. Implement the same workloads over the same inputs: decode the PNG, build the same window JSON,
   call observation / page-text prober / readLine / entropy / resolution / semantics / one
   observe-act-verify task on the same 30 prompts.
2. Print `ns/op` per workload for the same op count (e.g. `-benchtime 1s` equivalent: run the
   workload in a loop, report median ns per op).
3. Diff the table against the baseline above on the same machine.

Allocation numbers have no direct Rust equivalent — compare `ns/op` (and use
`DHAT`/`valgrind --tool=massif` or Rust's `dhat` crate if allocation pressure is wanted).
The unit-test suite wall time is also recorded by `./bench.sh` (`./test.sh`, 16 parallel batches;
772 tests, ~71 s wall on this machine) as a second, coarser metric.

## Video pipeline (`th-video` / `th-core`) — round-6 optimisations

The screen stream (`/ws/video`, `/ws/webrtc`) encodes JPEG tiles (64x64) for the
changed regions and whole-frame JPEGs for keyframes / mostly-changed screens.
The micro-benchmark lives in `backend/crates/th-video/benches/delta.rs` and
prints ns/op, allocs/op and bytes/op for a synthetic 1920x1080 desktop:

```sh
cd backend && cargo bench -p th-video     # ~5 s, release profile
```

What changed (measured on the Ryzen 5 3600 box, load average ~5 from parallel
builds, one run per number; the before column is the same harness on the
previous code, the after column after all of the changes below):

| Workload (1920x1080) | before | after | |
|---|---:|---:|---|
| whole-frame JPEG encode (`differ_full_1080p`) | 46.2 ms, 18.3 MB alloc | 17.5 ms, 8.7 MB alloc | 2.6x |
| tile delta, 3 changed tiles (`differ_delta_3_tiles`) | 2.44 ms, 8.5 MB alloc | 1.40 ms, 26 KB alloc | 1.7x |
| tile delta, 12 changed tiles (`differ_delta_12_tiles`) | ≈2.8 ms (est.) | 1.8 ms | ~1.5x |
| unchanged frame (`differ_unchanged_1080p`) | 0.97–1.25 ms | 0.38 ms | 2.6x |
| `Frame::sub` 64x64 tile (`frame_sub_64x64`) | 8.8 µs | 0.53 µs | 16x |
| full-frame mode, unchanged screen | re-encode (~46 ms) | 0.93 ms (cached JPEG) | ~50x |

- **JPEG encoder**: `image`'s encoder is replaced by the pure-Rust
  `jpeg-encoder` crate (AVX2 fdct via its `simd` feature, 4:2:0 chroma at
  quality 70 — the same subsampling Go's `image/jpeg` used), and it encodes
  straight from the RGBA buffer / into the message buffer. No 8.3 MB
  `RgbaImage` copy per frame and no intermediate JPEG `Vec` per tile.
- **Tile copy**: tiles are row-copied into a reused scratch buffer instead of
  allocating a `Frame::sub` per tile; `Frame::sub` itself is now one memcpy
  per row (it was a per-pixel `at`/`set` loop).
- **Prev-frame buffer reuse**: `Differ` copies the new frame into its
  existing prev buffer instead of allocating 8.3 MB per frame.
- **Tile diff scan**: an unchanged frame is detected with one `memcmp`
  (0.38 ms vs ~1 ms); otherwise the diff walks the frame row by row with a
  per-tile dirty bitset (sequential memory access, dirty tiles skipped).
- **Full-frame mode (`/ws/webrtc?mode=full`)**: an unchanged frame reuses the
  previous JPEG payload instead of re-encoding it (only the header/seq is
  rebuilt) — the mode sends every frame, so a static screen cost ~46 ms/frame
  before.
- **`th-core`**: `#[inline]` on the small hot `Frame`/`Rect`/`Ctx` methods
  (cross-crate calls from `th-engine`/`th-x11`/`th-video`).
- **Release profile**: `lto = "thin"` + `codegen-units = 1` was measured on
  this bench and gave no reproducible gain (< 5 %, inside the run-to-run
  noise) while roughly doubling the release build time, so the profile is
  left at the defaults (`opt-level = 3`, no LTO).
- **Revision ledger** (`th-engine/src/graph/revisions.rs`): the dedupe
  fingerprint formats numbers into a stack buffer (no `to_string`/`format!`
  allocation per value), `record` takes one lock instead of two and does not
  clone the history key on the common (existing entity) path. The revision
  benchmarks move ~5–10 % (`RevisionRecord` 1.93 µs → 1.81 µs,
  `FactSetUnchanged` 1.75 µs → 1.68 µs even under a 3x higher machine load).

Live effect (same motion generator, 15 fps): `/ws/video` tile frames drop
from ~3.6 KB to ~2.5 KB (4:2:0) with the inter-frame gap p95 77 → 70 ms;
`/ws/video?engine=1` mean frame 34.3 KB → 27.4 KB, gap p95 76 → 73.5 ms.
The `/concept-space/frame?live=1&overlay=1` endpoint still encodes with
`image` (it lives in `thunderhead/src/concept_space.rs`); `th_video::encode_jpeg_frame`
is the drop-in fast encoder for it (~46 ms → ~17 ms per call at 1080p).

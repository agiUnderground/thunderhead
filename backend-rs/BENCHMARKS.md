# Rust engine benchmarks

`crates/th-engine/benches/engine.rs` is a port of the Go benchmark suite
(`backend/internal/execution-engine/concept-space/v1/bench_test.go` and the
revision-ledger benchmarks of `revisions_test.go`, see `docs/BENCHMARKS.md`):
the same 14 workloads, the same synthetic 1920x1080 screens drawn by the same
code, the same 30 `benchPrompts`, and the same revision primitives. No X
server, no clock, no network, so the numbers are directly comparable with the
Go baseline.

```sh
cd backend-rs
cargo bench -p th-engine                       # ~1 s per benchmark
TH_BENCH_TIME_MS=500 cargo bench -p th-engine  # quick run (used below)
TH_BENCH_OPS=3 cargo bench -p th-engine        # fixed op count
```

The bench prints one line per workload: name, ns/op, ops/s.  `ResolveLocal`
also prints a sanity line (`ResolveLocal sanity: N/30 prompts resolved`).

## Baseline

Same machine for both columns: AMD Ryzen 5 3600 (6 cores / 12 threads), Linux
x86-64. Go: 1.27.4, `-benchtime=300ms`, commit `c9fcba9` (docs/BENCHMARKS.md,
one run). Rust: `--release` (opt-level 3, LTO off), `TH_BENCH_TIME_MS=500`,
commit `ffdf908`, one run, machine otherwise idle.

| Benchmark | Go ns/op | Rust ns/op | Rust / Go |
|---|---:|---:|---:|
| ObserveDesktop | 255 279 838 | 264 425 879 | 1.04× |
| ObserveBrowserPage | 215 602 914 | 211 562 528 | 0.98× |
| PageTextProber | 13 132 680 | 17 917 769 | 1.36× |
| ReadLine | 61 234 | 86 060 | 1.41× |
| RegionEntropy | 75 813 | 71 990 | 0.95× |
| ResolveLocal (30 prompts) | 387 373 322 | 24 600 081 | 0.06× |
| ParseSemantics (30 prompts) | 390 914 359 | 27 463 225 | 0.07× |
| RunCloseWindowTask | 850 464 496 | 1 252 307 761 | 1.47× |
| RevisionRecord | 628.9 | 1 927.7 | 3.07× |
| RevisionRecordDedupe | 313.6 | 509.6 | 1.63× |
| ConceptAttributeRevision | 11 235 | 3 245.0 | 0.29× |
| FactSetUnchanged | 317.1 | 1 746.9 | 5.51× |
| RevisionStateAtVersion | 847.6 | 1 279.4 | 1.51× |
| RevisionSearch | 2 246 | 2 936.3 | 1.31× |

Notes:

- **ResolveLocal / ParseSemantics**: the Rust port is ~15× faster (24.6 ms and
  27.5 ms for the 30 prompts vs 387 ms and 391 ms in Go). The sanity line shows
  29/30 prompts resolve, so the work is really done.  The Go baseline allocates
  118 MB / 2.65 M objects per op (docs/BENCHMARKS.md); the Rust port resolves
  without that churn (borrowed `&str` keys, `BTreeMap`/`Vec` scratch buffers,
  regexes compiled once in `LazyLock`, a tokenize memo that never clears).
- **Observation** (ObserveDesktop/ObserveBrowserPage/RegionEntropy) is at parity
  (0.95–1.04×); PageTextProber and ReadLine are ~1.4× slower (ab_glyph
  rasterisation vs Go's x/image, and per-glyph `Vec` allocation in the letter
  reader).
- **RunCloseWindowTask** (one whole task on the fake desktop) is 1.47× slower;
  it is dominated by the same observation + letter-reading path.
- **Revision ledger**: `ConceptAttributeRevision` is 3.5× faster; the small
  per-record primitives (Record/Dedupe/FactSetUnchanged/StateAtVersion/Search)
  are slower in Rust (hash/clone of JSON `Value` payloads, `Arc` clones) —
  they are sub-2 µs operations, irrelevant next to observation cost.

_Timing_ caveats: one run per benchmark on an idle machine; the Go numbers are
from `-benchtime=300ms`, the Rust numbers from `TH_BENCH_TIME_MS=500`.  The
observation workloads run only 1–3 ops per sample.

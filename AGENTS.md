# Context & File Restrictions

- Never read, open, or inspect files in `assets/demos/` or `assets/img/` or `data/` unless explicitly requested by the user.
- Exclude `assets/demos/` and `assets/img/` and `data/` from file searches, directory traversals, and context gathering.

# Testing

- Run the test suite with the parallel runner: `./test.sh` (from the repo root). It compiles the
  concept-space package's test binary once, lists all its tests and runs them split across all cores
  as parallel shards (300+ tests finish in ~2 min instead of ~8 min serially). Pass a package or a
  filter if needed: `./test.sh ./internal/execution-engine/concept-space/v1 -run TestClose`.
  `SHARDS=N` sets the number of shards (default: all cores, max 12); per-test timings are cached in
  `/tmp` to balance the shards.
- During iteration on one test, plain `go test ./internal/execution-engine/concept-space/v1/ -run <Name> -count=1`
  is fine (fast, one test). Do NOT run the whole package serially with plain `go test` — it takes minutes.
- Many concept-space tests render synthetic screens and run the letter/digit readers (CPU-heavy): while
  the shards run concurrently a test can take several times longer than alone, so keep the runner
  `MaxTime` budget in new tests generous (>= 60s for tests that recognize rendered pixels).

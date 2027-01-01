# Context & File Restrictions

- Never read, open, or inspect files in `assets/demos/` or `assets/img/` unless explicitly requested by the user.
- Exclude `assets/demos/` and `assets/img/` from file searches, directory traversals, and context gathering.
- **Never read, open, inspect, print or otherwise pull into context any real credentials or config file that holds them** — `~/.config/thunderhead/config.json` (and any other `config.json` / `*.local.json` / `.env` / provider config that exists on the machine), `~/.git-credentials`, tokens, API keys, `data/` databases or logs — unless the user explicitly asks you to look at that file. Do not `cat`/`grep`/`sed` them, do not paste them into commands, logs, commit messages, notes or web pages, and do not copy their values anywhere (even to "check" a format — use `config.example.json` or a throwaway file you create with fake keys). When a task touches config handling, work with `config.example.json`, a `t.TempDir()` copy, or the code that parses it — never the live user config.
- Runtime data does not live in the repository: config is in `~/.config/thunderhead/`, data in `~/.local/share/thunderhead/`, state/logs in `~/.local/state/thunderhead/`, cache in `~/.cache/thunderhead/` (XDG base directories). Treat those directories like user home data: read only what a task explicitly needs (never secrets).

# Testing

- Run the test suite with the parallel runner: `./test.sh` (from the repo root). It compiles the
  concept-space package's test binary once, lists all its tests, packs them into a few balanced
  batches (longest tests first, from the cached per-test timings in `/tmp`) and hands batches to
  worker processes that pull the next batch as soon as they finish one — so a slow test never leaves
  the other workers idle at the end. The whole suite (470+ tests) takes well under a minute on an
  idle 12-core machine. Pass a package or a filter if needed:
  `./test.sh ./internal/execution-engine/concept-space/v1 -run TestClose`.
  - `SHARDS=N` workers (default: min(nproc, 8) — each test process holds a frame, the graph and the
    glyph reference bank, so far past the core count the workers thrash in GC/swap and the wall time
    gets *worse*).
  - `BATCHES_PER_WORKER=N` (default 2): fewer, bigger batches mean fewer process startups (each
    process builds the one-time glyph reference bank, ~0.6 s, and fills its phase-reference cache on
    the first tests it reads text in); more batches mean a shorter tail.
  - Per-test timings are cached in `/tmp/th-test-timings-<pkg>.txt` and refreshed after every run, so
    the packing gets better after the first run.
- During iteration on one test, plain `go test ./internal/execution-engine/concept-space/v1/ -run <Name> -count=1`
  is fine (fast, one test). Do NOT run the whole package serially with plain `go test` — it takes minutes.
- Many concept-space tests render synthetic screens and run the letter/digit readers (CPU-heavy): while
  the workers run concurrently a test can take several times longer than alone, so keep the runner
  `MaxTime` budget in new tests generous (>= 60s for tests that recognize rendered pixels). Under
  heavy machine load (other containers/agents busy) timing-sensitive tests can still flake; run
  `SHARDS=4 ./test.sh` to confirm a failure is just contention.
- The test timings are low by design: `waitScale` is 0.5 in tests (see `testscale_test.go`,
  `TH_TEST_TIME_SCALE` overrides it) and the tests' in-memory spaces skip writing the seeded catalog
  to the throwaway SQLite store (`openTestSpace`); a test that needs the real timings/persistence can
  set `TH_TEST_TIME_SCALE=1` or call `Open` directly.

# Commits

- Every commit that lands on `master` (author **and** committer) must be `agi <agi@localhost>` — the repo
  owner. Never set `--author`, never set `user.name` / `user.email` to an agent name, a model name or a
  tool name (no `r5b`, `deepseek`, `Codex`, `T3 Code`, …), neither in the worktree config nor with
  `git -c user.*`. The worktree already inherits `~/.gitconfig` (`agi <agi@localhost>`); just commit.
- If a commit was made with another identity, fix it before handing the branch over, e.g.
  `git commit --amend --reset-author --no-edit` (last commit) or
  `git rebase --exec 'git commit --amend --reset-author --no-edit' <base>`.
- Keep commit subjects descriptive; no agent-id prefixes in merge commits either.

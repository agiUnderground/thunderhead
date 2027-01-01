# Context & File Restrictions

- Never read, open, or inspect files in `assets/demos/` or `assets/img/` unless explicitly requested by the user.
- Exclude `assets/demos/` and `assets/img/` from file searches, directory traversals, and context gathering.
- **Never read, open, inspect, print or otherwise pull into context any real credentials or config file that holds them** — `~/.config/thunderhead/config.json` (and any other `config.json` / `*.local.json` / `.env` / provider config that exists on the machine), `~/.git-credentials`, tokens, API keys, `data/` databases or logs — unless the user explicitly asks you to look at that file. Do not `cat`/`grep`/`sed` them, do not paste them into commands, logs, commit messages, notes or web pages, and do not copy their values anywhere (even to "check" a format — use `config.example.json` or a throwaway file you create with fake keys). When a task touches config handling, work with `config.example.json`, a `t.TempDir()` copy, or the code that parses it — never the live user config.
- Runtime data does not live in the repository: config is in `~/.config/thunderhead/`, data in `~/.local/share/thunderhead/`, state/logs in `~/.local/state/thunderhead/`, cache in `~/.cache/thunderhead/` (XDG base directories). Treat those directories like user home data: read only what a task explicitly needs (never secrets).

# Testing

The backend is Rust: the cargo workspace lives in `backend/` (13 crates; the engine is `th-engine`,
the server binary is `crates/thunderhead` → `thunderhead`).

- Run tests through the wrapper from the repo root: `./test.sh -p th-engine --lib -- --test-threads=3`.
  It raises the stack limit (rustc segfaults with the default 8 MB stack when it codegens the
  170k-line `th-engine` test crate with debug info), exports `RUST_BACKTRACE=1` and runs `cargo test`.
  The test profile has `debug = "line-tables-only"` and `incremental = false`; a full `th-engine`
  test build takes ~1m45s.
- Run the `th-engine` tests with `--test-threads=3` (or `=1`): they share process-wide state (the
  default Space, memo caches), so a higher thread count makes timing-sensitive tests flake under
  load. The other crates are quick: `./test.sh --workspace --exclude th-engine`.
- Never run a blanket `cargo test --workspace` (it re-runs `th-engine` at the default thread count),
  and do not run builds/benches while the engine suite is running (CPU contention makes the
  timing-sensitive tests flake).
- Iterating on one test: `./test.sh -p th-engine --lib <name> -- --exact --test-threads=1`.
- The test timings are low by design: `waitScale` is 0.25 in tests (`TH_TEST_TIME_SCALE` overrides it).
- Benchmarks: `./bench.sh` (cargo bench, release; numbers vs the Go baseline in
  `docs/BENCHMARKS.md`).
- The Docker stack: `./build.sh` builds the images and starts the stack (backend :8080, frontend
  :3001); `./backend/live-build.sh [--watch]` rebuilds the binary into `backend/target/live-bin`,
  which the container runs live (`start.sh` restarts only the app when the binary changes).
- Do not put cargo target dirs under `/tmp` (tmpfs).

# Commits

- Every commit that lands on `master` (author **and** committer) must be `agi <agi@localhost>` — the repo
  owner. Never set `--author`, never set `user.name` / `user.email` to an agent name, a model name or a
  tool name (no `r5b`, `deepseek`, `Codex`, `T3 Code`, …), neither in the worktree config nor with
  `git -c user.*`. The worktree already inherits `~/.gitconfig` (`agi <agi@localhost>`); just commit.
- If a commit was made with another identity, fix it before handing the branch over, e.g.
  `git commit --amend --reset-author --no-edit` (last commit) or
  `git rebase --exec 'git commit --amend --reset-author --no-edit' <base>`.
- Keep commit subjects descriptive; no agent-id prefixes in merge commits either.

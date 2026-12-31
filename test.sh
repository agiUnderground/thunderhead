#!/usr/bin/env bash
# Parallel Go test runner with dynamic scheduling.
#
#   ./test.sh [package]          (default: ./internal/execution-engine/concept-space/v1)
#   ./test.sh ./internal/... -run 'TestClose'
#
# Go runs the tests of one package one after another (t.Parallel is not used in
# the concept-space suite). This compiles the package's test binary once, lists
# its tests, packs them into small batches (longest tests first, from the
# cached per-test timings) and hands batches to WORKERS processes that pull the
# next batch as soon as they finish one — so a slow test on one worker never
# leaves the others idle at the end. Per-test timings are cached in /tmp and
# kept up to date after every run.
#
# Environment:
#   SHARDS        number of parallel worker processes (default: min(nproc, 8),
#                 capped by the free memory: a test process peaks around
#                 ~1 GB, so workers are cut when other work fills the box —
#                 the kernel's OOM killer otherwise takes a batch mid-run)
#   BATCHES_PER_WORKER target batches per worker: larger = fewer process
#                 startups (each pays the one-time glyph reference bank and
#                 fills the phase-reference cache on its first tests) at the
#                 cost of a coarser tail; default 2
#   RUN           only tests matching this regex (go test -run syntax)
#   TIMEOUT       per-batch timeout (default 30m)
set -euo pipefail
cd "$(dirname "$0")/backend"
PKG="${1:-./internal/execution-engine/concept-space/v1}"
if [ $# -gt 0 ]; then shift; fi
RUN="" TIMEOUT="30m"
while [ $# -gt 0 ]; do
  case "$1" in
    -run) RUN="${2:-}"; shift 2 ;;
    -run=*) RUN="${1#-run=}"; shift ;;
    -timeout) TIMEOUT="${2:-30m}"; shift 2 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
PKG_DIR="$(go list -f '{{.Dir}}' "$PKG")"
WORKERS="${SHARDS:-$(nproc 2>/dev/null || echo 8)}"
# The suite is memory-hungry per process (a frame, the graph, the glyph
# reference bank): far past the core count the workers thrash in GC/swap and
# the wall time gets worse, not better — cap the default at 8.
[ -z "${SHARDS:-}" ] && [ "$WORKERS" -gt 8 ] && WORKERS=8
[ "$WORKERS" -gt 12 ] && WORKERS=12
if [ -z "${SHARDS:-}" ] && [ -r /proc/meminfo ]; then
  # Memory-aware default: keep ~1.5 GB for the desktop and the rest of the
  # machine (live containers, agents), ~1 GB per worker (a worker peaks near
  # 1 GB when it runs the pixel-heavy tests). A quiet box still gets the full
  # 8; a busy one runs fewer workers instead of being OOM-killed.
  AVAIL_MB="$(awk '/^MemAvailable:/{print int($2/1024)}' /proc/meminfo 2>/dev/null || echo 0)"
  if [ "$AVAIL_MB" -gt 0 ]; then
    MEM_WORKERS="$(( (AVAIL_MB - 1536) / 1000 ))"
    [ "$MEM_WORKERS" -lt 1 ] && MEM_WORKERS=1
    if [ "$MEM_WORKERS" -lt "$WORKERS" ]; then
      echo "test.sh: ${AVAIL_MB} MB available — capping workers ${WORKERS} -> ${MEM_WORKERS} (SHARDS=N overrides)"
      WORKERS="$MEM_WORKERS"
    fi
  fi
fi
echo "test.sh: ${WORKERS} worker(s) (SHARDS=${SHARDS:-default}, $(awk '/^MemAvailable:/{print int($2/1024)}' /proc/meminfo 2>/dev/null || echo 0) MB available)"
BATCHES_PER_WORKER="${BATCHES_PER_WORKER:-2}"
TMP="$(mktemp -d /tmp/th-test-XXXXXX)"
TEST_BIN="$TMP/pkg.test"
go test -c -o "$TEST_BIN" "$PKG"
TEST_BIN="$TEST_BIN" PKG_DIR="$PKG_DIR" WORKERS="$WORKERS" RUN="$RUN" TIMEOUT="$TIMEOUT" \
BATCHES_PER_WORKER="$BATCHES_PER_WORKER" \
TIMINGS_FILE="/tmp/th-test-timings-$(basename "$PKG_DIR").txt" TMP="$TMP" python3 - <<'PY'
import os, queue, re, subprocess, sys, threading, time

binp = os.environ["TEST_BIN"]
cwd = os.environ["PKG_DIR"]
workers = int(os.environ["WORKERS"])
runpat = os.environ.get("RUN", "")
timeout = os.environ["TIMEOUT"]
batches_per_worker = int(os.environ["BATCHES_PER_WORKER"])
tfile = os.environ["TIMINGS_FILE"]
tmp = os.environ["TMP"]

tests = subprocess.run([binp, "-test.list", ".*"], cwd=cwd, capture_output=True, text=True).stdout.split()
tests = [t for t in tests if t.startswith("Test")]
if runpat:
    pat = re.compile(runpat)
    tests = [t for t in tests if pat.search(t)]
if not tests:
    print("no tests matched", file=sys.stderr)
    sys.exit(1)

dur = {}
if os.path.exists(tfile):
    for line in open(tfile, errors="ignore"):
        p = line.split()
        if len(p) == 2:
            try: dur[p[0]] = float(p[1])
            except ValueError: pass

# Pack the tests into a few balanced batches (longest first, each to the
# least-loaded batch) and let workers pull the next batch as they finish.
# Few batches mean few process startups (each process builds the one-time
# glyph reference bank); a few batches per worker keeps the tail short.
nb = max(1, min(len(tests), workers * max(1, batches_per_worker)))
loads = [0.0] * nb
bins = [[] for _ in range(nb)]
for t in sorted(tests, key=lambda t: (-dur.get(t, 5.0), t)):
    i = min(range(nb), key=lambda i: (loads[i], i))
    bins[i].append(t)
    loads[i] += dur.get(t, 5.0)
order = sorted(range(nb), key=lambda i: (-loads[i], i))
batches = [bins[i] for i in order if bins[i]]

print(f"{len(tests)} tests in {len(batches)} batches, {workers} workers (est. serial ~{sum(dur.get(t, 5.0) for t in tests):.0f}s)", flush=True)

t0 = time.time()
q = queue.Queue()
for i, b in enumerate(batches):
    q.put((i, b))
lock = threading.Lock()
state = {"done": 0, "fails": [], "dur": dict(dur)}

def worker():
    while True:
        try:
            bi, batch = q.get_nowait()
        except queue.Empty:
            return
        bt0 = time.time()
        pat = "^(" + "|".join(re.escape(t) for t in batch) + ")$"
        out = f"{tmp}/batch-{bi}.log"
        with open(out, "w") as f:
            p = subprocess.run([binp, "-test.run", pat, "-test.count=1", "-test.v", "-test.timeout", timeout],
                               cwd=cwd, stdout=f, stderr=subprocess.STDOUT)
        dt = time.time() - bt0
        log = open(out, errors="ignore").read()
        got = {m.group(1): float(m.group(2)) for m in re.finditer(r"^--- (?:PASS|FAIL|SKIP): (\S+) \(([\d.]+)s\)", log, re.M)}
        with lock:
            state["done"] += 1
            state["dur"].update(got)
            failed = re.findall(r"^\s*--- FAIL: (\S+)", log, re.M)
            if p.returncode != 0 or failed or len(got) < len(batch):
                state["fails"].append((bi, p.returncode, failed, out))
                print(f"batch {bi}: FAIL rc={p.returncode} tests={failed[:8]} ({len(batch) - len(got)} missing) "
                      f"in {dt:.1f}s  (log: {out})", flush=True)
            else:
                os.remove(out)
                print(f"batch {bi}: ok {len(batch)} tests in {dt:.1f}s  [{state['done']}/{len(batches)}]", flush=True)

threads = [threading.Thread(target=worker, daemon=True) for _ in range(min(workers, len(batches)))]
for th in threads: th.start()
for th in threads: th.join()

try:
    with open(tfile, "w") as f:
        for k, v in state["dur"].items():
            f.write(f"{k} {v:.2f}\n")
except OSError:
    pass

fails = state["fails"]
print(f"TOTAL {time.time()-t0:.1f}s wall — {len(tests)} tests, {len(fails)} failing batch(es)", flush=True)
if fails:
    for bi, rc, failed, out in fails:
        print(f"---- batch {bi} tail ({out})")
        print("\n".join(open(out, errors="ignore").read().splitlines()[-30:]))
    sys.exit(1)
PY
rm -rf "$TMP"

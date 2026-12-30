#!/usr/bin/env bash
# Parallel Go test runner.
#
#   ./test.sh [package]          (default: ./internal/execution-engine/concept-space/v1)
#   ./test.sh ./internal/... -run 'TestClose'
#
# Go runs the tests of one package one after another (t.Parallel is not used in
# the concept-space suite). This compiles the package's test binary once, lists
# its tests and runs them split into SHARDS independent processes at the same
# time — the whole concept-space suite (300+ tests, ~8 min serially) finishes in
# ~2 min on this machine. Per-test timings are cached in /tmp and reused to
# balance the shards.
#
# Environment:
#   SHARDS   number of parallel shards (default: min(nproc, 12))
#   RUN      only tests matching this regex (go test -run syntax)
#   TIMEOUT  per-shard timeout (default 30m)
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
SHARDS="${SHARDS:-$(nproc 2>/dev/null || echo 8)}"
[ "$SHARDS" -gt 12 ] && SHARDS=12
TMP="$(mktemp -d /tmp/th-test-XXXXXX)"
TEST_BIN="$TMP/pkg.test"
go test -c -o "$TEST_BIN" "$PKG"
TEST_BIN="$TEST_BIN" PKG_DIR="$PKG_DIR" SHARDS="$SHARDS" RUN="$RUN" TIMEOUT="$TIMEOUT" \
TIMINGS_FILE="/tmp/th-test-timings-$(basename "$PKG_DIR").txt" TMP="$TMP" python3 - <<'PY'
import os, re, subprocess, sys, time

binp = os.environ["TEST_BIN"]
cwd = os.environ["PKG_DIR"]
n = int(os.environ["SHARDS"])
runpat = os.environ.get("RUN", "")
timeout = os.environ["TIMEOUT"]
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

loads = [0.0] * n
shards = [[] for _ in range(n)]
for t in sorted(tests, key=lambda t: -dur.get(t, 10.0)):
    i = min(range(n), key=lambda i: loads[i])
    shards[i].append(t)
    loads[i] += dur.get(t, 10.0)
print(f"{len(tests)} tests, {n} parallel shards (est. load {max(loads):.0f}s, serial ~{sum(loads):.0f}s)", flush=True)

t0 = time.time()
procs = []
for i, sh in enumerate(shards):
    pat = "^(" + "|".join(re.escape(t) for t in sh) + ")$"
    out = f"{tmp}/shard-{i}.log"
    f = open(out, "w")
    p = subprocess.Popen([binp, "-test.run", pat, "-test.count=1", "-test.v", "-test.timeout", timeout],
                         cwd=cwd, stdout=f, stderr=subprocess.STDOUT)
    procs.append((i, p, out, f, sh))

fails = []
newdur = dict(dur)
for i, p, out, f, sh in procs:
    rc = p.wait(); f.close()
    log = open(out, errors="ignore").read()
    for m in re.finditer(r"^--- (?:PASS|FAIL|SKIP): (\S+) \(([\d.]+)s\)", log, re.M):
        newdur[m.group(1)] = float(m.group(2))
    failed = re.findall(r"^\s*--- FAIL: (\S+)", log, re.M)
    if rc != 0:
        fails.append((i, rc, failed, out))
        print(f"shard {i}: FAIL rc={rc} tests={failed[:8]}  (log: {out})", flush=True)
    else:
        print(f"shard {i}: ok ({len(sh)} tests)", flush=True)
    if rc == 0:
        try: os.remove(out)
        except OSError: pass

try:
    with open(tfile, "w") as f:
        for k, v in newdur.items():
            f.write(f"{k} {v:.2f}\n")
except OSError:
    pass

print(f"TOTAL {time.time()-t0:.1f}s wall — {len(tests)} tests, {len(fails)} failing shard(s)", flush=True)
if fails:
    for i, rc, failed, out in fails:
        print(f"---- shard {i} tail ({out})")
        print("\n".join(open(out, errors="ignore").read().splitlines()[-30:]))
    sys.exit(1)
PY
rm -rf "$TMP"

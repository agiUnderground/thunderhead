#!/usr/bin/env bash
# Benchmark runner for the concept-space execution engine.
#
#   ./bench.sh                          # all engine benchmarks (-benchtime 1s, -benchmem)
#   BENCHTIME=100ms ./bench.sh          # quicker
#   ./bench.sh -run BenchmarkObserve    # only some workloads
#   BENCH_OUT=docs/bench-results.txt ./bench.sh
#
# Prints machine info + a Go benchmark table (ns/op, B/op, allocs/op) so two
# builds -- or a port of the engine to another language implementing the same
# workloads (see docs/BENCHMARKS.md and testdata/bench/) -- can be compared
# line by line.  Also measures the parallel unit-test suite (./test.sh).
set -euo pipefail
cd "$(dirname "$0")/backend"
PKG=./internal/execution-engine/concept-space/v1
BT="${BENCHTIME:-1s}"
OUT="${BENCH_OUT:-}"

{
  echo "# bench $(date -u +%Y-%m-%dT%H:%M:%SZ)  commit $(git rev-parse --short HEAD 2>/dev/null || echo -)"
  echo "# host  $(uname -srm)  $(nproc) cores"
  echo "# cpu   $(grep -m1 'model name' /proc/cpuinfo 2>/dev/null | cut -d: -f2- | sed 's/^ *//' || echo '?')"
  echo "# go    $(go version | awk '{print $3}')"
  echo "#"
  go test -run '^$' -bench . -benchmem -benchtime="$BT" "$@" "$PKG" 2>/dev/null | grep -E '^Benchmark|^PASS|^ok'
} | tee ${OUT:+"$OUT"}

if [ $# -eq 0 ] && [ -z "${SKIP_TESTS:-}" ]; then
  echo "#"
  echo "# unit-test suite (./test.sh, parallel):"
  (cd .. && ./test.sh 2>&1 | grep -E '^TOTAL')
fi

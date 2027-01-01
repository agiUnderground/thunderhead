#!/usr/bin/env bash
# Benchmark runner for the concept-space execution engine (release build).
#
#   ./bench.sh                     # all engine benchmarks (1 s each)
#   BENCHTIME=300ms ./bench.sh     # quicker run (TH_BENCH_TIME_MS)
#   TH_BENCH_OPS=3 ./bench.sh      # fixed op count per benchmark
#   ./bench.sh --bench Resolve     # only some workloads (cargo bench args)
#
# Prints one line per benchmark: name, ns/op, ops/s. Results compared with the
# original Go baseline: docs/BENCHMARKS.md and backend/BENCHMARKS.md.
set -euo pipefail
cd "$(dirname "$0")/backend"
if [ -n "${BENCHTIME:-}" ]; then
  case "$BENCHTIME" in
    *ms) export TH_BENCH_TIME_MS="${BENCHTIME%ms}" ;;
    *s) export TH_BENCH_TIME_MS=$(( ${BENCHTIME%s} * 1000 )) ;;
  esac
fi
exec cargo bench -p th-engine --bench engine "$@"

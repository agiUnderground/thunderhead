#!/bin/sh
# Rust test runner for the backend cargo workspace.
#
# Raises the stack limit before invoking cargo: with the default 8 MB stack
# rustc segfaults when it codegens the debug-info for this crate (170k lines
# with the tests), so the test profile builds with `debug = "line-tables-only"`
# and needs the extra stack. RUST_BACKTRACE=1 and the SIGSEGV handler in
# test_support make a panic or a signal crash print a file:line backtrace.
#
# Usage: ./test.sh -p th-engine --lib [test-filter] [-- --test-threads=N]
set -e
cd "$(dirname "$0")"
ulimit -s 524288 2>/dev/null || true
export RUST_MIN_STACK="${RUST_MIN_STACK:-67108864}"
export RUST_BACKTRACE="${RUST_BACKTRACE:-1}"
exec cargo test "$@"

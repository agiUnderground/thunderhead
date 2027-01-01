#!/bin/sh
# Test runner for the Rust backend (cargo workspace in backend/).
#
#   ./test.sh -p th-engine --lib -- --test-threads=3    # the engine suite
#   ./test.sh --workspace --exclude th-engine           # the other crates
#   ./test.sh -p th-engine --lib <name> -- --exact --test-threads=1
#
# The real runner is backend/test.sh (raises the stack limit for rustc, sets
# RUST_BACKTRACE=1 and runs cargo test).
exec "$(dirname "$0")/backend/test.sh" "$@"

#!/bin/sh
# Every check a change must pass. None of these put a sustained load on the PC.
set -e
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
# The shared logic must keep compiling for Windows.
cargo check -p ds-core --target x86_64-pc-windows-gnu
echo "all checks passed"

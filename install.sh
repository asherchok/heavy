#!/bin/bash
# Build heavy and set it up for Claude Code. The swap is atomic, so running jobs are unaffected.
set -e
cd "$(dirname "$0")"
PATH="$HOME/.cargo/bin:$PATH" cargo build --release -j4
target/release/heavy install
~/.local/bin/heavy --version

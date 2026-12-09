#!/usr/bin/env bash
# rust-core.yml, job `test` on macOS arm64: type-check the workspace for the other macOS
# architecture, so the universal build of the release cannot break unnoticed.
set -euo pipefail

target="${CROSS_TARGET:?CROSS_TARGET is required}"

# The toolchain is the one selected by mise (RUSTUP_TOOLCHAIN) or by rust-toolchain.toml.
rustup target add "$target"
cargo check --locked --workspace --target "$target"

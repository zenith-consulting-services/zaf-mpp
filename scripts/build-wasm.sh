#!/usr/bin/env bash
# Part of zaf-mpp. Licensed under the GNU Lesser General Public License,
# version 2.1 or later.
#
# Builds the C interface (src/ffi.rs) as a standalone WebAssembly module,
# zaf_mpp.wasm, for wasm32-unknown-unknown: no wasm-bindgen, no imports,
# size-optimised (`wasm-release` profile in Cargo.toml). Panics abort on
# this target, so a panic traps the call; the host discards the instance
# and creates a new one (see src/ffi.rs).
#
# Why a static library plus a separate link: cfb depends on web-time,
# which pulls wasm-bindgen into a wasm32-unknown-unknown build. A plain
# `cdylib` build would then export wasm-bindgen's glue and import
# `__wbindgen_placeholder__` functions that only the wasm-bindgen CLI can
# provide. zaf-mpp never reaches that code (cfb uses web-time only when
# writing files), so linking with an explicit export list lets the linker
# drop it, and the module exports exactly `memory` and the functions
# below and imports nothing. rust-objcopy then removes the one leftover,
# wasm-bindgen's `__wasm_bindgen_unstable` custom section.
#
# Usage: scripts/build-wasm.sh [output-dir]   (default: target/wasm)
# Needs: rustup target add wasm32-unknown-unknown (rust-lld ships with the
# toolchain).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$SCRIPT_DIR/.."
OUT_DIR="${1:-$ROOT/target/wasm}"
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)" # resolve a relative path before the cd below

EXPORTS=(
  zaf_mpp_abi_version
  zaf_mpp_version
  zaf_mpp_parse_project
  zaf_mpp_parse
  zaf_mpp_stream_open
  zaf_mpp_stream_next
  zaf_mpp_stream_close
  zaf_mpp_free_string
  zaf_mpp_alloc
  zaf_mpp_dealloc
)

cd "$ROOT"
cargo rustc --lib --locked --target wasm32-unknown-unknown --profile wasm-release \
  --crate-type staticlib

# Wherever cargo built to (CARGO_TARGET_DIR or config included).
TARGET_DIR="$(cargo metadata --format-version 1 --no-deps |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
LIB="$TARGET_DIR/wasm32-unknown-unknown/wasm-release/libzaf_mpp.a"

HOST="$(rustc -vV | sed -n 's/^host: //p')"
TOOLS="$(rustc --print sysroot)/lib/rustlib/$HOST/bin"

# Same flags rustc passes for a wasm32-unknown-unknown cdylib (1 MiB stack
# placed first, no entry point), with only our exports. No
# --allow-undefined: any import the exports could reach fails the link.
"$TOOLS/rust-lld" -flavor wasm \
  -z stack-size=1048576 --stack-first --no-entry \
  --gc-sections -O2 --strip-all \
  "${EXPORTS[@]/#/--export=}" \
  -o "$OUT_DIR/zaf_mpp.wasm" \
  "$LIB"
"$TOOLS/rust-objcopy" --remove-section=__wasm_bindgen_unstable "$OUT_DIR/zaf_mpp.wasm"

echo "built $OUT_DIR/zaf_mpp.wasm ($(wc -c < "$OUT_DIR/zaf_mpp.wasm" | tr -d ' ') bytes)"

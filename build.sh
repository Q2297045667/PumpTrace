#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
: "${WASI_SDK_PATH:?Set WASI_SDK_PATH to the WASI SDK root}"
export WASI_SYSROOT="$WASI_SDK_PATH/share/wasi-sysroot"
export CC_wasm32_wasip3="$WASI_SDK_PATH/bin/wasm32-wasip3-clang"
export AR_wasm32_wasip3="$WASI_SDK_PATH/bin/llvm-ar"
# Exercise the embedded packs with the same parser used at plugin startup.
cargo test --locked -p pumptrace-i18n --test catalog --target "$(rustc --print host-tuple)"
cargo build --locked -p pumptrace --release --target wasm32-wasip3
wasm="${CARGO_TARGET_DIR:-target}/wasm32-wasip3/release/pumptrace.wasm"
wasm-tools validate "$wasm"
interfaces=$(wasm-tools component wit "$wasm")
grep -Fq 'export pumpkin:plugin/metadata@0.2.0;' <<<"$interfaces"
grep -q 'import wasi:filesystem/types@0.3' <<<"$interfaces"
mkdir -p dist
cp "$wasm" dist/PumpTrace.wasm
cp tools/check-player-saves.py dist/
cp crates/pumptrace-storage/LICENSE crates/pumptrace-storage/NOTICE dist/
(cd dist && sha256sum PumpTrace.wasm check-player-saves.py > SHA256SUMS && sha256sum --check SHA256SUMS)

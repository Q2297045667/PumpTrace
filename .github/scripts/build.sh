#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Adapted from Pumpkin_Agent/templates/wasm-plugin for PumpTrace.
set -euo pipefail
source .github/plugin.env

target=wasm32-wasip3
: "${WASI_SDK_PATH:?Set WASI_SDK_PATH to the WASI SDK root}"
export WASI_SYSROOT="$WASI_SDK_PATH/share/wasi-sysroot"
export CC_wasm32_wasip3="$WASI_SDK_PATH/bin/wasm32-wasip3-clang"
export CXX_wasm32_wasip3="$WASI_SDK_PATH/bin/wasm32-wasip3-clang++"
export AR_wasm32_wasip3="$WASI_SDK_PATH/bin/llvm-ar"

metadata=$(cargo metadata --locked --format-version 1 --filter-platform "$target")
jq -e --arg version "$PUMPKIN_SDK_VERSION" '
    [.packages[] | select(.name == "pumpkin-plugin-api") | .version] == [$version]
' <<<"$metadata" >/dev/null || { echo "Expected pumpkin-plugin-api $PUMPKIN_SDK_VERSION" >&2; exit 1; }
component=$(jq -er --arg pkg "$CARGO_PACKAGE" --arg target "$target" '
    .target_directory as $dir
    | [.packages[] | select(.name == $pkg) | .targets[] | select(.crate_types | index("cdylib")) | .name]
    | if length == 1 then "\($dir)/\($target)/release/\(.[0]).wasm"
      else error("Expected one cdylib target for Cargo package \($pkg)") end' <<<"$metadata")

cargo clippy --release --locked --workspace --lib --target "$target" -- -D warnings
cargo build --release --locked --package "$CARGO_PACKAGE" --lib --target "$target"
wasm-tools validate "$component"
wasm-tools component wit --no-docs "$component" | awk -v expected="$PUMPKIN_WIT_VERSION" '
    $1 == "import" && $2 ~ /^wasi:/ {
        if ($2 !~ /@0\.3\.[0-9]+;$/) {
            print "Expected WASI 0.3 for " $0 > "/dev/stderr"
            failed = 1
        }
        if ($2 ~ /^wasi:filesystem\/types@/) filesystem = 1
    }
    $1 == "export" && $2 == "pumpkin:plugin/metadata@" expected ";" { metadata = 1 }
    END {
        if (!metadata) print "Missing pumpkin:plugin/metadata@" expected > "/dev/stderr"
        if (!filesystem) print "Missing WASI filesystem import" > "/dev/stderr"
        exit (failed || !metadata || !filesystem)
    }'

sections=$(wasm-tools objdump "$component")
for notice in LICENSE NOTICE; do
    grep -Fq "custom \"pumptrace.storage.$notice\"" <<< "$sections" || { echo "Missing $notice" >&2; exit 1; }
done

mkdir -p target
stage=$(mktemp -d target/.plugin-build.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
cp -- "$component" "$stage/$PLUGIN_NAME.wasm"
(cd "$stage" && sha256sum "$PLUGIN_NAME.wasm" > SHA256SUMS && sha256sum -c SHA256SUMS)
rm -rf -- target/release-assets
mv -T -- "$stage" target/release-assets

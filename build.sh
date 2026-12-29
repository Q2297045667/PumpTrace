#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
cargo test --locked -p pumptrace-i18n --test catalog --target "$(rustc --print host-tuple)"
bash .github/scripts/build.sh
mkdir -p dist
cp target/release-assets/PumpTrace.wasm tools/check-player-saves.py crates/pumptrace-storage/{LICENSE,NOTICE} dist/
(cd dist && sha256sum PumpTrace.wasm check-player-saves.py LICENSE NOTICE > SHA256SUMS && sha256sum --check SHA256SUMS)

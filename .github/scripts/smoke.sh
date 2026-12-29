#!/usr/bin/env bash
# Boot an isolated server with only the release component and an empty SQLite database.
set -euo pipefail
version=${1:?expected plugin version}
assets=${2:-target/release-assets}
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
if [[ -n ${PUMPKIN_BIN:-} ]]; then
    pumpkin=$(realpath "$PUMPKIN_BIN")
else
    pumpkin=$work/pumpkin
    curl -fsSL --retry 3 -o "$pumpkin" 'https://github.com/Pumpkin-MC/Pumpkin/releases/download/0.3.0%2B26.4-26.70/pumpkin-X64-Linux'
    echo "2faa9a85fe88d8d11769e2d9fd470ca16a649e9d96ca4efbc4be7f8ca9751739  $pumpkin" | sha256sum -c
    chmod +x "$pumpkin"
fi
mkdir -p "$work/plugins/data/PumpTrace"
cp "$assets/PumpTrace.wasm" "$work/plugins/"
sed 's/^download_translations = true$/download_translations = false/' config.toml >"$work/plugins/data/PumpTrace/config.toml"
cd "$work"
cat >pumpkin.toml <<'TOML'
allow_nether = false
allow_end = false
[networking.java]
address = "127.0.0.1:0"
view_distance = 3
simulation_distance = 3
[networking.bedrock]
enabled = false
[networking.lan_broadcast]
enabled = false
[update_checker]
enabled = false
[telemetry]
enabled = false
[plugins]
enabled = true
ask_permission_confirmation = false
[plugins.overrides.PumpTrace]
enabled = true
allow_unsigned = true
allowed_permissions = ["fs.read.data", "fs.write.data", "http.outbound", "network.dns", "network.tcp.connect", "network.udp.bind"]
TOML

export RUST_LOG=info RAYON_NUM_THREADS=2 TOKIO_WORKER_THREADS=2 NO_COLOR=1
printf 'pt status\nstop\n' | timeout --kill-after=10s 150s "$pumpkin" 2>&1 | tee boot.log
grep -Fq "Loaded PumpTrace ($version)" boot.log
grep -Fq 'PumpTrace: SQLite history ready' boot.log
grep -Fq "PumpTrace $version · SQLite" boot.log
test -s plugins/data/PumpTrace/history.sqlite3

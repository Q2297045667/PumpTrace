#!/usr/bin/env bash
# Run once against the two fresh, disposable databases provided by Actions.
set -euo pipefail
cd "$(dirname "$0")/../.."

host=$(rustc --print host-tuple)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

run_database_test() {
    local name=$1
    shift
    cargo test --locked --target "$host" "$@" -- --ignored --exact "$name" --format pretty --color never |
        tee "$work/result"
    # Cargo also succeeds when a filter matches zero tests.
    if ! grep -Fxq "test $name ... ok" "$work/result"; then
        echo "Expected $name to run and pass." >&2
        exit 1
    fi
}

test_database() {
    local backend=$1 transport=$2 port=$3
    local prefix="PUMPTRACE_TEST_${transport^^}" address=127.0.0.1 account=pumptrace
    echo "Testing $backend on $address:$port"
    unset "${prefix}_CA_PEM"
    export "${prefix}_HOST=$address" "${prefix}_PORT=$port" "${prefix}_DATABASE=$account"
    export "${prefix}_USERNAME=$account" "${prefix}_PASSWORD=$account"
    run_database_test "$transport" -p pumptrace-storage --test transport

    export PUMPTRACE_TEST_JOURNAL="$work/$backend"
    mkdir "$PUMPTRACE_TEST_JOURNAL"
    {
        sed '/^\[database\]$/,$d' config.toml
        cat <<EOF
[database]
backend = "$backend"
host = "$address"
port = $port
database = "$account"
username = "$account"
password = "$account"
tls = false
EOF
    } >"$PUMPTRACE_TEST_JOURNAL/config.toml"
    run_database_test storage::integration::remote_journal -p pumptrace --lib
}

test_database mysql mysql 3306
test_database postgresql postgres 5432

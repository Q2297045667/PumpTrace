#!/usr/bin/env bash
# Exercise retries and conflicting releases offline. Only the HTTP client is replaced.
set -euo pipefail
sandbox=$(mktemp -d)
trap 'rm -rf -- "$sandbox"' EXIT
ln -s "$PWD/.github" "$sandbox/.github"
cd "$sandbox"
export GITHUB_SERVER_URL=https://github.com GITHUB_REPOSITORY=test/PumpTrace
export GITHUB_OUTPUT="$PWD/output" GITHUB_STEP_SUMMARY="$PWD/summary"
export MARKET_PLUGIN_ID=42 MARKET_TOKEN=test PLUGIN_VERSION=1.2.3 RELEASE_TAG=v1.2.3
export fixture=$PWD
mkdir release-assets
printf 'sample' > release-assets/PumpTrace.wasm
(cd release-assets && sha256sum PumpTrace.wasm >SHA256SUMS)
MARKET_SHA256=$(cut -d' ' -f1 release-assets/SHA256SUMS)
export MARKET_SHA256
echo '{"id":42,"name":"PumpTrace","status":"draft","versions":[]}' >listing

curl() {
    local method output metadata
    while (($# > 1)); do
        case $1 in
            --request) method=$2 ;;
            --output) output=$2 ;;
            --form-string) metadata=${2#metadata=} ;;
        esac
        shift
    done
    echo "$method $1" >> "$fixture/requests"
    case "$method $1" in
        'GET '*/plugins/42)
            if [[ ${dashboard_only:-} == true ]]; then printf 404; return; fi
            cp "$fixture/listing" "$output"
            ;;
        'GET '*/user/analytics?*) jq '{timeSeries:[{id, name, version, status}]}' "$fixture/listing" >"$output" ;;
        'PUT '*/plugins/42)
            jq -en --argjson m "$metadata" --arg sha "$MARKET_SHA256" '
                {id:42, name:"PumpTrace", status:"draft", version:$m.version,
                 versions:[{version:$m.version, track:$m.track, release_notes:$m.releaseNotes}],
                 wasm_security:{sha256:$sha}}' >"$fixture/listing"
            echo '{}' >"$output"
            ;;
        'GET '*/42/readiness)
            jq -n --arg api "${fixture_api:-0.2.0}" --argjson ready "${ready:-true}" \
                '{canPublish:$ready, binaryReady:true, binaryVersion:"1.2.3", apiVersion:$api}' >"$output"
            ;;
        'POST '*/42/publish)
            jq '.status = "under_review"' "$fixture/listing" >"$output"
            cp "$output" "$fixture/listing"
            ;;
        *) return 1 ;;
    esac
    printf 200
}
export -f curl

market=.github/scripts/publish-market.sh
bash "$market" upload
grep -Fxq needs_review=true output
grep -Fxq "sha256=$MARKET_SHA256" output
if ready=false bash "$market" review || fixture_api=0.2.1 bash "$market" review; then
    echo 'Review accepted an incomplete listing or mismatched API.' >&2
    exit 1
fi
dashboard_only=true bash "$market" review >dashboard.log
grep -Fq "Studio hides the draft checksum" dashboard.log
if grep -q '^POST ' requests; then exit 1; fi
bash "$market" review
bash "$market" review
bash "$market" upload
grep -Fxq needs_review=false output
cp listing original
for change in '.version = "1.2.4" | .status = "published"' '.wasm_security.sha256 = "other"' '.name = "Other"'; do
    jq "$change" original >listing
    if bash "$market" upload; then
        echo "Unexpected success with $change" >&2
        exit 1
    fi
done
cp original listing
if dashboard_only=true bash "$market" upload; then
    echo 'Retried a version whose source could not be verified.' >&2
    exit 1
fi
echo 'modified' >>release-assets/PumpTrace.wasm
if bash "$market" upload; then
    echo 'Accepted an altered GitHub attachment.' >&2
    exit 1
fi
[[ $(grep -c '^PUT ' requests) == 1 && $(grep -c '^POST ' requests) == 1 ]]

#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Adapted from Pumpkin_Agent/templates/wasm-plugin for PumpTrace.
# Upload a checked GitHub release or submit its existing Studio listing for review.
set -euo pipefail

source .github/plugin.env
asset="$PLUGIN_NAME.wasm"

# Report a publishing error and stop before making further requests.
fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

[[ ${MARKET_PLUGIN_ID:-} =~ ^[1-9][0-9]*$ ]] || fail 'Set the Actions repository variable PUMPKIN_MARKET_PLUGIN_ID under Variables to the numeric ID from the Studio management URL.'
: "${MARKET_TOKEN:?Set the PUMPKIN_MARKET_TOKEN repository secret.}"
[[ ${PLUGIN_VERSION:-} =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || fail 'Expected a stable GitHub release version.'
api=https://market.pumpkinmc.org/api
plugin_url="$api/plugins/$MARKET_PLUGIN_ID"
response=$(mktemp)
trap 'rm -f "$response"' EXIT

# Keep the response body and HTTP status so a hidden draft can use the Studio lookup.
request() {
    local method=$1 url=$2
    shift 2
    http_status=$(curl --silent --show-error --max-time 120 --request "$method" \
        --header "Authorization: Bearer $MARKET_TOKEN" --output "$response" \
        --write-out '%{http_code}' "$@" "$url")
}

# Accept a successful Studio response and show the API error on a failed operation.
require_success() {
    if [[ $http_status != 2?? ]]; then
        fail "Pumpkin Market $1 returned HTTP $http_status $(jq -c '.error // .message // empty' "$response" 2>/dev/null || true)"
    fi
}

# Read the listing state. Studio can hide draft details even from a scoped API key.
read_listing() {
    hidden=false
    request GET "$plugin_url"
    if [[ $http_status == 403 || $http_status == 404 ]]; then
        hidden=true
        request GET "$api/user/analytics?timeframe=Lifetime&plugin_id=$MARKET_PLUGIN_ID"
        require_success 'listing lookup (hidden drafts require analytics:read)'
        listing=$(jq -ce --arg id "$MARKET_PLUGIN_ID" \
            'first(.timeSeries[] | select(((.plugin_id // .id) | tostring) == $id)) | .id = (.plugin_id // .id)' \
            "$response") || fail 'The configured listing was not found in the developer dashboard.'
    else
        require_success 'listing lookup'
        listing=$(cat "$response")
    fi
    jq -e --arg id "$MARKET_PLUGIN_ID" --arg name "$PLUGIN_NAME" '(.id | tostring) == $id and .name == $name' \
        <<< "$listing" >/dev/null || fail "The configured Market listing does not identify $PLUGIN_NAME."
    current=$(jq -r '.version // empty' <<< "$listing")
    status=$(jq -er '.status' <<< "$listing")
    case $status in
        draft|rejected|under_review|published) ;;
        *) fail "Unknown Pumpkin Market listing status: $status" ;;
    esac
}

# Studio can hide the version history of a draft. A fresh PUT is then the only
# evidence of the file used. Never repeat a PUT to resolve an ambiguous retry.
verify_binary() {
    [[ $current == "$PLUGIN_VERSION" ]] || fail "Market reports version '$current' instead of $PLUGIN_VERSION."
    if [[ $hidden == false ]]; then
        jq -e --arg v "$PLUGIN_VERSION" --arg notes "$notes" --arg sha "$digest" '
            [.versions[] | select(.version == $v)] as $matching |
            ($matching | length) == 1 and $matching[0].track == "stable" and
            $matching[0].release_notes == $notes and .wasm_security.sha256 == $sha and
            (.wasm_security.plugin_metadata.version // .version) == $v
        ' <<< "$listing" >/dev/null || fail 'Market history, file checksum or embedded version does not match the GitHub release.'
    else
        echo '::warning::Studio hides the draft checksum. Verify the SHA-256 in Studio and submit the listing manually.'
        echo '商店未返回文件摘要，已暂停自动送审。请在 Studio 核对 SHA-256 后手动送审。' >> "$GITHUB_STEP_SUMMARY"
    fi
    needs_review=false
    if [[ $hidden == false && ( $status == draft || $status == rejected ) ]]; then needs_review=true; fi
    request GET "$plugin_url/readiness"
    require_success 'readiness check'
    jq -e --arg v "$PLUGIN_VERSION" --arg api "$PUMPKIN_WIT_VERSION" '
        .binaryReady == true and .binaryVersion == $v and .apiVersion == $api
    ' "$response" >/dev/null || fail 'The current Market binary version or Pumpkin API does not match the release.'
}

case ${1:-} in
    upload)
        [[ $RELEASE_TAG == "v$PLUGIN_VERSION" ]] || fail 'Expected a stable GitHub release tag.'
        cd release-assets
        checksum=$(sha256sum -- "$asset")
        printf '%s\n' "$checksum" | cmp - SHA256SUMS || fail "The GitHub release checksum does not match $asset."
        digest=${checksum%% *}
        ;;
    review)
        digest=${MARKET_SHA256:-}
        [[ $digest =~ ^[a-f0-9]{64}$ ]] || fail 'Missing verified release checksum.'
        ;;
    *) fail 'Expected upload or review.' ;;
esac
notes=$(printf '更新记录 / Release notes\n%s/releases/tag/v%s\nSHA-256: %s' "$GITHUB_SERVER_URL/$GITHUB_REPOSITORY" "$PLUGIN_VERSION" "$digest")
read_listing

if [[ $1 == upload ]]; then
    if [[ $current == "$PLUGIN_VERSION" ]]; then
        [[ $hidden == false ]] || fail 'This version exists but its source cannot be confirmed. Check the draft in Studio.'
        echo 'Checking the existing Market version without re-uploading.'
    else
        if jq -e --arg v "$PLUGIN_VERSION" 'any(.versions[]?; .version == $v)' <<< "$listing" >/dev/null; then
            fail 'That version is in the listing history but is no longer current.'
        fi
        if [[ $current =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] && ! printf '%s\n' "$current" "$PLUGIN_VERSION" | sort -VC; then
            fail "Refusing to replace the newer Market release $current."
        fi
        metadata=$(jq -cn --arg version "$PLUGIN_VERSION" --arg notes "$notes" \
            '{version: $version, track: "stable", releaseNotes: $notes}')
        request PUT "$plugin_url" --form "wasm=@$asset;type=application/wasm" --form-string "metadata=$metadata"
        require_success 'stable version upload'
        for delay in 0 2 5; do
            sleep "$delay"
            read_listing
            if [[ $current == "$PLUGIN_VERSION" ]]; then break; fi
        done
    fi
    verify_binary
    printf 'needs_review=%s\nplugin_id=%s\nsha256=%s\n' "$needs_review" "$MARKET_PLUGIN_ID" "$digest" >> "$GITHUB_OUTPUT"
else
    verify_binary
    if [[ $needs_review == true ]]; then
        jq -e '.canPublish == true' "$response" >/dev/null || \
            fail "Complete the listing in Studio, then re-run the review job: $(jq -c '.missingRequirements' "$response")"
        request POST "$plugin_url/publish"
        require_success 'review submission'
        status=$(jq -er '.status | select(. == "under_review" or . == "published")' "$response") || fail 'Unexpected review status.'
    fi
fi
printf 'Pumpkin Market [#%s](https://market.pumpkinmc.org/dashboard/manage-plugin/%s) · %s · %s · SHA-256 %s\n' \
    "$MARKET_PLUGIN_ID" "$MARKET_PLUGIN_ID" "$PLUGIN_VERSION" "$status" "$digest" | tee -a "$GITHUB_STEP_SUMMARY"

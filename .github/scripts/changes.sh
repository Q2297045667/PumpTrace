#!/usr/bin/env bash
# Print the same commit list for Actions and the GitHub release.
set -euo pipefail

base=${PREVIOUS_SHA:-}
if [[ ${BUILD_CHANNEL:-} == release ]]; then
    base=$(git describe --tags --abbrev=0 --match 'v[0-9]*' --exclude "${RELEASE_TAG:-}" HEAD 2>/dev/null || true)
fi

echo '### 提交记录 / Changes'
echo
range=(-1 HEAD)
if [[ -n $base ]] && git rev-parse --verify --quiet "$base^{commit}" >/dev/null &&
    [[ $(git rev-parse "$base^{commit}") != "$(git rev-parse HEAD)" ]]; then
    range=(--max-count=100 --reverse "$base..HEAD")
fi
# Keep commit titles as plain text, even if they contain Markdown.
git log --format='%H %s' "${range[@]}" | while read -r sha subject; do
    subject=${subject:0:160}
    # shellcheck disable=SC2016 # Literal Markdown code spans.
    printf -- '- [`%s`](%s/%s/commit/%s) `%s`\n' "${sha:0:12}" \
        "$GITHUB_SERVER_URL" "$GITHUB_REPOSITORY" "$sha" "${subject//\`/\'}"
done

#!/usr/bin/env bash
# A released CHANGELOG section never changes: from the newest tag's heading to
# the end, CHANGELOG.md is byte-identical to the same span at that tag. A line
# cherry-picked into a released section fails here, not in a reader's hands.
#
#   script/changelog_released.sh [REPO]   # REPO defaults to this script's repo
set -euo pipefail

cd "${1:-$(dirname "$0")/..}"

tag="$(git describe --tags --abbrev=0 2>/dev/null)" || {
  echo "changelog: no tag found, so nothing says which sections are released" >&2
  exit 1
}
version="${tag#v}"

# From the line `## <version>` (alone, or followed by a space) to the end;
# exits 3 when no line is that heading.
released() {
  awk -v h="## $version" '
    !found && (index($0, h " ") == 1 || $0 == h) { found = 1 }
    found { print }
    END { if (!found) exit 3 }
  '
}

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

released <CHANGELOG.md >"$scratch/now" || {
  echo "changelog: CHANGELOG.md has no '## $version' heading for $tag" >&2
  exit 1
}
git show "$tag:CHANGELOG.md" | released >"$scratch/then" || {
  echo "changelog: $tag's CHANGELOG.md has no '## $version' heading" >&2
  exit 1
}
if ! cmp -s "$scratch/then" "$scratch/now"; then
  echo "changelog: a section released by $tag changed; new entries go under ## Unreleased:" >&2
  diff "$scratch/then" "$scratch/now" >&2 || true
  exit 1
fi

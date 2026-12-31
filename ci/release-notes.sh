#!/bin/sh
# Prints the notes of a release, or of a candidate for it, from the checked
# out commit: docs/releases/blessh-vX.Y.Z.md if there is one (what users
# must know when upgrading), then the commits since the last release. The
# tag need not exist yet.
#
#   ci/release-notes.sh <tag>
set -eu
release=${1%-rc.*}
[ ! -f "docs/releases/$release.md" ] || cat "docs/releases/$release.md"
# The last release is the one before it by version. Its tag may be on a
# release branch, which the history of this one does not contain.
prev=$({ git tag --list 'blessh-v*' | grep -v -e '-rc\.' || true; echo "$release"; } |
    sort -uV | awk -v r="$release" '$0 == r { print p } { p = $0 }')
if [ -n "$prev" ]; then
    printf '\n**Commits**\n\n'
    git log --no-merges --format='- %s' "$prev..HEAD"
fi

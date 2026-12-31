#!/bin/sh
# Completes a directory with the built packages to the files of a release:
# adds install.sh for the tag and SHA256SUMS.
#
# GitHub replaces the ~ in the name of an uploaded file by a dot. The files
# are renamed here in the same way, so that install.sh and SHA256SUMS have
# the names that are served. The version inside a package keeps its ~.
#
#   ci/release-files.sh <dir> <tag>
set -eu
dir=$1 tag=$2
for f in "$dir"/*~*; do
    [ ! -e "$f" ] || mv "$f" "$dir/$(basename "$f" | tr '~' .)"
done
# The formula of a release goes to the Homebrew tap, that of a candidate
# next to its files, for a local tap.
case $tag in *-rc.*) [ ! -d "$dir/homebrew" ] || mv "$dir"/homebrew/*.rb "$dir/" ;; esac
rm -rf "$dir/homebrew" "$dir/SHA256SUMS"
"$(dirname "$0")/../packaging/linux/render-install.sh" "$dir" "$tag" > "$dir/install.sh"
cd "$dir"
sums=$(sha256sum -- *)
echo "$sums" | tee SHA256SUMS

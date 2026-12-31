#!/bin/sh
# Writes a formula for a macOS release tarball to stdout:
#
#   packaging/homebrew/render.sh <formula> <tarball> [url]
#
# <formula> is a template here without .rb.in (blessh). The URL
# defaults to the tarball's asset in the GitHub release of the tag CI
# builds, else of the workspace version (tag blessh-vX.Y.Z). Homebrew reads
# the version from the file name (blessh-X.Y.Z-macos.tar.gz).
set -eu
formula=$1 tarball=$2
dir=$(dirname "$0")
ver=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$dir/../../Cargo.toml" | head -n 1)
tag=blessh-v$ver
[ "${GITHUB_REF_TYPE:-}" != tag ] || tag=$GITHUB_REF_NAME
url=${3:-https://github.com/lomalkin/blessh/releases/download/$tag/$(basename "$tarball")}
sha=$(shasum -a 256 "$tarball" | cut -d' ' -f1)
sed -e "s|@URL@|$url|" -e "s|@SHA256@|$sha|" "$dir/$formula.rb.in"

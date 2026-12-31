#!/bin/sh
# Prints DEB_VERSION (with Debian revision) and BLESSH_VERSION (without
# it: what the program built with it prints as its version, followed by
# the commit, see crates/blessh-core/build.rs) for $GITHUB_ENV.
# A tag blessh-vX.Y.Z is a release, X.Y.Z-1; blessh-vX.Y.Z-rc.N is its
# candidate N, X.Y.Z~rcN-1. X.Y.Z must be the workspace version in
# Cargo.toml. Other builds are X.Y.Z~ciN-1. They sort ~ci, ~rc, release.
set -eu
ver=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ "${GITHUB_REF_TYPE:-}" = tag ]; then
    case $GITHUB_REF_NAME in
    "blessh-v$ver") build=$ver ;;
    "blessh-v$ver-rc."[1-9] | "blessh-v$ver-rc."[1-9][0-9]) build=$ver~rc${GITHUB_REF_NAME##*.} ;;
    *)
        echo "tag $GITHUB_REF_NAME is neither blessh-v$ver (the workspace version) nor blessh-v$ver-rc.N" >&2
        exit 1
        ;;
    esac
else
    build=$ver~ci${GITHUB_RUN_NUMBER:-0}
fi
echo "DEB_VERSION=$build-1"
echo "BLESSH_VERSION=$build"

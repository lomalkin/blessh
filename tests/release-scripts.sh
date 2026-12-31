#!/bin/sh
# The scripts of the release job, which runs on tags only: versions, file
# names, the installer and the notes of a release and of a candidate, with
# stand-ins for the packages, the download and apt. On Linux, without root;
# needs git.
#
#   tests/release-scripts.sh
set -u
src=$(cd "$(dirname "$0")/.." && pwd)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
passed=0 failed=0
is() { # <what> <expected> <found>
    if [ "$2" = "$3" ]; then
        echo "  pass  $1"
        passed=$((passed + 1))
    else
        printf '  FAIL  %s\nexpected:\n%s\nfound:\n%s\n' "$1" "$2" "$3"
        failed=$((failed + 1))
    fi
}

# A repository of version 0.5.0: 0.4.0, then two commits on dev; the release
# branch gets a correction, and dev goes on.
mkdir "$T/repo" && cd "$T/repo" || exit 1
git init -q
commit() { git -c user.name=t -c user.email=t@example.org commit -q --allow-empty -m "$1"; }
git checkout -q -b dev
printf '[workspace.package]\nversion = "0.5.0"\n' > Cargo.toml
mkdir -p docs/releases
echo 'What is new.' > docs/releases/blessh-v0.5.0.md
git add .
commit 'Before 0.4.0' && git tag blessh-v0.4.0
commit 'Client: one' && commit 'Client: two' && git tag blessh-v0.5.0-rc.1
git checkout -q -b release/0.5.0
commit 'Client: a correction' && git tag blessh-v0.5.0-rc.2 && git tag blessh-v0.5.0
git checkout -q dev
commit 'Client: a correction (squashed)' && commit 'Server: three' && git tag blessh-v0.6.0-rc.1

version() { GITHUB_REF_TYPE=$1 GITHUB_REF_NAME=$2 GITHUB_RUN_NUMBER=7 "$src/ci/deb-version.sh" 2> /dev/null | tr '\n' ' '; }
is "version of a release" "DEB_VERSION=0.5.0-1 BLESSH_VERSION=0.5.0 " "$(version tag blessh-v0.5.0)"
is "version of a candidate" "DEB_VERSION=0.5.0~rc12-1 BLESSH_VERSION=0.5.0~rc12 " "$(version tag blessh-v0.5.0-rc.12)"
is "version of a branch build" "DEB_VERSION=0.5.0~ci7-1 BLESSH_VERSION=0.5.0~ci7 " "$(version branch dev)"
for tag in blessh-v0.5.1 blessh-v0.5.1-rc.1 blessh-v0.5.0-rc1 blessh-v0.5.0-rc. blessh-v0.5.0-rc.0 blessh-v0.5.0-rc.1a blessh-v0.5.0-beta.1; do
    is "no version for the tag $tag" "" "$(version tag "$tag")"
done
if command -v dpkg > /dev/null; then
    lt() { dpkg --compare-versions "$1" lt "$2" && echo yes; }
    is "dpkg: 0.4.0 < ci < rc2 < rc10 < release" "yes yes yes yes" \
        "$(echo $(lt 0.4.0-1 0.5.0~ci7-1) $(lt 0.5.0~ci900-1 0.5.0~rc2-1) $(lt 0.5.0~rc2-1 0.5.0~rc10-1) $(lt 0.5.0~rc10-1 0.5.0-1))"
fi

notes() { git checkout -q "$1" && "$src/ci/release-notes.sh" "$1"; }
is "notes of a candidate: those of the release, commits since the last release" \
    "$(printf 'What is new.\n\n**Commits**\n\n- Client: two\n- Client: one')" "$(notes blessh-v0.5.0-rc.1)"
is "notes of a release: commits since the last release, not since the candidate" \
    "$(printf 'What is new.\n\n**Commits**\n\n- Client: a correction\n- Client: two\n- Client: one')" "$(notes blessh-v0.5.0)"
is "notes after a release from a branch of its own" \
    "$(printf '\n**Commits**\n\n- Server: three\n- Client: a correction (squashed)')" "$(notes blessh-v0.6.0-rc.1)"

# Stand-ins: curl serves only what was published under the tag, apt-get
# says what it is given.
mkdir "$T/bin"
cat > "$T/bin/curl" << EOF
#!/bin/sh
cp "$T/served/\${4#https://github.com/lomalkin/blessh/releases/download/}" "\$3"
EOF
printf '#!/bin/sh\necho amd64\n' > "$T/bin/dpkg"
printf '#!/bin/sh\nfor f; do :; done\necho "apt-get: $(cat "$f")"\n' > "$T/bin/apt-get"
printf '#!/bin/sh\nexec "$@"\n' > "$T/bin/sudo"
printf '#!/bin/sh\nexit 0\n' > "$T/bin/systemctl"
chmod +x "$T"/bin/*

# publish <tag> <version of the packages> <version in the served names>
publish() {
    d=$T/served/$1
    mkdir -p "$d/homebrew"
    for arch in amd64 arm64; do echo "blessh $2 $arch" > "$d/blessh_$2-1_$arch.deb"; done
    echo tarball > "$d/blessh-$3-macos.tar.gz"
    GITHUB_REF_TYPE=tag GITHUB_REF_NAME=$1 "$src/packaging/homebrew/render.sh" blessh "$d/blessh-$3-macos.tar.gz" > "$d/homebrew/blessh.rb"
    cp "$d/homebrew/blessh.rb" "$T/$1.rb"
    "$src/ci/release-files.sh" "$d" "$1" > /dev/null
    is "$1: the formula has the address of the tarball" \
        "https://github.com/lomalkin/blessh/releases/download/$1/blessh-$3-macos.tar.gz" "$(sed -n 's/^  url "\(.*\)"$/\1/p' "$T/$1.rb")"
    is "$1: SHA256SUMS has every file by its served name" "$(cd "$d" && ls | grep -v SHA256SUMS)" \
        "$(cd "$d" && sha256sum -c SHA256SUMS | sed -n 's/: OK$//p')"
    is "$1: install.sh installs this version" "apt-get: blessh $2 amd64" \
        "$(PATH="$T/bin:$PATH" sh "$d/install.sh" 2>&1 | grep '^apt-get')"
}
publish blessh-v0.5.0-rc.1 0.5.0~rc1 0.5.0.rc1
is "a candidate has these files" "SHA256SUMS blessh-0.5.0.rc1-macos.tar.gz blessh.rb blessh_0.5.0.rc1-1_amd64.deb blessh_0.5.0.rc1-1_arm64.deb install.sh" \
    "$(cd "$T/served/blessh-v0.5.0-rc.1" && echo $(ls | LC_ALL=C sort))"
publish blessh-v0.5.0 0.5.0 0.5.0
is "a release has these files" "SHA256SUMS blessh-0.5.0-macos.tar.gz blessh_0.5.0-1_amd64.deb blessh_0.5.0-1_arm64.deb install.sh" \
    "$(cd "$T/served/blessh-v0.5.0" && echo $(ls | LC_ALL=C sort))"

echo "$passed passed, $failed failed"
[ "$failed" = 0 ]

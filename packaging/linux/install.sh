#!/bin/sh
# Installs blessh from its GitHub release on Debian, Ubuntu or Raspberry
# Pi OS (64-bit), and with --server turns its server on:
#
#   curl -fsSL https://github.com/lomalkin/blessh/releases/latest/download/install.sh | sh -s -- --server
#   curl -fsSL https://github.com/lomalkin/blessh/releases/latest/download/install.sh | sh
#
# The release job fills in the version and the packages' checksums
# (packaging/linux/render-install.sh). Running it again is safe: it
# installs this release over what is there. For tests, BLESSH_BASE replaces
# the download location (a URL or a directory) and BLESSH_SYS replaces /sys.
set -eu

VERSION=@VERSION@
TAG=@TAG@
SHA256_AMD64=@SHA256_AMD64@
SHA256_ARM64=@SHA256_ARM64@

say() { echo "blessh install: $*"; }
fail() { echo "blessh install: $*" >&2; exit 1; }

fetch() {
    case $1 in
    /*) cp "$1" "$2" ;;
    *)
        # A curl from a snap may not write to /tmp.
        curl=$(command -v curl || true)
        if [ -n "$curl" ] && [ "${curl#/snap/}" = "$curl" ]; then
            curl -fsSL -o "$2" "$1"
        elif command -v wget > /dev/null; then
            wget -q -O "$2" "$1"
        else
            fail "needs wget, or a curl that is not from a snap"
        fi
        ;;
    esac
}

# Whether Bluetooth has a software block (rfkill) and no hardware block.
bluetooth_blocked() {
    for d in "$sys"/class/rfkill/rfkill*; do
        if grep -qx bluetooth "$d/type" && grep -qx 1 "$d/soft" && grep -qx 0 "$d/hard"; then
            return 0
        fi
    done 2> /dev/null
    return 1
}

# A fresh Raspberry Pi OS starts with its radios blocked, and nobody would
# find the new server. So on a system that starts like that, and only when
# the server is not on yet, the software block of Bluetooth is lifted.
# Anywhere else somebody has set it: it stays, and the last lines name it.
unblock_bluetooth() {
    sys=${BLESSH_SYS:-/sys}
    [ -d /run/systemd/system ] || return 0
    ! systemctl -q is-enabled blessh-server.service 2> /dev/null || return 0
    grep -qx 0 "$sys/module/rfkill/parameters/default_state" 2> /dev/null || return 0
    bluetooth_blocked || return 0
    say "Bluetooth is blocked, as this system starts it; unblocking it (about 6 seconds)"
    # The package's own script; it takes 5 seconds, in which the adapter comes up.
    $sudo env BLESSH_UNBLOCK_BLUETOOTH_ON_START=yes BLESSH_RFKILL="$sys/class/rfkill" \
        /usr/lib/blessh/unblock-bluetooth > /dev/null
    bluetooth_blocked && return 0
    # systemd-rfkill saves the state for the next boot when it ends, 5
    # seconds after the change; a reboot before that would lose it.
    left=10
    while [ "$left" -gt 0 ] && [ "$(systemctl is-active systemd-rfkill.service)" != inactive ]; do
        sleep 1
        left=$((left - 1))
    done
    say "Bluetooth is unblocked, also for the next boot"
    echo "  (to block it again: sudo rfkill block bluetooth)"
}

main() {
    server=
    case ${1:-} in
    --server) server=1 ;;
    "") ;;
    *) fail "unknown option $1 (--server also turns the server on)" ;;
    esac

    if ! command -v dpkg > /dev/null || ! command -v apt-get > /dev/null; then
        fail "this installer is for Debian, Ubuntu and Raspberry Pi OS (apt); see https://github.com/lomalkin/blessh#installing"
    fi
    arch=$(dpkg --print-architecture)
    case $arch in
    amd64) sum=$SHA256_AMD64 ;;
    arm64) sum=$SHA256_ARM64 ;;
    *) sum= ;;
    esac
    [ -n "$sum" ] ||
        fail "no package for $arch: blessh is built for 64-bit systems (arm64, amd64); a Raspberry Pi needs the 64-bit Raspberry Pi OS"

    # The server needs sshd; nothing is installed without it.
    if [ -n "$server" ] && [ ! -x /usr/sbin/sshd ]; then
        cat >&2 << 'EOF'
blessh install: the server needs OpenSSH's server, which is not installed.
  Install it:  sudo apt install openssh-server
  (it also turns on network SSH; BLE does not need it: sudo systemctl disable --now ssh)
  Then run this command again.
EOF
        exit 1
    fi

    sudo=
    [ "$(id -u)" = 0 ] || sudo=sudo
    file=blessh_${VERSION}_$arch.deb
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    # apt reads the file as its own user.
    chmod 755 "$tmp"
    say "downloading $file ($TAG)"
    url=${BLESSH_BASE:-https://github.com/lomalkin/blessh/releases/download/$TAG}/$file
    fetch "$url" "$tmp/$file" ||
        fail "cannot download $url; nothing was installed (check the network and the clock)"
    echo "$sum  $tmp/$file" | sha256sum -c --status ||
        fail "$file does not match its checksum; nothing was installed"
    chmod 644 "$tmp/$file"
    say "installing $file"
    # Nobody can answer dpkg here: a configuration file that was edited stays.
    $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -q \
        -o Dpkg::Options::=--force-confold "$tmp/$file" < /dev/null
    if [ -n "$server" ]; then
        unblock_bluetooth
        say "turning the server on"
        $sudo /usr/bin/blessh --ctl enable
        # Kept also if the board loses its power now.
        sync
    else
        say "done; connect with: blessh"
        systemctl -q is-enabled blessh-server.service 2> /dev/null ||
            say "to serve this machine as well: blesshctl enable"
    fi
}

# In braces: a script cut off in this line does not run without its arguments.
{ main "$@"; }

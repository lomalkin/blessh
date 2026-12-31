#!/bin/sh
# Installs the blessh package in a throwaway Debian system (a container,
# as root): first through the installer script, then checks that the
# server stays off until enabled, that BLE sessions get the system SSH
# server's configuration (settings in /etc/ssh/sshd_config.d apply,
# settings above the Include in /etc/blessh/sshd_config apply to BLE
# only), that the client runs, and that purge leaves nothing behind.
#
#   tests/e2e-package.sh <blessh_*.deb>
set -u

[ $# -ge 1 ] || { sed -n '9p' "$0"; exit 2; }
[ "$(id -u)" = 0 ] || { echo "run as root, in a container"; exit 2; }
DEB=$(realpath "$1")
SRC=$(cd "$(dirname "$0")/.." && pwd)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT

passed=0 failed=0
check() {
    if [ "$2" = 0 ]; then
        echo "  pass  $1"
        passed=$((passed + 1))
    else
        echo "  FAIL  $1"
        failed=$((failed + 1))
    fi
}
# Effective value of an sshd keyword for BLE sessions.
ble() { /usr/sbin/sshd -T -f /etc/blessh/sshd_config | awk -v k="$1" 'tolower($1) == k { $1 = ""; sub(/^ /, ""); print; exit }'; }
installed() { dpkg-query -W -f '${Status}' blessh 2> /dev/null | grep -q 'ok installed'; }

export DEBIAN_FRONTEND=noninteractive
[ ! -x /usr/sbin/sshd ] || { echo "the container must not have openssh-server yet"; exit 2; }

# The installer, with the package in a directory instead of a release.
mkdir -p "$T/release"
cp "$DEB" "$T/release/"
"$SRC/packaging/linux/render-install.sh" "$T/release" > "$T/install.sh"
export BLESSH_BASE="$T/release"

sh "$T/install.sh" --bogus > "$T/out" 2>&1; rc=$?
[ $rc != 0 ] && grep -q 'unknown option --bogus' "$T/out"
check "installer refuses an unknown option" $?
sed 's/^\(SHA256_AMD64=\).*/\1'"$(printf '0%.0s' $(seq 64))"'/' "$T/install.sh" > "$T/bad.sh"
sh "$T/bad.sh" > "$T/out" 2>&1; rc=$?
[ $rc != 0 ] && grep -q 'does not match its checksum' "$T/out" && ! installed
check "installer refuses a package with a wrong checksum" $?
sh "$T/install.sh" --server > "$T/out" 2>&1; rc=$?
[ $rc != 0 ] && grep -q 'sudo apt install openssh-server' "$T/out" && ! installed
check "installer --server without sshd says what to install, installs nothing" $?
sh "$T/install.sh" > "$T/install.log" 2>&1; rc=$?
[ $rc = 0 ] && installed
check "installer installs the client" $?
tr -d '\r' < "$T/install.log" > "$T/install.txt"
grep -q '^  Serve     blesshctl enable ' "$T/install.txt" && grep -q 'sudo apt install openssh-server' "$T/install.txt"
check "first installation prints how to connect and serve" $?
! sed -n '/^blessh .*: SSH over Bluetooth LE$/,/Docs/p' "$T/install.txt" | grep -q '.\{81\}'
check "its lines fit in 80 columns" $?

[ ! -e /etc/systemd/system/multi-user.target.wants/blessh-server.service ] &&
    [ ! -e /etc/systemd/system/sockets.target.wants/blessh-session.socket ]
check "the server stays off" $?
getent passwd _blessh > /dev/null
check "installation creates the _blessh user" $?
blesshctl enable > "$T/out" 2>&1; rc=$?
[ $rc != 0 ] && grep -q 'the package is openssh-server' "$T/out"
check "enable without sshd says what to install" $?

apt-get install -y --no-install-recommends openssh-server > "$T/sshd.log" 2>&1 || { cat "$T/sshd.log"; exit 1; }
blesshctl run --version > /dev/null
check "server runs" $?
blesshctl session --version > /dev/null
check "session helper runs" $?
[ "$(grep -c '^Format:' /usr/share/doc/blessh/copyright)" = 1 ] &&
    grep -q '^License: AFL-2.1 or GPL-2+$' /usr/share/doc/blessh/copyright &&
    grep -q 'Academic Free License' /usr/share/doc/blessh/LICENSE.dbus
check "the package states the licence of the D-Bus library built in" $?
blesshctl status > "$T/status" 2>&1
fp=$(ssh-keygen -l -f /etc/ssh/ssh_host_ed25519_key.pub | awk '{ print $2 }')
grep -q "^  Host key  $fp (same as network SSH)" "$T/status"
check "status prints the system host key fingerprint" $?
grep -q '^  Policy    as network SSH: passwords ' "$T/status"
check "status prints the login policy" $?
grep -q '^  sshd configuration  valid  *OK$' "$T/status"
check "status checks the sshd configuration" $?
grep -q '^  Visible  *to blessh clients only  *OK$' "$T/status"
check "status: hidden from device lists by default" $?
! grep -q '.\{101\}' "$T/status"
check "status lines fit in 100 columns" $?
/usr/sbin/sshd -t -f /etc/blessh/sshd_config
check "sshd accepts the configuration" $?
keys=$(/usr/sbin/sshd -T -f /etc/blessh/sshd_config | grep '^hostkey ')
echo "$keys" | grep -qx 'hostkey /etc/ssh/ssh_host_ed25519_key' && ! echo "$keys" | grep -q /etc/blessh
check "system host keys" $?

printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\nAllowUsers alice\nMaxAuthTries 2\n' > /etc/ssh/sshd_config.d/00-test.conf
[ "$(ble passwordauthentication)" = no ] && [ "$(ble kbdinteractiveauthentication)" = no ]
check "passwords off in sshd_config.d apply to BLE" $?
[ "$(ble allowusers)" = alice ]
check "AllowUsers in sshd_config.d applies to BLE" $?
[ "$(ble maxauthtries)" = 2 ]
check "MaxAuthTries in sshd_config.d applies to BLE" $?
blesshctl status 2>&1 | grep -q '^  Policy    as network SSH: passwords no, root [a-z -]*, AllowUsers alice$'
check "status reports passwords off and AllowUsers" $?

sed -i 's/^#AllowGroups blessh/AllowGroups blessh/' /etc/blessh/sshd_config
[ "$(ble allowgroups)" = blessh ]
check "setting above the Include applies to BLE" $?
! /usr/sbin/sshd -T | grep -q '^allowgroups'
check "... and not to the network SSH server" $?
rm /etc/ssh/sshd_config.d/00-test.conf

# The settings file: made at the first installation, the administrator's
# from then on. Variables, and flags in BLESSH_ARGS, which win.
cmp -s /etc/default/blessh /usr/share/blessh/default && grep -q '^BLESSH_NAME=$' /etc/default/blessh
check "first installation makes the settings file" $?
! dpkg-query -W -f '${Conffiles}' blessh | grep -q /etc/default/blessh
check "... which is not a conffile: no upgrade asks about it" $?
blesshctl status 2>&1 | grep -q '^  Settings  *4 sessions, L2CAP on, not discoverable$'
check "status shows the settings that apply" $?
[ "$(grep -c '^BLESSH_[A-Z0-9_]*=$' /etc/default/blessh)" = 6 ] && [ "$(grep -c '^BLESSH_' /etc/default/blessh)" = 7 ] &&
    grep -qx 'BLESSH_ARGS=""' /etc/default/blessh
check "the settings file writes no default down" $?
# The variables as the service gets them, all empty: the server starts as
# without them.
sed -n 's/^BLESSH_ARGS=""$//; /^BLESSH_/p' /etc/default/blessh > "$T/empty"
[ "$(env $(cat "$T/empty") blesshctl run --print-name)" = "$(blesshctl run --print-name)" ]
check "the server takes empty variables" $?
# The values a file from before 0.5.0 has.
cp /etc/default/blessh "$T/default"
sed -i 's/^\(BLESSH_MAX_SESSIONS=\)$/\14/; s/^\(BLESSH_L2CAP=\)$/\1yes/; s/^\(BLESSH_DISCOVERABLE=\|BLESSH_UNBLOCK_BLUETOOTH_ON_START=\)$/\1no/' /etc/default/blessh
[ "$(grep -c '^BLESSH_[A-Z0-9_]*=[a-z0-9]' /etc/default/blessh)" = 4 ] &&
    blesshctl status 2>&1 | grep -q '^  Settings  *4 sessions, L2CAP on, not discoverable$' &&
    [ -n "$(env $(grep '^BLESSH_[A-Z0-9_]*=[a-z0-9]' /etc/default/blessh) blesshctl run --print-name)" ]
check "a settings file from before 0.5.0, with the defaults as values, says the same" $?
cp "$T/default" /etc/default/blessh
sed -i 's/^BLESSH_NAME=$/BLESSH_NAME=from-var/; s/^BLESSH_MAX_SESSIONS=$/BLESSH_MAX_SESSIONS=2/' /etc/default/blessh
blesshctl status 2>&1 | grep -q '^  Name  *from-var (BLESSH_NAME)$' &&
    blesshctl status 2>&1 | grep -q '^  Settings  *2 sessions (BLESSH_MAX_SESSIONS), L2CAP on, not discoverable$'
check "status: a variable, and where the value comes from" $?
[ "$(BLESSH_NAME=from-var blesshctl run --print-name)" = from-var ] &&
    [ "$(BLESSH_NAME=from-var blesshctl run --name from-flag --print-name)" = from-flag ]
check "the server takes a variable, and a flag before it" $?
echo 'BLESSH_ARGS="--discoverable"' >> /etc/default/blessh
blesshctl status 2>&1 | grep -q '^  Visible  *also in device lists  *OK$'
check "status: --discoverable shows it in device lists" $?
echo 'BLESSH_MAX_SESSIONS=many' >> /etc/default/blessh
blesshctl status 2>&1 | grep -q '^  Settings  *not valid  *FAIL  BLESSH_MAX_SESSIONS=many'
check "status says which setting is not valid" $?
BLESSH_MAX_SESSIONS=many blesshctl run --print-name > "$T/out" 2>&1; rc=$?
[ $rc = 2 ] && grep -q 'BLESSH_MAX_SESSIONS=many' "$T/out"
check "... and the server does not start with it" $?
sed -i '/^BLESSH_MAX_SESSIONS=many$/d' /etc/default/blessh
echo 'BLESSH_ADAPTOR=hci1' >> /etc/default/blessh
blesshctl status 2>&1 | grep -q '^  Settings  *unknown name  *NOTE  BLESSH_ADAPTOR in'
check "status notes a name that is not a setting" $?

# EATT: off on BlueZ < 5.67 through the kernel's ECRED switch (a stand-in
# file here), untouched on later BlueZ or with an explicit Channels setting.
eatt() { echo Y > "$T/ecred"; rm -f "$T/state"; BLESSH_ECRED="$T/ecred" BLESSH_STATE="$T/state" /usr/lib/blessh/eatt-off > /dev/null; cat "$T/ecred"; }
if dpkg --compare-versions "$(dpkg-query -W -f '${Version}' bluez)" lt 5.67; then
    [ "$(eatt)" = N ] && [ -e "$T/state" ]
    check "ECRED off on BlueZ < 5.67" $?
    cp /etc/bluetooth/main.conf "$T/main.conf"
    sed -i 's/^\[GATT\]$/[GATT]\nChannels = 3/' /etc/bluetooth/main.conf
    [ "$(eatt)" = Y ]
    check "... unless main.conf sets Channels" $?
    cp "$T/main.conf" /etc/bluetooth/main.conf
else
    [ "$(eatt)" = Y ]
    check "ECRED left alone on BlueZ >= 5.67" $?
fi
grep -q 'ExecStartPre=+/usr/lib/blessh/eatt-off' /usr/lib/systemd/system/blessh-server.service
check "service runs eatt-off" $?

# Unblocking Bluetooth at start: only when asked, only a soft block, only
# Bluetooth (stand-in files for /sys/class/rfkill).
mkdir -p "$T/rfkill/rfkill0" "$T/rfkill/rfkill1" "$T/rfkill/rfkill2"
rf() { echo "$2" > "$T/rfkill/$1/type"; echo "$3" > "$T/rfkill/$1/soft"; echo "$1" > "$T/rfkill/$1/name"; }
rf rfkill0 bluetooth 1; rf rfkill1 wlan 1; rf rfkill2 bluetooth 0
BLESSH_RFKILL="$T/rfkill" /usr/lib/blessh/unblock-bluetooth > "$T/out" 2>&1
[ "$(cat "$T/rfkill/rfkill0/soft")" = 1 ] && [ ! -s "$T/out" ]
check "unblock-bluetooth does nothing unless asked" $?
BLESSH_RFKILL="$T/rfkill" BLESSH_UNBLOCK_BLUETOOTH_ON_START=no /usr/lib/blessh/unblock-bluetooth > "$T/out" 2>&1
[ "$(cat "$T/rfkill/rfkill0/soft")" = 1 ]
check "... nor with no" $?
BLESSH_RFKILL="$T/rfkill" BLESSH_UNBLOCK_BLUETOOTH_ON_START= /usr/lib/blessh/unblock-bluetooth > "$T/out" 2>&1; rc=$?
[ $rc = 0 ] && [ "$(cat "$T/rfkill/rfkill0/soft")" = 1 ] && [ ! -s "$T/out" ]
check "... nor with nothing" $?
BLESSH_RFKILL="$T/rfkill" BLESSH_UNBLOCK_BLUETOOTH_ON_START=yes /usr/lib/blessh/unblock-bluetooth > "$T/out" 2>&1
[ "$(cat "$T/rfkill/rfkill0/soft")" = 0 ] && grep -q 'was blocked by rfkill; unblocked' "$T/out"
check "with yes it lifts a soft block of Bluetooth and says so" $?
[ "$(cat "$T/rfkill/rfkill1/soft")" = 1 ] && [ "$(grep -c unblocked "$T/out")" = 1 ]
check "... and leaves other radios alone" $?
grep -q 'ExecStartPre=+/usr/lib/blessh/unblock-bluetooth' /usr/lib/systemd/system/blessh-server.service
check "service runs unblock-bluetooth before the server" $?
grep -q '^BLESSH_UNBLOCK_BLUETOOTH_ON_START=$' /usr/share/blessh/default
check "the settings file has it, off" $?
grep -q '^ExecStart=/usr/bin/blessh --ctl run ' /usr/lib/systemd/system/blessh-server.service
check "service starts the server" $?
grep -q '^ExecStart=-/usr/bin/blessh --ctl session -- /usr/sbin/sshd -i ' /usr/lib/systemd/system/blessh-session@.service
check "session unit starts the session helper" $?
grep -qx 'RuntimeDirectory=sshd' /usr/lib/systemd/system/blessh-session@.service && [ ! -e /usr/lib/tmpfiles.d/blessh.conf ]
check "session unit creates /run/sshd (no tmpfiles line)" $?
grep -qx 'ListenStream=/run/blessh/session.sock' /usr/lib/systemd/system/blessh-session.socket
check "session socket path" $?

blessh --help | grep -q '^Usage: blessh \[ssh options\]'
check "client prints its usage" $?
blessh --version | grep -q '^blessh [0-9]'
check "client prints its version" $?
# A package build prints the package's version without the Debian
# revision, then the commit.
pkg=$(dpkg-query -W -f='${Version}' blessh | sed 's/-[^-]*$//')
case "$(blessh --version)" in
    "blessh $pkg" | "blessh $pkg ("*")") true ;;
    *) false ;;
esac
check "the version is the package's ($(blessh --version))" $?
blesshctl proxy --help > /dev/null && blesshctl scan --help > /dev/null
check "commands for scripts" $?

# blesshctl is a script: it finds its program without PATH and through a
# link, leaves the arguments as they are, and is replaced by the program.
ln -s /usr/bin/blesshctl "$T/link"
[ "$(env -i PATH=/nowhere "$T/link" --version)" = "$(blessh --version)" ]
check "blesshctl runs through a link and without a PATH" $?
blesshctl > "$T/out" 2>&1; rc=$?
[ $rc = 0 ] && grep -q '^Usage: blesshctl <command>' "$T/out" && ! grep -qE '^  (run|session) ' "$T/out"
check "blesshctl alone prints its commands" $?
blesshctl run --print-name --name 'a  b' > "$T/out" 2>&1; rc=$?
[ $rc = 2 ] && grep -q -- '"a  b"' "$T/out"
check "... keeps white space in an argument, and the exit status" $?
blesshctl proxy '' > "$T/out" 2>&1; rc=$?
[ $rc = 2 ] && grep -q "value is required for '<SERVER>'" "$T/out"
check "... and an empty argument" $?
sleep 5 | blesshctl session -- true > /dev/null 2>&1 &
pid=$!
sleep 1
[ "$(readlink /proc/$pid/exe)" = /usr/bin/blessh ]
check "... and the process is the program's" $?
kill $pid; wait $pid; rc=$?
[ $rc = 143 ]
check "... which a signal reaches" $?
blesshctl my-pi > "$T/out" 2>&1; rc=$?
[ $rc = 2 ] && grep -q 'to connect to a server: blessh my-pi$' "$T/out"
check "blesshctl with a server's name says how to connect" $?
blessh > "$T/out" 2>&1 < /dev/null; rc=$?
blesshctl scan > "$T/out2" 2>&1 < /dev/null
[ $rc = $? ] && cmp -s "$T/out" "$T/out2" && [ -s "$T/out" ]
check "blessh without a terminal is blesshctl scan" $?

# Without systemd in the container, enable gets as far as turning the
# units on for the next boot.
sh "$T/install.sh" --server > "$T/out" 2>&1
grep -q 'turning the server on' "$T/out" && [ -e /etc/systemd/system/multi-user.target.wants/blessh-server.service ]
check "installer --server reinstalls and enables the server" $?
grep -q '^BLESSH_NAME=from-var$' /etc/default/blessh && grep -q '^BLESSH_ADAPTOR=hci1$' /etc/default/blessh &&
    ! ls /etc/default | grep -q 'blessh\.dpkg'
check "a reinstall leaves the settings file as the administrator has it" $?

# A download that fails is said, with either tool (stand-ins for both).
mkdir -p "$T/net"
for tool in curl wget; do
    printf '#!/bin/sh\nexit 8\n' > "$T/net/$tool"
    chmod 755 "$T/net/$tool"
    PATH="$T/net:$PATH" BLESSH_BASE=http://127.0.0.1 sh "$T/install.sh" > "$T/out" 2>&1; rc=$?
    [ $rc = 1 ] && grep -q 'cannot download http://127.0.0.1/blessh_' "$T/out"
    check "installer says that a download failed ($tool)" $?
    rm "$T/net/$tool"
done

# The script comes through a pipe: a piece of it must not run.
sed '$s/main.*/main/' "$T/install.sh" > "$T/cut.sh"
sh "$T/cut.sh" --server > "$T/out" 2>&1; rc=$?
[ $rc != 0 ] && ! grep -q '^blessh install:' "$T/out"
check "a script cut off before its arguments does nothing" $?

# A curl from a snap may not write to /tmp: wget is taken instead.
mkdir -p /snap/bin
printf '#!/bin/sh\nexit 23\n' > /snap/bin/curl
printf '#!/bin/sh\ncp "%s/${4##*/}" "$3"\n' "$T/release" > "$T/net/wget"
chmod 755 /snap/bin/curl "$T/net/wget"
PATH="/snap/bin:$T/net:$PATH" BLESSH_BASE=http://127.0.0.1 sh "$T/install.sh" > "$T/out" 2>&1
check "installer takes wget when curl is from a snap" $?
rm "$T/net/wget"
PATH="/snap/bin:$PATH" BLESSH_BASE=http://127.0.0.1 sh "$T/install.sh" > "$T/out" 2>&1; rc=$?
[ $rc = 1 ] && grep -q 'needs wget, or a curl that is not from a snap' "$T/out"
check "... and says what it needs without wget" $?
rm -r /snap/bin && rmdir /snap 2> /dev/null

# Bluetooth blocked when the installer turns the server on: lifted only
# where the system itself starts with its radios blocked and the server is
# not on yet (stand-in files for /sys, and a systemctl that does what works
# without a running systemd).
mkdir -p "$T/bin" /run/systemd/system "$T/sys/class/rfkill/rfkill0" "$T/sys/class/rfkill/rfkill1" "$T/sys/module/rfkill/parameters"
cat > "$T/bin/systemctl" << 'EOF'
#!/bin/sh
case "$*" in
*is-active*) echo inactive; exit 3 ;;
"enable --now "*) shift 2; set -- enable "$@" ;;
*is-enabled* | disable*) ;;
*) exit 0 ;;
esac
SYSTEMD_OFFLINE=1 exec /usr/bin/systemctl "$@"
EOF
chmod 755 "$T/bin/systemctl"
# Runs the installer with a default_state, a soft and a hard block; prints
# "lifted" or "left" for what became of the soft block.
blocked() {
    echo "$1" > "$T/sys/module/rfkill/parameters/default_state"
    for r in "rfkill0 bluetooth" "rfkill1 wlan"; do
        echo "${r#* }" > "$T/sys/class/rfkill/${r% *}/type"
        echo "$2" > "$T/sys/class/rfkill/${r% *}/soft"
        echo "$3" > "$T/sys/class/rfkill/${r% *}/hard"
    done
    PATH="$T/bin:$PATH" BLESSH_SYS="$T/sys" sh "$T/install.sh" --server > "$T/out" 2>&1 < /dev/null ||
        echo "installer failed"
    [ "$(cat "$T/sys/class/rfkill/rfkill1/soft")" = "$2" ] || echo "touched another radio"
    if [ "$(cat "$T/sys/class/rfkill/rfkill0/soft")" = "$2" ]; then echo left; else echo lifted; fi
}
says() { grep -q 'Bluetooth is blocked, as this system starts it' "$T/out" || grep -q 'Bluetooth is unblocked' "$T/out"; }
off() { PATH="$T/bin:$PATH" systemctl disable blessh-server.service blessh-session.socket > /dev/null 2>&1; }
off
[ "$(blocked 0 1 0)" = lifted ] &&
    grep -A 2 'Bluetooth is blocked, as this system starts it; unblocking' "$T/out" | tail -n 2 | grep -c -e 'Bluetooth is unblocked' -e 'sudo rfkill block bluetooth' | grep -qx 2
check "installer lifts the block of Bluetooth on a system that starts blocked, and says so" $?
[ -e /etc/systemd/system/multi-user.target.wants/blessh-server.service ]
check "... and turns the server on" $?
[ "$(tail -n 2 "$T/out" | grep -c -e '^Not serving: .*:$' -e '^  [a-z]')" = 2 ]
check "... and ends with how things stand and the next command" $?
[ "$(blocked 0 1 0)" = left ] && ! says
check "... not when the server is on already" $?
off
[ "$(blocked 1 1 0)" = left ] && ! says
check "... nor where the system starts unblocked: somebody set the block" $?
off
[ "$(blocked 0 1 1)" = left ] && ! says
check "... nor with a hardware block" $?
off
[ "$(blocked 0 0 0)" = left ] && ! says
check "... and says nothing without a block" $?
PATH="$T/bin:$PATH" sh "$T/install.sh" > "$T/out" 2>&1 && ! grep -q 'to serve this machine' "$T/out"
check "installer without --server does not offer to turn on a server that is on" $?
rmdir /run/systemd/system

# A later release with another /etc/blessh/sshd_config, where the
# administrator has edited his (above): his stays, and dpkg finishes.
mkdir "$T/next"
dpkg-deb -R "$DEB" "$T/tree"
sed -i 's/^Version: .*/Version: 99.0.0-1/' "$T/tree/DEBIAN/control"
echo '# changed in a later release' >> "$T/tree/etc/blessh/sshd_config"
dpkg-deb -b "$T/tree" "$T/next/blessh_99.0.0-1_$(dpkg --print-architecture).deb" > /dev/null
"$SRC/packaging/linux/render-install.sh" "$T/next" > "$T/next.sh"
cp /etc/blessh/sshd_config "$T/edited"
BLESSH_BASE="$T/next" sh "$T/next.sh" --server > "$T/out" 2>&1 < /dev/null
[ "$(dpkg-query -W -f '${Version} ${Status}' blessh)" = '99.0.0-1 install ok installed' ] && [ -z "$(dpkg --audit)" ]
check "an upgrade over an edited sshd_config, changed in the package too, is complete" $?
grep -q '^AllowGroups blessh' "$T/edited" && cmp -s "$T/edited" /etc/blessh/sshd_config &&
    grep -q '^# changed in a later release$' /etc/blessh/sshd_config.dpkg-dist
check "... and leaves the file as the administrator has it" $?
grep -q 'turning the server on' "$T/out" && blesshctl run --print-name > /dev/null && [ "$(ble allowgroups)" = blessh ]
check "... and the installer goes on to turn the server on" $?

apt-get purge -y blessh > "$T/purge.log" 2>&1 || { cat "$T/purge.log"; exit 1; }
[ ! -e /etc/blessh ] && [ ! -e /etc/default/blessh ] && [ ! -e /usr/bin/blessh ] && [ ! -e /usr/bin/blesshctl ]
check "purge removes the program and the configuration" $?
[ ! -e /etc/systemd/system/multi-user.target.wants/blessh-server.service ]
check "purge turns the server off" $?
[ -f /etc/ssh/ssh_host_ed25519_key ]
check "purge keeps the system host keys" $?

echo "$passed passed, $failed failed"
[ "$failed" = 0 ]

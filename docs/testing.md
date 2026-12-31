# Testing blessh

Checks come in three tiers by cost. The machines the hardware procedure
(tier 3 and the bench part of tier 2) was run on are listed in
[hardware.md](hardware.md), with the release each was last checked with.

## Tier 1: CI on every push

Cheap and short; GitHub runners, `.github/workflows/blessh.yml`. A push is
not done until these pass.

| Check | How |
|---|---|
| Formatting, lints | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` |
| No command by its name from before 0.5.0 in any file; the exceptions are listed in the script | `tests/old-words.py` |
| Protocol state machine, relay, preamble, client argument parsing, servers named like commands; the server list on a pseudo-terminal with a fake scanner and ssh (keys, ssh's arguments, the terminal restored, the scan ended) | `cargo test` |
| OpenSSH ↔ BleStream ↔ `sshd -i`, MTU 20/185/512, packet reordering, 300 KB each way, PTY; session socket with `blesshctl session` | `tests/e2e-loopback.sh` |
| Licences, sources, RustSec advisories (main and fuzz crate) | `cargo deny check` (`deny.toml`) |
| Fuzzing smoke test, 30 s per target | job `fuzz-smoke` (`cargo +nightly fuzz run --fuzz-dir tests/fuzz …`) |
| The package `blessh` for arm64 and amd64 | job `deb`; locally `tests/docker/build-deb.sh` |
| The package in clean bookworm and trixie, installed by the installer script (wrong checksum, `--server` without sshd, unknown option refused; Bluetooth blocked, with stand-in files): the server stays off until enabled, BLE sessions get the system SSH configuration, `blesshctl status`, the client runs, purge | job `package` (`tests/e2e-package.sh`; locally `tests/docker/test-package.sh`) |
| macOS build, unit tests and the tarball with the launchd jobs | job `macos` |
| Protocol state machine (Kotlin, shared test vectors) | `BleStreamLinkTest` in the ConnectBot fork CI |

## Tier 2: long checks and bench tests, on request

Run on request, after substantial changes to the protocol, the daemon or
the packaging, and always before a release. They take tens of minutes to
hours and need root, a lot of memory or the bench, so they are not in CI.

| Check | How |
|---|---|
| Both transports over real BlueZ with two virtual controllers: L2CAP sessions, the ssh wrapper, a server picked from blessh's list (`tests/pick-drive.py` presses its key), two sessions on one link, the session limit, link loss, reconnects, the GATT stream with and without write responses (root, `hci_vhci`, `btvirt -l2`: dual-mode controllers, and no BLE MIDI from WirePlumber on them, see the top of the script) | `tests/e2e-vhci.sh` (`SERVER_HCI`/`CLIENT_HCI` when a real adapter holds hci0); again with `DAEMON_USER=nobody` (D-Bus policy) and with a small ATT MTU (`ExchangeMTU = 48`, `Channels = 1` in bluetoothd's configuration) |
| Undefined behaviour | `MIRIFLAGS=-Zmiri-disable-isolation cargo +nightly miri test -p blessh-core` (about 40 min; one test makes a session id from `/dev/urandom`) |
| Model checking: no frame of up to 16 bytes makes the decoder panic | `cargo kani -p blessh-core` (about a minute) |
| AddressSanitizer, LeakSanitizer | `RUSTFLAGS=-Zsanitizer=address cargo +nightly test --target x86_64-unknown-linux-gnu`, and the loopback test with such a build |
| Fuzzing, up to an hour per target | `cargo +nightly fuzz run --fuzz-dir tests/fuzz <target>`; overnight runs only when asked for |
| Bench: connecting and disconnecting, where most failures happen: many short sessions back to back and in overlapping pairs, logs of failed sessions kept | `tests/e2e-cycles.sh -n 10 -m all <name>` on the client node (Linux or macOS; `-t` bounds one session, 40 s by default) |
| Bench: client and server over the radio (installed packages on two bench nodes), both directions | `tests/e2e-bench.sh -s 1 <name>` (smoke, under a minute), `-s 2` (basics, a few minutes), `-s 3` (1 MB each way, 20 sessions in a row, link loss; about 10 minutes) on the client node; run the stages in this order |
| Bench: two client devices at the same time, phones, the macOS client and server against Linux and each other | by hand; not covered by btvirt. What was checked: [hardware.md](hardware.md). On a Mac somebody has to answer the prompt for the Bluetooth permission once |
| Bench: install and upgrade | S1, S13 and the other cases below that need no phone |

Bench nodes are shared: before a run, say which nodes it uses and for how
long, and nobody else touches them until the run is reported finished.
Host names and addresses of the bench stay out of the repository (see
[AGENTS.md](AGENTS.md)).

## Tier 3: phone, before a release

The cases below that need a phone (S2–S9 at least), run by a person on
each bench server, from the installation of the release candidate.

## Setup

Server:

```
sudo apt install ./blessh_<version>_<arch>.deb
blesshctl enable
```

or the installer script with `--server` (README, "Installing"). `enable`
prints the SSH host key fingerprint (the system's, the same as for network
SSH: `256 SHA256:… root@<host> (ED25519)`), note it, and the login policy
BLE sessions get from `/etc/ssh/sshd_config` (passwords, root login,
allowed users). If Bluetooth is off, its checks say so and how to switch
it on. Then check:

```
systemctl status blessh-server.service blessh-session.socket
journalctl -u blessh-server -n 20     # ends with "ready (BlueZ GATT application and advertisement registered, L2CAP channel on PSM 0x..)"
```

On Bookworm (BlueZ 5.66) the journal of `blessh-server.service` says that ECRED
was turned off (linux.md, "Bookworm"); the phone must not show a pairing
request.

The daemon advertises the host name. To change it, set
`BLESSH_NAME=my-pi` in `/etc/default/blessh` and run
`sudo systemctl restart blessh-server`.

Android client (ConnectBot blessh, package
`io.github.lomalkin.connectbot.blessh`, installs next to a Play Store
ConnectBot):

1. Hosts → **+** → protocol **blessh** → **Scan for Bluetooth LE servers**,
   allow "Nearby devices", pick the server, enter the user name, give the
   host a nickname of its own, save.
2. Tap the host, compare the fingerprint with the one `blesshctl enable`
   printed, log in.

Desktop Linux client (optional):

```
sudo apt install ./blessh_<version>_<arch>.deb
blessh
```

## Cases

| ID | Case | Pass criteria |
|---|---|---|
| S1 | Install | Package installs with the server off; `blesshctl enable` prints the fingerprint and login policy, both units active, journal shows `ready` |
| S2 | Discovery | The server appears in the client's scan, and not in the phone's Bluetooth settings (unless `--discoverable`) |
| S3 | Login | First connect shows the fingerprint `blesshctl enable` printed; logins succeed and fail as over network SSH (key login; password login only where the system allows it) |
| S3a | A jump, from a Linux or macOS client | `blessh -J <server> <host>` and `blessh -J <server>,<host 2> <host>` with network hosts behind the server: blessh's line names the server, and `echo $SSH_CONNECTION` on `<host>` begins with the address of the server (of `<host 2>`), not of the client; `scp -S blessh -J <server>` copies a file; `blessh -W <host>:22 <server>` prints the host's SSH banner. With the server's Bluetooth off the command fails, and its sshd logs no connection from the client |
| S4 | Full-screen programs | `htop`, `vim` or `nano`, `tmux` draw and respond correctly |
| S5 | Window resize | Rotating the phone (or resizing the terminal) resizes the remote terminal (`stty size`) |
| S6 | Bulk output | `cat /usr/share/common-licenses/GPL-3` or `dmesg` finishes; Ctrl+C during long output stops it |
| S7 | Exit and reconnect | `exit` ends the session; connecting again works without restarting anything |
| S8 | Link loss | Bluetooth off on the client, or out of range, mid-session: the session ends on the server (`who`; the journal shows `session …: ended`) and a later connect works |
| S9 | Second client | A second client while one is connected is refused with "another client is connected"; the first session is unaffected |
| S10 | Server reboot | After a reboot (and a `systemctl soft-reboot`, where the system uses it) the units start, the server is discoverable, login works |
| S11 | Bluetooth off and on on the server | `bluetoothctl power off`, then `on`: the server becomes discoverable again and login works |
| S12 | Audit log | `journalctl -u blessh-server` has session start and end lines with the device address and session id; the matching `blessh-session@*` unit has the same id followed by the sshd login line |
| S13 | Upgrade | Installing a newer package over the old one ends the active session (expected) and the server works afterwards |
| S14 | Long session | A session idle or in use for an hour or more stays alive |
| S15 | D-Bus policy | `sudo -u _blessh dbus-send --system --print-reply --dest=org.bluez /org/bluez/hci0 org.bluez.Adapter1.StartDiscovery` fails with `AccessDenied`; S2, S3, S7 and S8 pass |

### Audit log (S12)

```
journalctl -u blessh-server | grep 'session '
journalctl -u 'blessh-session@*' --grep '<session id>' -o with-unit   # names the unit
journalctl -u 'blessh-session@<n>-…'                      # that session's sshd lines
```

## What to report on failure

* `journalctl -u blessh-server -u 'blessh-session@*' --since '10 min ago'`
* `bluetoothctl --version`, `uname -r`, `/etc/os-release`
* Client: Android version and phone model; for app problems
  `adb logcat -d | grep -i -e BleStream -e "BLE " -e ConnectBot`

## Troubleshooting knobs

* `--readvertise` in `BLESSH_ARGS`: if the server stops being discoverable
  after the first session, this re-registers the advertisement after each
  session. Off by default because it broke reconnects in the
  virtual-controller tests.
* `RUST_LOG=debug` in `/etc/default/blessh` (as an extra line) for verbose
  daemon logs.

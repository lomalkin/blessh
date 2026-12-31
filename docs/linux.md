# blessh on Linux

The server and the client on Debian, Ubuntu and Raspberry Pi OS with
BlueZ. Installation in short: [README](../README.md#installing). The
macOS server: [macos-server.md](macos-server.md); `blessh` and
`blesshctl` on every platform: [client.md](client.md).

## Package

One package, `blessh`, on the Releases page: `arm64` for 64-bit Raspberry
Pi OS and Debian on ARM, `amd64` for PCs. It is the client and the
server, like the Homebrew formula on macOS; the server is off until it is
turned on. The installer script (README, "Installing") does the same as:

```
sha256sum -c --ignore-missing SHA256SUMS
sudo apt install ./blessh_<version>_arm64.deb
blesshctl enable
```

The package installs `blessh` and `blesshctl`, the systemd units (off),
the `_blessh` user (allowed only the BlueZ calls the daemon needs, through
a D-Bus policy; created on every machine, like other packages' system
users), `/etc/blessh/sshd_config` and, at the first installation, the
settings file `/etc/default/blessh`. A first installation prints how to
connect and how to turn the server on.

The server needs OpenSSH's server, which the package only suggests, so
that a machine used as a client does not get one: `sudo apt install
openssh-server` (it turns on network SSH too; BLE does not need it:
`sudo systemctl disable --now ssh`). `blesshctl enable` refuses
without it and says so.

`blesshctl enable` (it asks for sudo) enables and starts
`blessh-session.socket` and `blessh-server.service`, then prints what
`blesshctl status` prints: a table of checks (BlueZ version, EATT on
Bookworm, Bluetooth service and adapters, sshd configuration, the server, whether it shows in device lists; each OK, WARN,
FAIL or NOTE with what to do), the name, the SSH host key fingerprint and
the login policy BLE sessions get. The last two lines say how to connect,
or why the server is not serving and the command that is next. `blesshctl
status` checks sshd's view of its configuration only as root (`sudo
blesshctl status`). The fingerprint alone:

```
ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
```

Upgrades restart a server that is on, which ends the active BLE
sessions, and print its status. If a release changes
`/etc/blessh/sshd_config` and you have edited yours, `apt` asks which one to
keep; the installer script keeps yours and leaves the new one beside it as
`sshd_config.dpkg-dist`.

## Server settings

Settings are variables in `/etc/default/blessh`; after a change, `sudo
systemctl restart blessh-server`:

| Variable | Meaning |
|---|---|
| `BLESSH_NAME` | advertised name; empty: the static host name from `/etc/hostname`, which neither DHCP nor avahi's renames on mDNS conflicts change |
| `BLESSH_ADAPTER` | Bluetooth adapter, for example `hci1`; empty: `hci0`, or the first adapter by name when there is no `hci0`. The server uses one adapter. Names follow the order in which adapters appear, so on a machine with several the name of one can change after a reboot; the adapter's address (`AA:BB:CC:DD:EE:FF`, shown by `blesshctl status`) can be given instead and stays |
| `BLESSH_MAX_SESSIONS` | sessions at a time over all transports; empty: 4 (`MaxConnections` in `blessh-session.socket` must allow as many) |
| `BLESSH_L2CAP` | `no` serves the GATT stream only; empty: `yes` |
| `BLESSH_DISCOVERABLE` | `yes` also shows the server in the Bluetooth device lists of phones and computers (see below); empty: `no` |
| `BLESSH_UNBLOCK_BLUETOOTH_ON_START` | `yes` lifts an rfkill block of Bluetooth when the server starts (see [Bluetooth blocked at start](#bluetooth-blocked-at-start)); empty: `no` |
| `BLESSH_ARGS` | other options of `blesshctl run --help`, as on a command line |

Each of the first five is also an option of the server (`--name`,
`--adapter`, `--max-sessions`, `--no-l2cap`, `--discoverable`). An option
in `BLESSH_ARGS` wins over its variable; a file from 0.3.3 or earlier,
which has only `BLESSH_ARGS`, works as before.

`blesshctl status` shows the settings that apply and where each
comes from, says which one is not valid, and notes a file that was
changed after the server started.

The package makes the file at the first installation and does not touch
it again, so an upgrade never asks about it. An empty variable counts as
not set: the default of the installed version applies, also after an upgrade
that changes it. A file made before 0.5.0 has the defaults of its time as
values, which stay. The variables of the installed version, with their
defaults, are in `/usr/share/blessh/default`.

### Receive MTUs of the L2CAP channels

`--l2cap-mtu` in `BLESSH_ARGS` sets how many bytes a client may send at a
time, for every L2CAP channel the server offers: one channel for each
number, in the order clients try them. The default is

```
BLESSH_ARGS="--l2cap-mtu 1024,64"
```

* It is about data from the client to the server only. What the server
  sends is bounded by the client's own option of the same name
  ([client.md](client.md#receive-mtu)); neither changes the other.
* The channel with 64 is for clients that stall on larger pieces: a Mac
  towards a controller without LE Data Length Extension, such as that of a
  Raspberry Pi Zero 2 W. Without a number of at most 64 such a client is
  left with the slower GATT stream or with nothing, and the server warns
  about it in its log.
* A small number is slow: with 64, uploads from a Mac to a Pi Zero 2 W ran
  at about 1 KB/s. Clients start with the small channel only when they know
  that they need it.
* There is no reason to change it in normal use; it helps to find out which
  size a pair of machines can do. `--l2cap-mtu 1024` alone means one
  channel. A number is at least 23; clients need not try more than the
  first four channels. `BLESSH_L2CAP=no` turns the channels off.

## Visibility

The server advertises without the discoverable flags, so the Bluetooth
settings of phones and computers do not list it: tapping it there would
only start a pairing, which blessh does not use. blessh clients (`blessh`,
ConnectBot blessh) scan for the blessh service and find it all the same
([protocol.md](protocol.md#discovery)). This hides nothing: the
advertisement and its name are public, and any BLE scanner app shows
them. `BLESSH_DISCOVERABLE=yes` puts the flags back.

## SSH settings

BLE sessions run `sshd -i -f /etc/blessh/sshd_config`, and that file only
includes `/etc/ssh/sshd_config`: the system SSH server's settings and host
keys apply, with its `sshd_config.d` drop-ins. `ssh.service` itself may
stay disabled. Settings meant for BLE sessions only go above the `Include`
line in `/etc/blessh/sshd_config` (sshd uses the first value it reads); the
file sets `SetEnv BLESSH=1` there, so a session can tell that it came over
BLE. sshd takes only the first `SetEnv` line it reads, so one in the system's
configuration has no effect in BLE sessions: add its variables to the line in
`/etc/blessh/sshd_config` (`SetEnv BLESSH=1 NAME=value`). sshd sees no source address for BLE clients, so `Match Address`
blocks do not apply to them. Show what BLE sessions get:

```
sudo sshd -T -f /etc/blessh/sshd_config
```

sshd passes over an `Include` that matches no file without a word, and
would then run on its built-in defaults: passwords allowed, whatever the
system's configuration says. blessh does not let that happen. When none of
the `Include` lines in `/etc/blessh/sshd_config` matches a file, every BLE
session is refused with a line in the journal, and `blesshctl status` says
`system's file not found`. This is the case on a system that keeps its SSH
server's configuration somewhere else than `/etc/ssh/sshd_config`: put the
right path into the `Include` line. A file without any `Include` is taken
as the administrator's own configuration for BLE sessions and is used as
it is.

## Logs and audit

```
journalctl -u blessh-server -u 'blessh-session@*'
```

Every session gets a random id. `blessh-server.service` logs it with the
client's BLE address and the transport (`l2cap` or `gatt`) when the
session starts, and with duration, byte counts and how it ended when it is
over. The session's `blessh-session@…` unit logs the same id, address and
transport, followed by sshd's login lines. Phones use private BLE
addresses that change every few minutes, so the address identifies a
connection rather than a phone.

## Turning the server off

BLE logins are possible while `blessh-server.service` and
`blessh-session.socket` run.

```
sudo systemctl stop blessh-server   # until the next boot
blesshctl disable                   # also at boot (asks for sudo)
blesshctl enable                    # on again
sudo apt purge blessh               # remove the client and the server
```

`stop`, `disable` and `purge` end the BLE sessions, also the one you type
them in, and Bluetooth is no way in from then on: have another one.

Upgrades restart a server that is on, which ends the active BLE sessions. In
such a session upgrade with `apt` or the installation script, which finish the
work all the same. `dpkg -i` ends with the session and leaves the package half
configured; the server works, and `sudo dpkg --configure -a` completes it.

## Requirements

* BlueZ 5.55 or later (tested with 5.66, 5.72, 5.82 and 5.85), systemd;
  for the server, the OpenSSH server package (only the `sshd` binary is
  used).
* For the server, SSH host keys. Installing or first starting OpenSSH's
  server makes them; on a system where neither has happened sessions end
  at once, and `sudo blesshctl status` says `sshd host keys none`:
  `sudo ssh-keygen -A` makes them.
* A 64-bit system (`arm64`, `amd64`); 32-bit Raspberry Pi OS is not
  supported yet.
* The kernel's Bluetooth drivers and the controller's firmware. Cloud and
  minimal images often leave them out, and blessh then finds no adapter. On
  Ubuntu 24.04 the drivers are in `linux-modules-extra`; Ubuntu 26.04 has
  them, but not all firmware (for a Realtek adapter:
  `linux-firmware-realtek`).
* A kernel with LE L2CAP connection-oriented channels: any current one.
  Before Linux 6.10 the kernel grants receive credits without regard to
  the socket buffer, which only matters when sshd stops reading.
* The Bluetooth adapter must be on. The daemon waits for it and logs what
  to do if it is blocked by rfkill (`sudo rfkill unblock bluetooth`) or
  powered off (`bluetoothctl power on`). The package does not change the
  rfkill state; the installer script does in one case
  ([Bluetooth blocked at start](#bluetooth-blocked-at-start)).
* A system that starts with its radios blocked can lose Bluetooth at a
  kernel upgrade: [Bluetooth blocked at start](#bluetooth-blocked-at-start).
* On a controller with extended advertising (`MaxAdvLen` above 31 in
  `busctl introspect org.bluez /org/bluez/hci0`) the server takes one
  client device at a time: the kernel does not advertise again while a
  client is connected. Several sessions from one device work.

`blessh-server.service` starts with `bluetooth.target` and, for boots where
that target does not come up (a systemd soft-reboot, where the adapter is
already there), with `multi-user.target`; it then starts bluetoothd through
D-Bus activation if `bluetooth.service` is enabled.

## Bluetooth blocked at start

The server never changes the rfkill state by itself: a block is often
set on purpose. Blocked, it waits, and `blesshctl status` and the
journal say `sudo rfkill unblock bluetooth`.

Raspberry Pi OS starts every radio blocked (`options rfkill
default_state=0` in `/etc/modprobe.d/rfkill_default.conf`) and restores
the saved state by the device's path. A new kernel can give the
Bluetooth device another path (seen between 6.12 and 6.18), for which
nothing is saved: after the reboot into the new kernel Bluetooth is
blocked, and so is the way in over BLE. One `sudo rfkill unblock
bluetooth` is remembered from then on. On such a system status has the
line `Radios at boot  blocked by default`, also while Bluetooth works: it
is the rule for a device for which nothing is saved, and does not mean that
the next boot blocks Bluetooth.

A fresh Raspberry Pi OS can have Bluetooth blocked in the same way. The
installer script with `--server` lifts a soft block of Bluetooth when the
system starts its radios blocked (`/sys/module/rfkill/parameters/default_state`
is 0) and the server is not on yet. It says so, with the way back: `sudo
rfkill block bluetooth`. It cannot tell a block of the system's from one
set by hand on such a system. Everywhere else, and when it upgrades a
server that is on, it leaves the block alone, and its last lines give the
command. `blesshctl enable` never lifts a block.

systemd-rfkill saves an unblock five seconds after it was made; a reboot
before that loses it, and a power cut can lose it for longer, until the
file is on the disk. The script waits for both. After `rfkill unblock` by
hand, wait ten seconds and run `sync` before you cut the power.

The script ends with status 0 also when the server is not serving yet.
After an installation that nobody watches, ask `sudo blesshctl status`: it
ends with 0 when a client can connect, else with 3.

Where BLE is the way into the machine, `BLESSH_UNBLOCK_BLUETOOTH_ON_START=yes`
in `/etc/default/blessh` lifts a soft block each time the server starts,
at boot too. systemd runs that step as root before the server
(`/usr/lib/blessh/unblock-bluetooth`, a few lines of shell); the server
itself has no privilege. The step takes five seconds, in which it looks
for the block again: at boot the system restores a saved block a moment
after the device appears. It is off by default, and with it a block set
on purpose does not last past the next start of the server. A hardware
block cannot be lifted.

## A controller that does not answer

A Bluetooth controller can stop answering while the kernel and BlueZ
still show its adapter as on: seen on Raspberry Pi boards under load and
with a weak power supply. Clients then do not find the server, or find
it and cannot connect. The kernel log has `Bluetooth: hci0: command tx
timeout` or `hardware error`.

`blesshctl status` asks the controller of the server's adapter for
its version, the one check that reaches the controller itself:

```
  Controller          answers, Bluetooth 5.0     OK
  Controller          does not answer            FAIL  reboot (docs/linux.md, the controller)
```

A controller can also fail outright: the kernel log has `hardware error`,
the kernel takes the adapter down, and status shows the adapter as off
with the server waiting for it:

```
  Adapter hci0        off, in use                WARN  bluetoothctl power on; if it fails: reboot
```

Status cannot tell that from an adapter somebody switched off, so the
hint has both steps: `bluetoothctl power on` does not bring an adapter
back after such a failure.

`blesshctl status` ends with status 0 when a client can connect, and
with 3 when the server is not serving, whatever the reason: it is not
running, its adapter is off, blocked or missing, the controller does
not answer, or sshd is missing, has no host keys or no configuration it can
use. A script can act on that if it asks as root (`sudo blesshctl status`):
without root sshd's host keys and configuration are not checked, and status
can end with 0 although every session is refused.

A controller can also answer and still not work: the link comes up, no
data gets through, and connections time out. Status cannot see that. It is
known of the Intel Wireless 7265
([hardware.md](hardware.md#what-to-know-about-the-devices)); switching the
adapter off and on helps for a while.

blessh does not reset a controller: that belongs to the system, and to
whoever looks after its hardware. On the boards tested here a reboot
brought the controller back.

## Desktop systems

Desktop Bluetooth settings (KDE, GNOME, blueman) switch the adapter off or
block it with rfkill, and restore that state at login; blessh then waits
until Bluetooth is on again. Some desktops record "off" by mistake when the
system shuts down, because bluetoothd stops before the desktop session; the
adapter is then off after every reboot. Fix it in the desktop settings
(KDE: Bluetooth, "When logging in": enable Bluetooth) or in the system
(`After=bluetooth.service` for `user@.service`, so sessions stop first).

## Bookworm (BlueZ 5.66): EATT and pairing requests


BlueZ before 5.67 enables EATT (several ATT channels per connection,
`Channels = 3`) by default. When a phone connects, bluetoothd opens an extra
EATT channel to it; the phone accepts EATT only on an encrypted link, so
bluetoothd asks the phone to pair. blessh does not use pairing. Cancel or
no answer drops the connection (no answer: after 30 s); accepting fails
("pairing rejected") but the session survives, and the request returns once
the phone changes its random address. BlueZ 5.67 stopped opening EATT to
devices that connected on their own and turned EATT off by default, so
Debian 13 and later are not affected, whatever `Channels` says.

blessh handles this itself. On BlueZ before 5.67, `blessh-server.service`
first runs `/usr/lib/blessh/eatt-off`, which turns off the kernel's
enhanced credit based L2CAP mode (ECRED, the `enable_ecred` parameter of
the `bluetooth` module). EATT needs it, so bluetoothd's EATT attempt fails
quietly and the phone is never asked to pair. The L2CAP channel uses the LE
credit based mode, which ECRED does not affect. Neither bluez's
configuration nor bluetoothd is touched; the journal of
`blessh-server.service` says when this happens. Effects and limits:

* Lasts until reboot and is renewed on every start of the service;
  removing the package turns ECRED back on.
* Applies to the whole system. On these BlueZ versions only EATT and the
  experimental LE Audio support use ECRED.
* An explicit `Channels` setting in the `[GATT]` section of
  `/etc/bluetooth/main.conf` is left alone: `Channels = 1` already turns
  EATT off; a larger value means the administrator wants EATT, and phones
  will then be asked to pair.

## iPhone and iPad clients

bluetoothd drops an iPhone or iPad that connects to a Linux server, or
tries to pair with it, although blessh needs neither. There is no blessh
client for iOS in this repository yet; clients written by others meet
this.

When a device connects, bluetoothd also acts as a GATT client towards it
and its battery plugin reads the device's Battery Level. An iPhone
protects that value: the read fails with Insufficient Authentication,
bluetoothd asks the phone to pair, and the kernel refuses the phone's
pairing request, since the adapter is not pairable. The phone shows no
pairing prompt. What follows depends on the BlueZ version:

| BlueZ | Seen on | What happens |
|---|---|---|
| 5.85 | Ubuntu 26.04 | bluetoothd disconnects the phone 4 to 5 seconds after it connected |
| 5.82 | Raspberry Pi OS (Debian 13) | the link stays up |
| 5.66 | Raspberry Pi OS (Debian 12) | the pairing attempt repeats about once a second and the link ends after about 26 seconds |

The blessh server takes no part in this exchange: any BLE app on the phone
that connects to the machine sees the same. `blesshctl status` does not
check for it. Android, Linux and macOS clients are not affected.

Two settings stop it. Both change bluetoothd for the whole machine, so the
package applies neither:

* Start bluetoothd without its battery plugin. The machine then no longer
  shows the battery level of Bluetooth LE devices connected to it; nothing
  else changes. The link stayed up with BlueZ 5.66, 5.82 and 5.85.

  ```
  sudo systemctl edit bluetooth
  ```

  ```
  [Service]
  ExecStart=
  ExecStart=/usr/libexec/bluetooth/bluetoothd -P battery
  ```

  ```
  sudo systemctl restart bluetooth
  ```

  Use the path of bluetoothd that `systemctl cat bluetooth` shows, and keep
  the options it already has.
* Turn bluetoothd's GATT client off: `Client = false` in the `[GATT]`
  section of `/etc/bluetooth/main.conf` (BlueZ 5.82 and 5.85 have the
  setting; the `main.conf` of 5.66 does not list it), then `sudo systemctl
  restart bluetooth`. This goes further: Bluetooth LE keyboards, mice and
  other devices that this machine uses as a GATT client stop working, and
  so does the GATT stream of the blessh client on this machine. The link
  stayed up with BlueZ 5.85.

Restarting bluetooth restarts the blessh server and ends its sessions.

These are observations of one or two connections per case, made with an
iPhone 16e (iOS 27.2.1) and a general BLE app. BlueZ knows the behaviour: its battery
plugin and iOS ([bluez#67](https://github.com/bluez/bluez/issues/67)), and
plugins that raise the security of a link that needs none
([bluez#1789](https://github.com/bluez/bluez/issues/1789)).

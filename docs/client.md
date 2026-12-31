# The blessh client

`blessh` and `blesshctl` on Linux and macOS: how a session connects,
what it changes in ssh's behaviour, and what each platform adds.
Installation: [README](../README.md#installing).

## Usage

```
blessh                             # pick a server from a list
blessh alice@                      # the same, logging in as alice
blessh alice@my-pi                 # by the advertised name
blessh alice@AA:BB:CC:DD:EE:FF     # by Bluetooth address (Linux)
blessh -p 22 -L 8080:localhost:80 alice@my-pi   # any ssh option or command
blesshctl scan                     # servers in range, for scripts
```

`blessh` runs the system ssh with a ProxyCommand of `blesshctl proxy` and a
HostKeyAlias (`blessh-<name>` or `blessh-<address>`), so the server's host
key is pinned under that name in `~/.ssh/known_hosts`; on the first
connection compare the fingerprint with the line `Host key` of `blesshctl
status` on the server. It also turns on ssh compression
(`-o Compression=no` turns it off), has ssh hide the rhythm of your typing
with fewer packets ([below](#the-rhythm-of-typing)) and keeps out of its
shared connections ([below](#shared-connections-controlmaster)). The user is
ssh's choice: `user@`, `-l`, `User` in `~/.ssh/config` for the server's
name, else the current user.

After `blessh` comes a server, `user@server`, or nothing for the list. What
is not a session is a command of [`blesshctl`](#blesshctl), so a server can
have the name of a command: `blessh scan` connects to one called `scan`.

The prefix `blessh-` keeps these keys apart from the network's: the same
name can mean one machine over Bluetooth and another over the network. If
the key is already known from the network, ssh says so on the first
connection (`This host key is known by the following other
names/addresses`). That is as good as comparing the fingerprint.

The same works from `ssh_config`:

```
# Keep this first in the file: without it ssh before 9.5 refuses every host.
IgnoreUnknown ObscureKeystrokeTiming

Host my-pi
    # In these two lines my-pi is the name the server advertises.
    ProxyCommand blesshctl proxy my-pi
    HostKeyAlias blessh-my-pi
    ObscureKeystrokeTiming interval:100
```

The two lines with `ObscureKeystrokeTiming` are about [the rhythm of
typing](#the-rhythm-of-typing). With that entry the server is a host like any
other for `scp`, `sftp`, `rsync` and `ssh-copy-id` (`scp notes.txt my-pi:`).
Without it, name `blessh` as their ssh program: `scp -S blessh notes.txt
alice@my-pi:`, `sftp -S blessh alice@my-pi`, `rsync -e blessh notes.txt
alice@my-pi:`.
A megabyte takes from half a minute to a few minutes, depending on
the two controllers; `rsync --partial` goes on where a broken transfer
stopped.

On Linux `BLESSH_ADAPTER` names the Bluetooth adapter to use, for example
`BLESSH_ADAPTER=hci1 blessh`: for the list, for `blesshctl scan` and for the
connection alike. It takes the adapter's address too
(`BLESSH_ADAPTER=AA:BB:CC:DD:EE:FF`), which stays the same when the names
change. Without it blessh takes `hci0`, or the first adapter by
name when there is no `hci0`. An adapter that is off is not replaced by
another: blessh says why it is off and names the others.

`BLESSH_PROXY_ARGS` passes options to the proxy, for example `--gatt`;
`blesshctl proxy --help` lists them.

### blesshctl

| Command | |
|---|---|
| `blesshctl enable`, `disable`, `status` | the server of this machine: [linux.md](linux.md), [macos-server.md](macos-server.md) |
| `blesshctl scan` | the servers in range, for scripts ([scan output](#scan-output)) |
| `blesshctl proxy <server>` | connects and relays the session over stdin and stdout: the ProxyCommand of `ssh_config` |
| `blesshctl run`, `blesshctl session` | what the system's services start: the server, and on Linux the helper of each session ([architecture.md](architecture.md#components)) |

`blesshctl <command> --help` lists the options of a command. `blesshctl` is
a script that runs `blessh --ctl`; as the first argument `--ctl` does the
same without the script. The ProxyCommand that `blessh` gives ssh, and the
services, call the program itself that way: `ps` and `ssh -v` show
`blessh --ctl proxy` and `blessh --ctl run`.

### Receive MTU

`--l2cap-mtu` of the proxy sets how many bytes the server may send at a
time on an L2CAP channel, one number of at least 23, 1024 by default:

```
BLESSH_PROXY_ARGS="--l2cap-mtu 512" blessh alice@my-pi
```

* It is about data from the server to the client only. What the client
  sends is bounded by the server's option of the same name
  ([linux.md](linux.md#receive-mtus-of-the-l2cap-channels)); neither
  changes the other.
* It is the usual size. Where 64 is needed, when the server is a Mac and
  this machine's controller has no LE Data Length Extension, the client
  takes it by itself, so there is no reason to change the option in normal
  use. It helps to find out which size a pair of machines can do.
* A small number is slow: downloads with 64 ran at about 0.4 KB/s.
* On macOS it has no effect: the system chooses the size.

### Shared connections (ControlMaster)

`blessh` gives ssh `-o ControlPath=none` after your own options, so a
`ControlMaster` in `~/.ssh/config` is not used for its sessions. ssh looks
for a master before it starts a ProxyCommand: `blessh my-pi` would go over
the network when `ssh my-pi` is open, and `ssh my-pi` over Bluetooth when
`blessh my-pi` is.

Several sessions to one server share the BLE link without it, but each
logs in. To share the login too, give a path on the command line, where it
counts, before the server:

```
blessh -o ControlMaster=auto -S ~/.ssh/ble-%C alice@my-pi    # each session
blessh -S ~/.ssh/ble-%C -O exit alice@my-pi                  # ends them all
```

Take a path that no network connection uses. `-O` without `-S` finds
nothing to control.

With `ProxyCommand blesshctl proxy` in `ssh_config` it is ssh that is started,
and your `ControlPath` applies. If a board has one entry for the network and
one for Bluetooth, give the latter a path of its own, above any `Host *`
that sets one:

```
# Keep this first in the file: without it ssh before 9.5 refuses every host.
IgnoreUnknown ObscureKeystrokeTiming

Host my-pi-ble
    HostName my-pi
    ProxyCommand blesshctl proxy %h
    HostKeyAlias blessh-my-pi
    ObscureKeystrokeTiming interval:100
    ControlPath ~/.ssh/ble-%C
```

### The rhythm of typing

ssh from OpenSSH 9.5 on hides when you press a key: in a session with a
terminal it sends a packet every 20 ms while you type and for one to three
seconds after, and the server answers each. Over Bluetooth that fills a
slow link, so that typing lags, and small packets both ways can hang the
controller of small Raspberry Pi boards ([known limits](#known-limits)).
`blessh` therefore gives such an ssh `-o ObscureKeystrokeTiming=interval:100`,
a packet every 100 ms. The rhythm stays hidden; what you type shows up to
about 0.1 s later.

Your own choice counts instead, on the command line or in ssh's
configuration:

```
blessh -o ObscureKeystrokeTiming=no alice@my-pi    # nothing hidden, the quickest echo
blessh -o ObscureKeystrokeTiming=yes alice@my-pi   # ssh's default, 20 ms
```

Only a `yes` in the configuration cannot be told from ssh's default; give it
on the command line.

With `ProxyCommand blesshctl proxy` in `ssh_config` it is ssh that is
started, so the entries on this page set the option themselves. An older ssh
does not hide the rhythm and does not know the option: without
`IgnoreUnknown ObscureKeystrokeTiming` at the top of the file, above every
`Host`, it refuses to connect to any host. ssh takes only the first
`IgnoreUnknown` it reads: if the file has one already, join the two in one
line at the top, for example
`IgnoreUnknown UseKeychain,ObscureKeystrokeTiming`. `scp`, `sftp`, `rsync` and
commands without a terminal do not need the option.

## Lost links

A session lives as long as its Bluetooth link. When the link goes away,
the session ends on the server and what ran in it is stopped, as with ssh
over a network. To keep a shell across that, run `tmux` (or `screen`) on
the server (Raspberry Pi OS comes without it: `sudo apt install tmux`):

```
blessh -t alice@my-pi tmux new -A -s main
```

This opens the tmux session `main`, or returns to it if it exists. After
a lost link the same command brings back the shell, its screen and the
programs that were running in it. Port forwards end with the session; the
next one sets them up again.

## Ports and proxies

ssh's forwarding works through blessh as it does over a network, at
BLE's speed: tens of KB/s at best.

* `blessh -L 8080:localhost:80 alice@my-pi`: a web page of the board on
  the client's `localhost:8080`.
* `blessh -R 1080 alice@my-pi`: the internet for a board that has no
  network. While the session is open, programs on the board go out
  through the client by the SOCKS proxy `localhost:1080`: `curl
  --socks5-hostname localhost:1080 -O https://example.com/firmware.bin`.
* `blessh -D 1080 alice@my-pi`: the other way round. The client reaches
  the board's network by the SOCKS proxy on its own `localhost:1080`,
  for example the page of a router that only the board can see: a
  browser set to that proxy, or `curl --socks5-hostname localhost:1080
  http://192.168.1.1/`.
* `blessh -J alice@my-pi admin@192.168.1.1`: a login, through the board, on
  a machine of the board's network that has no Bluetooth
  ([below](#a-jump-through-the-board)).
* `blessh -W 192.168.1.1:22 alice@my-pi`: only the connection to that port,
  on stdin and stdout, for programs that bring their own protocol.

### A jump through the board

With `-J` the first host is reached by blessh, over Bluetooth, and the rest
is ssh's, as with `ssh -J`:

* The board opens the TCP connection to the destination, so it is the board
  that looks up the name, and its sshd must allow forwarding
  (`AllowTcpForwarding`, on by default).
* You log in to the destination from your own machine, through the board. Keys
  and passwords stay with you, the board needs no ssh client, and the
  destination's host key is stored under its own name, without `blessh-`.
* Of several hosts, `-J my-pi,bob@inner`, only the first is reached over
  Bluetooth. If it is not found there, blessh fails; it never tries the
  network.
* As with ssh, `-F` and `-v` count for every host on the way, other options for
  the destination only. The user of each host is `user@`, or what
  `~/.ssh/config` says for it. A Bluetooth address can stand for the first
  name; a port given with it has no meaning.
* The session with the destination is compressed, as every session of
  `blessh`: all of it crosses Bluetooth. `-o Compression=no` turns it off.
* `-o ProxyJump=` on the command line is the same as `-J`. A `ProxyJump` in
  `~/.ssh/config` for a server that `blessh` connects to has no effect.
* `scp -S blessh -J alice@my-pi notes.txt admin@192.168.1.1:` copies a file
  this way; `sftp` takes the same options.

`-o ProxyCommand=` is refused: that is how blessh connects.

To have it without options, for ssh and everything that uses it, name the
board in the entry of the device behind it:

```
Host router
    HostName 192.168.1.1
    User admin
    ProxyCommand blessh -W %h:%p alice@my-pi
```

With the entry for `my-pi` [above](#usage), `ssh -J my-pi admin@192.168.1.1`
works as well. In both cases it is ssh that you start, so the line about
[the rhythm of typing](#the-rhythm-of-typing) belongs into the entry of the
device; `blessh -J` takes care of it.

## Choosing a server

Without a server, on a terminal, `blessh` lists the servers in range as
it hears them and connects to the one whose key you press:

```
$ blessh
Scanning for blessh servers · 1-9 a-z connect · 0 q Esc quit
 1  my-pi                          ▂▄▆█  -52 dBm  AA:BB:CC:00:00:01
 2  garage-pi                      ▂▄▆   -67 dBm  AA:BB:CC:00:00:02
 3  my-pi                          ▂▄    -74 dBm  AA:BB:CC:00:00:03  same name as 1
→ garage-pi
login as [alice]: pi
Tip: the user can be given at once, for example: blessh pi@garage-pi
```

* Keys `1` to `9`, then `a` to `z` without `q`, select rows; a row keeps
  its key, and rows are only added, never redrawn. `0`, `q`, Esc and
  Ctrl-C quit. Nothing else selects, Enter included.
* When the command names no user, the list asks who logs in once the
  server is chosen. Enter takes the name in brackets, which is the one
  ssh would use for that server. There is no question when the user is
  given (`blessh alice@`, `-l alice`, `-o User=alice`), or when
  `~/.ssh/config` sets a `User` of its own for the server. `blessh` with
  a server (`blessh my-pi`) never asks, as `ssh my-pi` does not.
* The signal is the strength of the first advertisement heard, in dBm and
  as four bars (`####` without a UTF-8 locale); colours only on a terminal
  and without `NO_COLOR`.
* On macOS the column after the signal is the start of CoreBluetooth's
  device identifier; `blesshctl scan` prints it whole.
* ssh options and a command given without a server apply to the server
  chosen: `blessh alice@ uptime`, `blessh -l alice`, `blessh -L
  8080:localhost:80`.
* ssh connects to the server's name, so the host key and `~/.ssh/config`
  entries are those of the name; a server whose name another row has, or
  whose name is not a valid server name, is reached by its address (on
  macOS its identifier) instead, and its host key is pinned under that.
  The proxy goes straight to the device chosen (`blesshctl proxy --device`)
  and refuses it if its INFO names another server by then.
* While macOS asks for the Bluetooth permission, a line says so, and
  another one when it is granted; the list then fills as usual.

The list's own process keeps the terminal and runs ssh; a child `blessh
--ctl scan --format tsv --timeout 0` scans, so on macOS ssh keeps the
terminal's privacy permissions (files in Documents, for example) while
the scan has blessh's Bluetooth permission. Without a terminal, `blessh`
alone is `blesshctl scan`.

## Scan output

`blesshctl scan` prints a row per server as soon as its advertised name and
signal strength are known, each server once; servers whose name never
came are printed at the end without one. `--timeout` sets the seconds to
scan (10 by default); `--timeout 0` scans until the process is stopped or
its parent exits. `--format` chooses:

* `human` (default): the name in a column 29 characters wide (the
  longest server name), the signal, the device, and `duplicate name`
  after a name an earlier row had; on a terminal also signal bars and
  colours.
* `tsv`: `name`, `rssi` and `id` separated by tabs, one row per line.
* `json`: one object per line, `{"name":"my-pi","rssi":-52,"id":"AA:BB:CC:00:00:01"}`.

The fields, in every format:

| Field | Value |
|---|---|
| `name` | the advertised name, empty if unknown; control characters and backslashes as `\xHH`, since anyone in range can advertise any name |
| `rssi` | signal strength in dBm, an integer |
| `id` | Bluetooth address (Linux) or CoreBluetooth identifier in lower case (macOS): what `blessh` and `blesshctl proxy` accept as the server |

Fields may be added after `id` in later versions; a reader ignores those
it does not know. Errors and notes go to stderr.

## Server names

A server advertises a name that follows host name rules, at most 29 bytes,
compared without regard to case ([protocol.md](protocol.md#names)).
Servers derive their default from the host name: the first part, other
characters replaced by hyphens.

`blessh my-pi` scans for up to 15 seconds and connects to the server with
that name, or fails; it connects to no other one:

* The name comes in another packet than the rest of the advertisement and
  can be missed. A server heard without it is connected to only if the
  system or the client remembers the device under this name.
* After connecting, the name in the server's INFO must be the one given. If
  it is not (the device was remembered under a name that another server has
  now), the client disconnects and scans on.
* The error lists who is in range, and apart from them the servers whose
  name was not heard:

```
blessh: no blessh server named "my-pi" found
  in range: attic, cellar
  in range, name not heard: AA:BB:CC:00:00:03 (try again, or connect by address)
  on my-pi, `blesshctl status` says whether it is serving
```

## Transports and fallback

The transports and the order in which a client tries them are part of the
protocol ([protocol.md](protocol.md#requirements)); this section describes
what `blessh` shows of them.

One line before the session says which transport is in use:
`blessh: my-pi AA:BB:CC:DD:EE:FF: l2cap, mtu 1024`, or `gatt, frame 497`
with a server that offers no channel. On macOS the line has the device's
identifier and the channel's PSM: `blessh: my-pi 8089ab2c-…: l2cap, psm
128`.

A server can offer several L2CAP channels. `blessh` checks each with a
short handshake before SSH starts and falls back to the next one (and to
the GATT stream) when a channel stalls. Which one it starts with it
decides at every session from the server's INFO and, on Linux, from what
its own controller answers
([protocol.md](protocol.md#choosing-the-channel)); it does not remember
which one worked. When the channel is not the usual first one, the line
says why: `l2cap, mtu 1251, receive mtu 64 (this controller has no Data
Length Extension)` when the client asked the server for small packets
from the start, `l2cap, mtu 64 (fallback: the first attempt stalled)`
when it got there after a stall. On macOS it is `l2cap, psm 129 (the
server's controller has no Data Length Extension)`. Such a session is slow
with bulk data.
When no channel works and there is no GATT stream to fall back to,
`blessh` says so and names what the server's INFO tells about it (`every
channel stalled, and the server has no GATT stream; …`): that pair has no
common transport ([protocol.md](protocol.md#pairs-without-a-common-transport)).
Several sessions to one server share its BLE link; the last `blessh` to
exit disconnects it.

## Known limits

What to expect of Bluetooth and of this release, on either side, and what
to do.

* **The Bluetooth controller of small Raspberry Pi boards can hang.** Seen
  on the Pi Zero 2 W and the Pi 3 B+, and once on a Pi 4. The terminal
  stands still, the board is not found or connections to it time out, and
  `blesshctl status` on the board says `Controller does not answer`, or that
  the adapter is off. Reboot the board; if Bluetooth was the only way in,
  switch its power off and on. More: [a controller that does not
  answer](linux.md#a-controller-that-does-not-answer).

  On the Zero 2 W it was traced to the kernel's serial driver, which can lose
  bytes when packets go both ways at once. The packets with which ssh hides
  [the rhythm of your typing](#the-rhythm-of-typing) bring it out: with ssh's
  default each of 16 sessions of 15 minutes of typing to a Zero 2 W broke,
  with the setting `blessh` uses one of 16, with
  `-o ObscureKeystrokeTiming=no` none of 16. Pastes, transfers and now and
  then a login can still hang the controller: of 400 logins from a phone to a
  Zero 2 W four did, and fourteen before 0.5.0's change to the login.
* **The Intel Wireless 7265 can stop carrying data** while everything shows
  it as working. Switch the adapter off and on, or use another one
  ([hardware.md](hardware.md#what-to-know-about-the-devices)).
* **A Mac serves only while it is awake and a user is logged in.** A locked
  screen is fine. Keep a Mac that you want to reach from sleeping
  ([macos-server.md](macos-server.md#setting-it-up)).
* **Bluetooth LE is slow:** tens of KB/s at best, and a few KB/s at most
  when sending to a Pi Zero 2 W. It is for a terminal and small files. Copy
  larger ones with `rsync --partial`, which goes on after a break, or bring
  up the board's network and use that.
* **Ctrl+C in long output takes up to 20 seconds** (`yes`, `cat` of a large
  file): what the server has sent already, about a megabyte, comes through
  before the prompt does. Look at long output with `less`.
* **Several sessions at once share the link.** While one of them moves
  data, typing in another can wait a few seconds, and a new login takes
  longer or fails: wait for the transfer to end. Give a transfer a `blessh`
  of its own; inside one [shared
  connection](#shared-connections-controlmaster) typing waits longer still.
* **A server takes four sessions at a time** (`BLESSH_MAX_SESSIONS` on Linux
  changes that), and only one over the GATT stream. With some controllers a
  Linux server takes one client device at a time: others do not find it
  until that one has left
  ([linux.md](linux.md#requirements)).
* **A lost link ends the session.** `tmux` on the server keeps the shell
  ([lost links](#lost-links)).
* **Some pairs cannot connect:** Android 7 to 9 to a Mac, which needs Android
  10; and a Mac to a Linux server that runs with `BLESSH_L2CAP=no`.
* **Not there yet:** clients for iOS, Windows and the browser; servers on
  anything but Linux and macOS; packages for 32-bit Raspberry Pi OS and for
  Linux systems that do not use `.deb`.

Finding a server, and `ssh_config`:

* A server that was renamed, a board whose card was written anew for
  example, can first appear under its old name on Linux: bluetoothd keeps
  the last name of every address and shows it until it hears the new one.
  Scan again, or connect by the address. A wrong session does not come of
  it: `blessh <old name>` refuses a server that says it has another name.
* The list does not show a server this machine is connected to already,
  nor one whose controller does not advertise while another client is
  connected; `blessh <name>` still reaches the first.
* On Linux the list and `blesshctl scan` show what bluetoothd knows. A
  server you had a session with can be missing for as long as you keep
  looking: wait a minute before the next look, or connect by its name, which
  works at once. After an earlier connection the name shown may be
  the server's Bluetooth device name instead of the one it advertises.
* A server name that is also a `Host` in `~/.ssh/config` gets that
  entry's settings over BLE too.
* While another machine has a session to this machine's server, a
  session from here to that machine's server fails on Linux; to a Mac it
  works.
* On Linux a scan on the client machine can end a running session about
  30 s later, when the server keeps advertising while connected
  (Raspberry Pi boards and Macs do): the list, `blesshctl scan`, a
  `blessh` looking for another server, `bluetoothctl scan on`, a desktop's
  Bluetooth settings. One more `blessh` to the server of the running
  session does not scan. bluetoothd
  drops a device it did not connect itself 30 s after a scan last saw
  it. `TemporaryTimeout = 0` in the `[General]` section of
  `/etc/bluetooth/main.conf`, then `sudo systemctl restart bluetooth`,
  stops that; blessh does not change this file.

## Linux

The client machine needs no settings for the L2CAP channel. The GATT
stream (servers run with `--no-l2cap`, or `--gatt`) needs EATT off on the
client as well (`Channels = 1` in the `[GATT]` section of
`/etc/bluetooth/main.conf`, the default since BlueZ 5.67); `blessh` warns
if it is on.

The client makes the LE link itself and reads INFO over its own ATT
channel, so the client machine's bluetoothd neither connects over BR/EDR
(to a Mac, for example) nor discovers and probes the server's services.
That matters when the server also publishes a GATT service that requires
encryption, such as BLE MIDI from PipeWire's WirePlumber: bluetoothd's MIDI
plugin would read it and ask to pair, and the link would drop. The GATT
stream still goes through bluetoothd; for it, turn off BLE MIDI in
WirePlumber on the server, or start the client's bluetoothd without the
MIDI plugin (`-P midi`).

## macOS

The client uses the L2CAP channel only (the GATT stream is not available
on macOS yet), so the server must offer one: Linux and macOS servers do.

The first use of Bluetooth makes macOS ask, on the Mac's screen, whether
`blessh` may use it. The permission belongs to blessh itself, not to the
terminal or to sshd: `blessh` runs itself again as its own "responsible
process", so it also works when started over SSH or from scripts once
granted, and the client and the server share it. While the question is
open, `blessh` says that it waits for the answer, for up to two minutes,
and says when Bluetooth is allowed; without an answer it reports "macOS
has not decided whether this program may use Bluetooth". macOS keys the permission to the program's signature: a build
signed ad hoc asks again after an upgrade.

macOS shows no Bluetooth addresses: `blesshctl scan` lists CoreBluetooth's
device identifiers instead, and `blessh user@<name>` selects by advertised
name. The client remembers which device had each server name
(`~/.cache/blessh/devices`): when it has not heard the server for 5
seconds, it also connects to that device directly, while it scans on. A
Mac now and then does not hear a server that is there, and a server may
not advertise right after a previous session's link went down. Without a
link to the server when the scan time is over, 15 seconds or what
`--scan-timeout` of the proxy says, the client fails.

# blessh - SSH over Bluetooth Low Energy

[![CI of the branch dev](https://github.com/lomalkin/blessh/actions/workflows/blessh.yml/badge.svg?branch=dev)](https://github.com/lomalkin/blessh/actions/workflows/blessh.yml?query=branch%3Adev)
[![License: BSD-2-Clause](https://img.shields.io/badge/license-BSD--2--Clause-blue.svg)](LICENSE)

`blessh alice@my-pi` opens an SSH session on a device nearby: no network,
no IP address, no pairing. It is a second way into a headless board: set
up Wi-Fi on a Raspberry Pi or fix a broken network without a serial cable
or a monitor. One program is the client and the server, on Linux and
macOS: `blessh` connects, `blesshctl` manages the server and has the
commands for scripts. Website: [blessh.org](https://blessh.org).

![blessh lists the servers in range; a key press opens an SSH session on a Raspberry Pi](docs/demo/blessh.gif)

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/how-it-works-dark.svg">
  <img src="docs/how-it-works.svg" alt="blessh runs the system ssh; ssh runs blesshctl proxy as its ProxyCommand; the proxy carries the SSH stream over Bluetooth LE to the blessh server on the device, which starts the system sshd">
</picture>

`blessh alice@my-pi` runs the system `ssh` with `blesshctl proxy` as its
ProxyCommand. The proxy carries the SSH stream over Bluetooth LE (an L2CAP
channel, GATT as the fallback) to the blessh server on the device, which
starts the system `sshd` for the session. The SSH session runs end to end
between `ssh` and `sshd`, with your keys and settings.

## Principles

* **No pairing.** The BLE link is neither paired nor encrypted; SSH does
  all of it: the client pins the host key, users log in with their keys or
  password.
* **The system's SSH server.** BLE sessions get the system sshd's
  configuration, host keys and login policy: what is allowed or refused
  over the network is allowed or refused over BLE.
* **Minimal changes to the system.** The Bluetooth stack is not
  reconfigured and other Bluetooth devices keep working; there is nothing
  to configure. On macOS no blessh code runs as root.
* **Any client, any server.** One [protocol](docs/protocol.md) for every
  platform, open to other implementations; it only grows in ways that keep
  installed clients working ([compatibility.md](docs/compatibility.md)).
  A few pairs cannot connect yet: Android 7 to 9 to a Mac, for example
  ([known limits](docs/client.md#known-limits)).

## Platforms

| Platform | Server | Client |
|---|---|---|
| Linux: Debian, Ubuntu, Raspberry Pi OS (BlueZ 5.55 or later) | yes | yes |
| macOS | yes | yes |
| Android 7 and later | — | [ConnectBot blessh](https://github.com/lomalkin/connectbot-blessh) ([releases](https://github.com/lomalkin/connectbot-blessh/releases)); L2CAP from Android 10; the GATT stream before, which a macOS server does not have yet |
| iOS, Windows, web | — | not yet |

What to expect, and what to do when something does not work: [known
limits](docs/client.md#known-limits).

# Installing

## macOS

```
brew install lomalkin/tap/blessh
```

To serve this Mac over Bluetooth as well (optional):

```
blesshctl enable         # asks for sudo once
blesshctl status
blesshctl disable
```

macOS asks once whether blessh may use Bluetooth. Remote Login does not
have to be on. Details: [docs/macos-server.md](docs/macos-server.md).

## Debian, Ubuntu, Raspberry Pi OS

One command installs the latest release for the machine (64-bit: `arm64`
or `amd64`). The server and the client, with the server on, for a
Raspberry Pi or a PC to log in to:

```
curl -fsSL https://blessh.org/install.sh | sh -s -- --server
```

It ends with a table of checks; the last lines say how to connect, or what
is left to do. A fresh Raspberry Pi OS can start with Bluetooth blocked: the
script lifts that block and says so. `blesshctl status` shows the table
again. Its line `Host key` is the fingerprint that ssh shows at the first
login.

The client only:

```
curl -fsSL https://blessh.org/install.sh | sh
```

Without curl, which a fresh Ubuntu desktop does not have:

```
wget -qO- https://blessh.org/install.sh | sh
```

For the server with wget, end that line with `sh -s -- --server`. The
address runs `install.sh` of the latest release, which checks the package
against the checksum it carries and installs it with apt; running it again
installs the latest release over what is there, which ends sessions over
Bluetooth: log in again. `blesshctl disable` turns the server off, `sudo apt
purge blessh` removes everything. To read the script first, download
`install.sh` from [Releases](https://github.com/lomalkin/blessh/releases)
and run `sh install.sh` or `sh install.sh --server`.

The server needs OpenSSH's server (`sudo apt install openssh-server`,
already there on most Raspberry Pi OS images); the script stops before
installing anything if it is missing, and says so. Installing it turns
on network SSH as well, which BLE does not need (`sudo systemctl disable
--now ssh`).

By hand: download `blessh_<version>_<arch>.deb` and `SHA256SUMS` from
[Releases](https://github.com/lomalkin/blessh/releases), then

```
sha256sum -c --ignore-missing SHA256SUMS
sudo apt install ./blessh_<version>_<arch>.deb
blesshctl enable         # the server is off until then; prints its checks
```

The server is hidden from the Bluetooth device lists of phones and
computers; blessh clients find it. Details:
[docs/linux.md](docs/linux.md).

# Usage

```
blessh                               # pick a server from a list, press its key
blessh alice@                        # the same, logging in as alice
blessh alice@my-pi                   # connect by the advertised name
blessh alice@my-pi uptime            # run one command
blessh -L 8080:localhost:80 alice@my-pi   # any ssh option: a web page of the board on localhost:8080
blesshctl scan                       # servers in range, for scripts
```

After `blessh` comes a server, `user@server`, or nothing for the list. The
rest is in `blesshctl`: `blesshctl --help` lists its commands.

A board whose Wi-Fi is down, brought back from a blessh session:

![In a blessh session on a board whose Wi-Fi is down: a ping fails, nmcli brings the connection up, the ping answers](docs/demo/wifi.gif)

`blessh` runs the system ssh, so every ssh feature works. The server's
host key is pinned as `blessh-<name>` in `~/.ssh/known_hosts`: on the first
connection compare its fingerprint with the line `Host key` of `blesshctl
status` on the server. The user is chosen as ssh does
(`user@`, `-l`, `~/.ssh/config`, else the current one). The same from
`ssh_config`:

```
# Keep this first in the file: without it ssh before 9.5 refuses every host.
IgnoreUnknown ObscureKeystrokeTiming

Host my-pi
    User alice
    # In these two lines my-pi is the name the server advertises.
    ProxyCommand blesshctl proxy my-pi
    HostKeyAlias blessh-my-pi
    ObscureKeystrokeTiming interval:100
```

With the last line typing sends fewer of the packets that can hang small
Raspberry Pi boards. If the file has an `IgnoreUnknown` already, see [the
rhythm of typing](docs/client.md#the-rhythm-of-typing).

With that entry `my-pi` is a host like any other for `ssh`, `scp`, `sftp`,
`rsync` and `ssh-copy-id`:

```
scp notes.txt my-pi:
rsync -av --partial ./site/ my-pi:site/      # goes on after a break
ssh-copy-id my-pi                            # no key yet? first: ssh-keygen -t ed25519
```

![scp copies a file to the board through blessh; blessh runs ls there to show it](docs/demo/copy.gif)

Without an entry, `rsync -av --partial -e blessh ./site/ alice@my-pi:site/`
works as well. BLE is slow, tens of KB/s at best and a few when sending to a
Pi Zero 2 W: fine for a terminal and small files.

A board without a network can go out through the machine blessh runs on:
`-R` gives the board a SOCKS proxy that leads there.

```
blessh -R 1080 alice@my-pi
# then, in that session on the board:
curl --socks5-hostname localhost:1080 -O https://example.com/firmware.bin
```

More of this kind, the board's network from the client (`-D`) and a jump
through the board (`blessh -J`): [docs/client.md](docs/client.md#ports-and-proxies).

More: [docs/client.md](docs/client.md).

# Settings

| What | Linux | macOS |
|---|---|---|
| Server name | `/etc/hostname`, or `BLESSH_NAME` in `/etc/default/blessh` | the computer's name, or `/etc/blessh/name` |
| SSH settings for BLE only | above the `Include` in `/etc/blessh/sshd_config` | same |
| Server options | variables in `/etc/default/blessh` | — |
| Shown in Bluetooth device lists | no; `BLESSH_DISCOVERABLE=yes` shows it | always (macOS decides) |
| Server state | `blesshctl status` | `blesshctl status` |
| Server log | `journalctl -u blessh-server -u 'blessh-session@*'` | `$(brew --prefix)/var/log/blessh.log` |
| Client cache | — | `~/.cache/blessh/devices` |

# Documentation

* [docs/protocol.md](docs/protocol.md): the specification; what a
  compatible client or server must do, with test vectors. Start here to
  write one. [docs/compatibility.md](docs/compatibility.md): how it may
  change.
* [docs/linux.md](docs/linux.md): packages, server settings, logs and
  audit, requirements, desktop systems, Bookworm.
* [docs/macos-server.md](docs/macos-server.md): the macOS server, and why
  it reaches sshd the way it does.
* [docs/client.md](docs/client.md): the commands `blessh` and `blesshctl`,
  transports, server names, [known limits](docs/client.md#known-limits),
  platform notes.
* [docs/SECURITY.md](docs/SECURITY.md): recommendations, threat model,
  reporting vulnerabilities.
* [docs/architecture.md](docs/architecture.md): design, platforms and
  components of this implementation.
* [docs/development.md](docs/development.md),
  [docs/testing.md](docs/testing.md): building, testing, releasing.
* [CONTRIBUTING.md](CONTRIBUTING.md): reporting a problem, sending a
  change, what to discuss first.

# License

BSD 2-Clause, see [LICENSE](LICENSE).

The Linux program has the D-Bus library built in, which is under the
Academic Free License 2.1 or the GNU General Public License 2 or later;
the package installs its licence text as
`/usr/share/doc/blessh/LICENSE.dbus`.

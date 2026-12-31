blessh is steadier on small Raspberry Pi boards, a fresh Raspberry Pi OS
serves after one command, and the commands that manage a machine have a
program of their own, `blesshctl`.

**The commands have moved: read the first section if you use `blessh scan`,
`blessh server` or `blessh proxy`.** `blessh my-pi` works as before. The
protocol keeps its version: 0.3.x and 0.4.0 clients and servers work with
0.5.0 in both directions, and so does the Android app.

**`blessh` connects, `blesshctl` manages**

Commands and servers shared one place on the command line, so a server
called `scan` or `server` could be taken for a command. Now a server,
`user@server`, or nothing for the list comes after `blessh`, and the
commands have moved to `blesshctl`, which the packages install beside it.
The old forms are gone: `blessh scan` looks for a server called `scan`.

| Before | Now |
|---|---|
| `blessh server enable`, `disable`, `status` | `blesshctl enable`, `disable`, `status` |
| `blessh scan` | `blesshctl scan` |
| `blessh proxy my-pi` | `blesshctl proxy my-pi` |
| `blessh server run` | `blesshctl run` |
| `blessh help` | `blessh --help`, `blesshctl --help` |

What to do after the upgrade:

| If you have | then |
|---|---|
| `ProxyCommand blessh proxy my-pi` in `~/.ssh/config` | write `ProxyCommand blesshctl proxy my-pi`. Add the two lines about `ObscureKeystrokeTiming` from the README too: they keep small Raspberry Pi boards from hanging while you type. Until then `ssh my-pi` ends with `no blessh server named "proxy" found`. Should ssh ask about a key for `blessh-proxy`, say no: somebody nearby has a server of that name |
| scripts with `blessh scan` or `blessh server …` | change the command; options, output and exit status are the same. The old form looks for a server of that name for about 15 seconds and fails; with an option, as in `blessh scan --timeout 5`, ssh ends it with `unknown option` and its own help |
| `blessh proxy` without a server | name the server; it used to connect to the first one it heard |
| a Linux machine with the server on | nothing; a login in the seconds while the package is replaced fails, try again. The comments in an `/etc/default/blessh` from before still name the old commands; the settings are the same |
| a Mac with the server on | nothing: the server restarts with the new version once no session is open, and brings its service file up to date |
| a reason to go back to an older version | on Linux install its package; on a Mac install it and, before you leave that session, run `nohup brew services restart blessh >/dev/null 2>&1 &`. Without it the server does not start at the next login |

**Clients**

* **Typing no longer hangs a Raspberry Pi Zero 2 W within minutes.** ssh from
  OpenSSH 9.5 on hides the rhythm of your typing with a packet every 20 ms.
  On these boards packets both ways at once can make the kernel's serial
  driver lose bytes, and Bluetooth is gone until a reboot: each of 16
  sessions of 15 minutes of typing broke. `blessh` now asks ssh for a packet
  every 100 ms: 1 of 16. The rhythm stays hidden, and your own setting
  counts. Entries with a `ProxyCommand` need a line of their own; see "The
  rhythm of typing" in `docs/client.md`. Pastes, transfers and, rarely, a
  login can still hang such a board; the cure for that is in the kernel.
* **`blessh my-pi` always goes over Bluetooth.** With a `ControlMaster` in
  `~/.ssh/config` it could join a connection over the network without a
  word, and hang when that network was gone. Sharing is still possible when
  you ask for it: "Shared connections" in `docs/client.md`.
* **`blessh -J my-pi admin@192.168.1.1` goes over Bluetooth to `my-pi`** and from
  there on with ssh: a login, through the board, on a machine that has no
  Bluetooth. Before, `-J` left Bluetooth without a word and ssh connected to
  `my-pi` over the network. `blessh -o ProxyCommand=…`, which did the same, is
  refused. See "A jump through the board" in `docs/client.md`.
* On a Mac the line before the session shows the present name of a renamed
  server, not the one macOS remembers.
* **On Linux a second `blessh` to the same server no longer ends the first.** It
  scanned for a moment although the link was there, and Linux's Bluetooth
  service then dropped the link half a minute later, in a third of our trials.
  A login to another server and the list of servers can still do it: "Known
  limits" in `docs/client.md`.
* On Linux a session ends when the kernel closed its Bluetooth channel after a
  damaged packet, on the client and on the server. It used to stand still and
  keep a processor busy; on the server it also kept one of the four places.
* Lock files in a shared temporary directory are only taken from their own user.
  Where `XDG_RUNTIME_DIR` is not set, another user of the same computer could
  put a link there, and blessh emptied the file it led to, unless the kernel
  prevented it, as current ones do by default.
* Clearer messages when the adapter is off, the link cannot be set up or is
  lost, or no server has the name.

**Servers**

* **A fresh Raspberry Pi OS serves after the one command.** That system starts
  with Bluetooth blocked. `install.sh --server` lifts the block at the first
  installation, says so, and says how to put it back. A block on another
  system, or one found by an upgrade, stays.
* **Do not type `brew services restart blessh` in a session over Bluetooth**,
  although Homebrew recommends it after every upgrade, also with older versions
  of blessh: the server stops, your session and Homebrew end with it, and the
  Mac is out of reach. No restart is needed after an upgrade; a form that works
  is in `docs/macos-server.md`.
* **A login hangs a small Raspberry Pi board less often.** At every login the
  client sends 2048 bytes to try the channel, and the server sent them back
  while they were still coming in. Where Bluetooth is on a serial line, as on
  many Raspberry Pi boards, the server now waits until they are all there, for
  at most a second: of 400 logins from a phone to a Zero 2 W 4 hung the board
  (1 %), before 14 (3.5 %). It takes about 0.1 s more. Older clients need no
  change.
* On Linux the installer, `enable` and `status` end with how to connect, or
  with what is still missing.
* `blesshctl status` on a Mac says FAIL, and ends with 3, when Bluetooth is off or
  not allowed; it used to say that all was well. It also says so when its sshd job
  is missing, and notes a job of an older version, which `blesshctl enable`
  replaces (sudo once). On Linux it ends with exit status 3,
  as documented, when `bluetooth.service` is disabled.

**Documentation**

* What you can meet and what to do about it is in one place: "Known limits" in
  `docs/client.md`.

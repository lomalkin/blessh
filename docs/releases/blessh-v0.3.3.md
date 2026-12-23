The list asks who logs in, and `scp -S blessh` works.

* `blessh` without arguments: once a server is chosen, the list asks
  `login as [alice]:` when the command names no user. Enter takes the name
  in brackets, the one ssh would use for that server; a name that is typed
  is used instead. There is no question when the user is given (`blessh
  alice@`, `-l alice`, `-o User=alice`), when `~/.ssh/config` sets a
  `User` for the server, or when the command names a server: with
  arguments blessh stays what scripts expect.
* `scp -S blessh`, `sftp -S blessh` and `blessh -- name` failed with
  "hostname contains invalid characters": blessh put its own ssh options
  after the `--` that ends the options. They work now, and are the short
  way to copy files without an entry in `~/.ssh/config`.
* macOS server: after the user logged out, `blessh server status` blamed
  the Bluetooth permission and proposed `blessh server enable`. It now
  says that nobody is logged in and that the server starts at the next
  login; a locked screen does not stop the server. Reported by iDoka.
* macOS client, first run: a line says when the Bluetooth permission was
  granted, since the line about waiting for it stays on the terminal. A
  first connection (`blessh alice@my-pi`) now waits for the answer to
  macOS's prompt, up to two minutes, as the scan does; it gave up after
  10 seconds.
* Documentation: `tmux` on the server keeps a shell across a lost link;
  the internet for a board without a network through the client (`-R`),
  the board's network from the client (`-D`) and a jump through the board
  (`ssh -J`); how the default Bluetooth adapter is chosen; Raspberry Pi OS
  can leave Bluetooth blocked after a kernel upgrade; corrections to the
  macOS server page.
* Dependencies: `serde` and `serde_json` (used at build time only) and
  `pin-project-lite` updated: the locked versions were yanked or had
  advisories.

The protocol and the servers' behaviour on the link did not change:
0.3.2 clients and servers work with 0.3.3 in both directions.

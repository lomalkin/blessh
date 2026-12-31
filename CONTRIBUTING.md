# Contributing to blessh

Reports, test results and changes are welcome. This page says how to
send each so that it can be used. Conventions for the code and the
documents are in [docs/AGENTS.md](docs/AGENTS.md); building and the
checks in [docs/development.md](docs/development.md).

## What to send, and what to discuss first

Send without asking:

* a report of something that does not work;
* a result on your hardware: which board, system and BlueZ version, what
  you tried, what happened;
* a correction to the documentation;
* a small fix.

Open an issue before you write code when the change

* touches the protocol, or what clients and servers already rely on
  ([docs/compatibility.md](docs/compatibility.md));
* affects other Bluetooth devices or services on the machine;
* changes the system: a privileged service, something that runs as
  root, settings of sshd or of the Bluetooth stack, anything that starts
  by itself after an install;
* adds a feature.

The issue is where the design is agreed. It saves you from writing
something that cannot be merged: blessh is a transport that carries a
plain SSH connection to the system's sshd, with as little change to the
system as possible ([docs/architecture.md](docs/architecture.md#principles)),
and some good ideas are outside of that.

Labels on an issue say where it stands: `planned` (accepted, no date),
`needs-info` (waits for its author), `out-of-scope` (not a task of
blessh), `upstream` (the cause is below blessh: BlueZ, the kernel, a
controller, macOS).

## Reporting a problem

Check first that the problem is in the latest release: only the latest
release is supported. A fix is made on the current code and comes with
the next release; older releases get no fixes of their own.

* `blessh --version` on both sides, and what `blessh server status`
  prints on the server.
* The hardware by model, the system and its version, the BlueZ version
  (`bluetoothctl --version`) and the kernel (`uname -r`).
* The exact steps, what you expected and what happened.
* The server's log for that moment. Linux: `journalctl -u blessh-server
  -u 'blessh-session@*' --since '10 min ago'`. macOS:
  `$(brew --prefix)/var/log/blessh.log`.

Replace host names, user names and Bluetooth addresses in what you paste
(`my-pi`, `alice`, `AA:BB:CC:DD:EE:FF`).

A security problem is not reported in a public issue: see
[docs/SECURITY.md](docs/SECURITY.md#reporting-a-vulnerability).

## Pull requests

* Branch from `main` (the last release) or from `dev` (what comes next),
  as you like, and open the pull request against either. It is merged into
  `dev`; moving it there and bringing it up to date is our work, not yours.
* One fix or one feature per pull request. A pull request that contains
  another open pull request cannot be reviewed or merged by itself: send
  them one after another.
* The title names the area and the change, for example `Linux server:
  advertise again when the adapter is switched back on`. Pull requests
  are squashed, so the title becomes the commit and a line of the
  release notes.
* Run the checks before you send it:

  ```
  cargo fmt --check && cargo clippy --all-targets -- -D warnings
  cargo test
  cargo build && tests/e2e-loopback.sh
  ```

* Say in the description what you tested, on which hardware and
  systems, and what you did not test. A change that depends on hardware
  is tried on real devices before it is merged; your results shorten
  that.
* A change of behaviour comes with a test, and with the documentation
  that describes it.
* CI runs on a pull request from a fork after a maintainer starts it.
* A draft pull request gets no CI run until it is marked ready for review.
  It runs without the repository's secrets, so its macOS build is signed
  ad hoc.

You answer for what you send: you have run it, and you can explain it.

## Changes to the protocol

After the design is agreed in an issue, the pull request has, together:
the code, unit tests and test vectors for what changed on the wire,
[docs/protocol.md](docs/protocol.md) and
[docs/compatibility.md](docs/compatibility.md) brought up to date, and
[docs/SECURITY.md](docs/SECURITY.md) if the change adds something an
attacker in range can reach. Installed clients and servers must keep
working with the new version.

## Kept out of the repository

Details of your machines (host names, addresses, user names), notes in
other languages than English, and planning files of coding tools.

## Licence

Your contribution is published under the licence of the project
([LICENSE](LICENSE)).

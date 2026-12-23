# Repository conventions

These rules apply to people and coding agents alike.

## Language

Everything in this repository is written in English: code, comments, log
and error messages, documentation, commit messages and file names. Notes,
quotes or research in another language are translated before they are
committed.

## File names

Lower case with hyphens (`protocol.md`, `e2e-vhci.sh`), except files that
tools and readers look for by their exact name: `README.md`, `LICENSE`,
`CHANGELOG.md`, `AGENTS.md`, `SECURITY.md`.

## No local details

Host names, addresses, user names, passwords and other details of the
machines used for testing are not committed (also not in commit messages).
Tools that need them read a local config: the repository has an
`*.example` file next to it, the real one is listed in `.gitignore`.
Documentation describes test machines by hardware and OS only.

## Commits

Commit messages describe the change. They carry no tool or agent
attribution (no `Co-Authored-By` for tools, no "Generated with" lines).

## How changes get in

Through a pull request to `dev`, one fix or one feature each, squashed
when merged; a change to the protocol, to other Bluetooth services or to
the system starts with an issue. The rules for sending one, and for
reporting a problem: [CONTRIBUTING.md](../CONTRIBUTING.md).

## Before changing behaviour

* Protocol and client-facing behaviour: read
  [compatibility.md](compatibility.md). Anything listed there must keep
  working with clients that are already installed.
* [protocol.md](protocol.md) is the specification for every
  implementation, including other people's. Whatever a peer relies on is
  stated there, and only there: other documents link to it instead of
  repeating it. A change a peer can observe updates protocol.md in the
  same commit.
* Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` and `cargo build && tests/e2e-loopback.sh`; for transport
  changes also `tests/e2e-vhci.sh` on a Linux machine with `btvirt`.

## Where things go

| File | Contents |
|---|---|
| [CONTRIBUTING.md](../CONTRIBUTING.md) | What to send and what to discuss first, reporting a problem, pull requests, changes to the protocol |
| [architecture.md](architecture.md) | Principles, platforms, transports, components, session model |
| [protocol.md](protocol.md) | The specification: requirements for clients and servers, discovery, names, GATT service, L2CAP channel and handshake, BleStream, test vectors |
| [compatibility.md](compatibility.md) | What installed clients rely on and how the protocol grows |
| [linux.md](linux.md) | Linux: packages, server settings, logs and audit, requirements, Bluetooth blocked at start, a controller that does not answer, desktop systems, Bookworm, iPhone and iPad clients |
| [macos-server.md](macos-server.md) | The macOS server: setup, names, logs, and how it reaches sshd (the options compared) |
| [client.md](client.md) | The `blessh` command: usage, server names, transports and fallback, Linux and macOS notes |
| [development.md](development.md) | Layout, checks, macOS builds, releases and their secrets |
| [SECURITY.md](SECURITY.md) | Recommendations, threat model, findings |
| [testing.md](testing.md) | How to test on real hardware |
| [hardware.md](hardware.md) | Hardware and OS versions verified so far; add a row after each hardware test |
| [backlog.md](backlog.md) | Ideas that are agreed to be useful but not scheduled |
| `releases/` | Release notes, `<tag>.md` (for example `blessh-v0.1.3.md`): what users must know when upgrading; the release job puts it before the commit list |
| [research/](research/) | Original architecture research: [ble-terminal-research.md](research/ble-terminal-research.md) with its working notes (historical; not updated); client platforms (web, macOS, Windows, iOS): working notes [client-platforms-notes.md](research/client-platforms-notes.md), summary for implementers [client-other-platforms.md](research/client-other-platforms.md) |

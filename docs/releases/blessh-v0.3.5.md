The Linux server refuses to serve with a weaker SSH configuration than
the system's, and its status tells a script whenever it is not serving.

* BLE sessions are refused when `/etc/blessh/sshd_config` includes no
  file that exists. That file brings in the system's SSH settings with
  `Include /etc/ssh/sshd_config`, and sshd passes over an `Include` that
  matches nothing without a word: on a system that keeps its SSH server's
  configuration somewhere else, BLE sessions ran on OpenSSH's built-in
  defaults, with passwords allowed. Now each session is refused with a
  line in the journal, and `blessh server status` says `system's file not
  found`. Debian, Ubuntu and Raspberry Pi OS have the file where blessh
  expects it and are not affected. See "SSH settings" in `docs/linux.md`.
* `blessh server status` on Linux ends with 3 whenever the server is not
  serving, whatever the reason: it is not running, its adapter is off,
  blocked or missing, the controller does not answer, or sshd is missing
  or has no configuration it can use. Before, only a stopped server and a
  silent controller did. An adapter that the kernel took down after a
  controller failure is such a case: the hint now names both steps,
  `bluetoothctl power on; if it fails: reboot`.
* `sudo blessh server status` names missing SSH host keys (`sshd host
  keys  none`) with the command that makes them. This is the state of a
  system where OpenSSH's server was installed but never started.
* The Bluetooth adapter can be named by its address: `BLESSH_ADAPTER` and
  `--adapter` take `AA:BB:CC:DD:EE:FF` as well as `hci1`, for the server
  and for the Linux client. Names follow the order in which adapters
  appear and can change after a reboot; an address stays.
* An upgrade of the `.deb` restarts the server once. Earlier upgrades
  left `blessh-server.service: Failed with result 'signal'` in the
  journal, though the server came up.
* The server's hints about a missing SSH server no longer name `apt`.
* Documentation: a scan on a Linux client can end a running session of
  another blessh on the same machine, with the BlueZ setting that stops
  it (`docs/client.md`, "Known limits"); SSH host keys and the kernel's
  Bluetooth drivers under "Requirements" in `docs/linux.md`.

The protocol, the transports and the macOS program did not change: 0.3.4
clients and servers work with 0.3.5 in both directions.

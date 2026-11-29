Large output no longer freezes sessions from Android phones.

* Sessions over the L2CAP channel: blessh handed the channel whatever was
  buffered in one piece. A phone accepts pieces of up to 65535 bytes, and
  on a Linux server whose controller has small buffers (no LE Data Length
  Extension: Raspberry Pi Zero 2 W, Pi 3 B) a piece of more than a few
  kilobytes never fitted the socket's send buffer. The server then used a
  whole CPU core and sent nothing: the session froze on the first large
  output (`dmesg`, a long file) and had to be closed. blessh now writes at
  most 1024 bytes at a time, on every platform. Found and fixed by
  tyetladd.
* macOS: with debug logging on (`RUST_LOG=debug`), closing a channel
  deadlocked the process. Found and fixed by tyetladd.
* Linux: `blessh server status` has a line about iPhone and iPad clients.
  bluetoothd tries to pair with an iPhone that connects, and some BlueZ
  versions then drop the link; docs/linux.md, "iPhone and iPad clients",
  describes it and the two settings that stop it. There is no blessh
  client for iOS in this repository yet; clients written by others meet
  this.
* `blessh --version` names the build: `blessh 0.3.2 (c7b971c)`, and
  `blessh 0.3.2~ci47 (c7b971c)` for a build between releases.
* Building from source needs Rust 1.89; the declared minimum of 1.79 was
  wrong for the locked dependencies.

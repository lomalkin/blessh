Connecting is quicker and more predictable: a client knows from the server
which channel works, finds a server by its name or says that it did not,
and remembers nothing that can go stale.

0.3.x clients and servers work with 0.4.0 in both directions, and so does
the Android app; two differences are named at the end.

**Clients**

* **No stall at the start, and no slow downloads that stay.** Between a Mac
  and a Linux machine whose Bluetooth controller has no LE Data Length
  Extension (a Raspberry Pi Zero 2 W for example), a channel with large
  packets stalls. Clients found the one that works by trying, and Linux and
  macOS clients remembered it: after a single stall downloads could stay
  many times slower for good. A 0.4.0 server says what its side needs, the
  client starts with the right channel, and nothing is remembered. The old
  file `~/.cache/blessh/channels` is removed at the first connection. With
  a server or a client of 0.3.x such a pair still tries, about 3 seconds
  longer.
* **`blessh user@name` connects to that server or fails.** The Linux client
  used to ask every server in range for its name when it had not heard the
  wanted one within 4 seconds; that took up to 45 seconds and connected to
  machines nobody asked for. Now it goes by the name alone, checks it once
  connected, and otherwise fails after 15 seconds with a list of who is in
  range. The macOS client also reaches a server whose name it did not hear
  but knows from before, and gives up after 15 seconds instead of 40.
* The Linux client goes to the GATT stream after one round of failed
  channels, not two, and `--gatt` towards a server without that stream (a
  Mac) says so at once.
* The line about the connection says why a slower channel was chosen.

**Servers**

* **`--l2cap-mtu` takes a list on Linux**, one channel for each number;
  the default is `1024,64`, the two channels there were. **`--l2cap-small-mtu`
  is gone:** if you set it in `BLESSH_ARGS`, write `--l2cap-mtu 1024,64`
  instead, or the server does not start. `--l2cap-mtu N` alone now means one
  channel. See "Receive MTUs of the L2CAP channels" in `docs/linux.md`.
* **Two clients in turn over the GATT stream.** A client that started within
  ten seconds after another one's session, while that one was still
  connected as phones are, could not start or lost its session. The Linux
  server now says that the stream is busy until the earlier client is gone.
  This concerns clients that cannot use L2CAP channels, and servers with
  `BLESSH_L2CAP=no`.
* A server at its session limit says "busy" in a way a program can tell from
  a refusal.
* A line that every session over the GATT stream left in the Linux
  server's journal ("half-opened stream") is a debug message now.
* The Debian package carries the licence of the D-Bus library that is built
  into the program.

**Protocol**

* `docs/protocol.md` and `docs/compatibility.md` were gone through by several
  readers for this release. They say now how the protocol grows: versions of
  each transport that client and server agree on, what may be added without
  one, and how either side learns that the other needs an update. Written
  for people who make clients or servers of their own; INFO no longer has
  `proto=1`.

**With 0.3.x on the other side**

* A 0.3.x client on Linux or macOS that meets a 0.4.0 server at its session
  limit does not say "busy". It takes the answer for a channel that does not
  work and ends with a message about that: on macOS at once, on Linux after
  about half a minute. Sessions that run are not touched. The Android app
  shows the reason.
* A client that others wrote and that insists on `proto=1` in INFO has to
  stop doing so. None is known.

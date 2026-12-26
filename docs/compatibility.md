# What clients rely on

Installed clients (ConnectBot blessh on Android, blessh on Linux, later
macOS, iOS and web clients) must keep working with newer servers, and the
other way round, and so must other implementations. The specification is
[protocol.md](protocol.md); this page lists what a change must not break,
and how the protocol grows. It holds from blessh 0.2.0, the first release
under this name; what came before is not counted.

## Kept stable

* **Discovery:** the service UUID `5b1e7e00-6d2c-4f4a-9a3e-2c1b0e8f4a10`
  in the advertisement; the advertised name is the server's name.
* **GATT layout:** INFO `…01` (read), RX `…02` (write, write without
  response), TX `…03` (notify), PSM `abdd3056-…` (read). No
  characteristic starts requiring pairing or encryption.
* **INFO:** `key=value` pairs separated by `;`; `proto=1` and `name` are
  always present; clients ignore unknown keys. Keys are lower-case
  letters, digits and `_`; the prefixes `s2c_`, `c2s_`, `psm_` and `x_`
  keep their meaning, and no key starting with `x_` is ever defined.
  A key that is absent means its default. A server sends no key twice.
* **L2CAP channels:** dynamic PSMs listed by INFO `psm` in the default
  order of the attempts, the first also in the PSM characteristic;
  security level low; the channel handshake: its ten-byte header (magic
  `BLSH`, version, flags or status, two lengths) and the form of its
  options, the same in every version, and the probe echo; a server speaks
  every version from 1 to INFO `chan`; then raw SSH; one session per
  channel.
* **GATT stream (BleStream v1):** header (type u8, sequence u16 LE), the
  four frame types and their payloads, sequence numbering of every frame,
  reorder window of 64, frame size min(ATT_MTU − 3, 500), one frame per
  ATT PDU with either write type on RX, the HELLO handshake (either side
  first, nothing before the peer's HELLO except HELLO or CLOSE with
  sequence 0), credit flow control, CLOSE reasons 0 to 4, `busy=1` in
  INFO while another device holds the stream. The test vectors in
  protocol.md stay valid and are checked by the Rust tests and by
  `BleStreamLinkTest` in the Android client.
* **Payload:** a plain SSH connection to the server's sshd with the
  system host keys; the package never changes them.
* **Behaviour:** the server ends a session when its channel or link goes
  away; a GATT client that subscribes while another device holds the
  stream gets CLOSE 1.

### From 0.4.0 on

These rules were written down for 0.4.0. Clients before it were not told
them, so a server that wants to keep those clients does not rely on them:

* An INFO value that a client does not understand counts as an absent key,
  and of a key that occurs twice the first counts. A server therefore gives
  a known key no value that an older client would misread.
* The status of a reply is read by its range. A client that does so sets
  flag 0 of its hello; to a client without the flag a server sends the
  statuses 0 and 1 only. Released clients without it differ in what they
  make of another status: some go on, some take it for a refusal.
* A client gets to at least the first four channels of `psm`. Before 0.4.0
  clients tried a list of any length; no released server lists more than
  two.
* A server leaves a link without a channel alone for thirty seconds
  ("Lifetime" in protocol.md). Released servers do.

`chan` as the highest version, and not the only one, is also written down
since 0.4.0, but every released client acts that way: it takes any `chan`
of 1 or more and speaks version 1. A later server with `chan=2` keeps those
clients, because it still speaks version 1.

## How the protocol grows

An addition can be ignored, needs consent or changes the format; what that
means and how each is announced is in protocol.md, "How the protocol is
extended". In detail:

* **INFO keys** may be added; `proto` and `name` stay. `mtu`, `busy`,
  `psm`, `chan` and `gatt` have been there since 0.2.0. `s2c_sdu`, `dle` and
  `psm_mtu` came with 0.4.0: hints for the first attempt, which a client
  that does not know them does without at the price of a slower start.
  The default of a new key is what a server that predates the key would
  mean by saying nothing. A known key may get new values, which clients
  from 0.4.0 on take for an absent key when they do not understand them.
  `busy` and `gatt` are the exceptions: their values stay `0` and `1`,
  because absence promises something there.
* **Channels** may be added to the `psm` list or reordered; the list may
  have any length. Clients make their attempts in the order of "Choosing
  the channel" (by default the listed order) and, if they need to, get to
  at least the first four channels, so every channel that a client may need
  is among those.
* **The receive MTUs** a client asks for are the client's own and may
  change, as long as one of at most 64 bytes stays among them; so may the
  receive MTUs of a server's channels.
* **Characteristics** may be added; existing UUIDs and properties stay.
* **Channel handshake:** options may be added (receivers ignore unknown
  types) and refusal reasons may change (clients show them, never parse
  them). Reply statuses may be added within the ranges of
  protocol.md; the ranges, and what a client does with a status of each,
  stay, so a client acts on a status it does not know by its range. A
  new handshake version is negotiated: `chan` names the highest version
  the server speaks, a client that speaks any version from 1 to
  that one sends the highest both speak, and a server keeps answering
  every version from 1 to its `chan`.
* **Flags of the channel's hello** say what the client understands. Bit 0
  is defined; a new one takes the next free bit of the table in
  protocol.md, no bit is used again for something else, and when they run
  out an option of the hello continues them.
* **HELLO flags** and **trailing bytes** of the GATT stream: both sides
  send 0 and ignore what they do not know. A flag has the same sense as in
  the channel's hello, in either direction: a side uses what needs consent
  only when the other's HELLO has the flag. The bits have a table of their
  own, which is empty.
* **New CLOSE reasons** may be added; receivers accept unknown reasons.
* **Not extensible without a version bump:** new GATT frame types and a
  different HELLO version (v1 receivers reject both); on a channel, what
  follows the header and the options of the hello and the reply.

## Not part of the contract

Server-internal details may change freely: the session socket and its
preamble, daemon options, unit names, log format, window sizes, MTUs,
timeouts, the session limit. The numbers that protocol.md gives a meaning
between the two sides are part of it: 23 and 64 bytes for a receive MTU,
the first four channels, the largest options and probe, the 10 and 30
seconds a server gives a handshake, and the 30 seconds a link without a
channel is left alone; a server may be more patient, not less.

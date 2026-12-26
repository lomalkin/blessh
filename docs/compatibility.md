# What clients rely on

Installed clients (ConnectBot blessh on Android, blessh on Linux, later
macOS, iOS and web clients) must keep working with newer servers, and the
other way round, and so must other implementations. The specification is
[protocol.md](protocol.md); this page lists what a change must not break,
and how the protocol grows. It holds from blessh 0.2.0, the first release
under this name; what came before is not counted.

## Kept stable

This holds towards every peer that has not announced that it understands
something else: what needs consent (protocol.md, "How the protocol is
extended") may differ from this list towards a peer that has given it.

* **Discovery:** the service UUID `5b1e7e00-6d2c-4f4a-9a3e-2c1b0e8f4a10`
  in the advertisement; the advertised name is the server's name.
* **GATT layout:** INFO `…01` (read), RX `…02` (write, write without
  response), TX `…03` (notify), PSM `abdd3056-…` (read). No
  characteristic starts requiring pairing or encryption.
* **INFO:** `key=value` pairs separated by `;`; `name` is always
  present; clients ignore unknown keys. Keys are lower-case
  letters, digits and `_`; the prefixes `s2c_`, `c2s_`, `psm_` and `x_`
  keep their meaning, and no key starting with `x_` is ever defined.
  A key that is absent means its default. A server sends no key twice.
* **L2CAP channels:** dynamic PSMs listed by INFO `psm` in the default
  order of the attempts, the first also in the PSM characteristic;
  security level low; the channel handshake: its ten-byte header (magic
  `BLSH`, version, flags or status, two lengths) and the form of its
  options, the same in every version, as is the meaning of flags, statuses
  and option types; the probe echo; then raw SSH; one session per channel.
  INFO `chan` names every version the server speaks.
* **GATT stream (BleStream v1):** header (type u8, sequence u16 LE), the
  four frame types and their payloads, sequence numbering of every frame,
  reorder window of 64, frame size min(ATT_MTU − 3, 500), one frame per
  ATT PDU with either write type on RX, the HELLO handshake (either side
  first, nothing before the peer's HELLO except HELLO or CLOSE with
  sequence 0), credit flow control, CLOSE reasons 0 to 4, `busy=1` in
  INFO while another device holds the stream. INFO `gatt` names every
  version the server speaks, version 1 when absent; `gatt=0` means no
  stream. The test vectors in protocol.md stay valid and are checked by the Rust tests and by
  `BleStreamLinkTest` in the Android client.
* **What every version has in common** and the **mandatory versions**, today
  version 1 of either transport: "Versions" in protocol.md. As long as a
  version is mandatory, every two implementations that have a transport in
  common have a version of it in common.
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
* The status of a reply is read by its range. Released clients before
  0.4.0 differ in what they make of a status other than 0 and 1: some go on
  to their next attempt, some take it for a refusal. No released server
  sends one.
* A client gets to at least the first four channels of `psm`. Before 0.4.0
  clients tried a list of any length; no released server lists more than
  two.
* A server leaves a link without a channel alone for thirty seconds
  ("Lifetime" in protocol.md). Released servers do.

* `chan` and `gatt` are lists of versions. With version 1 alone they look as
  they always did. Released clients before 0.4.0 take a `chan` with more
  than one version for no channel at all, and use the GATT stream if there
  is one; any `gatt` but `0` they take for version 1. So the first server
  that speaks a second version of the channel loses them on L2CAP.

Before 0.4.0 servers also sent `proto=1`. No released client reads it, and
servers from 0.4.0 on do not send it.

## How the protocol grows

An addition can be ignored, needs consent or changes the format; what that
means and how each is announced is in protocol.md, "How the protocol is
extended". In detail:

* **INFO keys** may be added; `name` stays. `mtu`, `busy`,
  `psm`, `chan` and `gatt` have been there since 0.2.0. `s2c_sdu`, `dle` and
  `psm_mtu` came with 0.4.0: hints for the first attempt, which a client
  that does not know them does without at the price of a slower start.
  The default of a new key is what a server that predates the key would
  mean by saying nothing. A known key may get new values, which clients
  from 0.4.0 on take for an absent key when they do not understand them.
  `busy` is the exception: its values stay `0` and `1`, because absence
  promises something there. The values of `chan` and `gatt` are versions,
  never something else.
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
  stay, so a client acts on a status it does not know by its range.
* **A new version** of the channel or of the GATT stream is the last resort,
  for what an INFO key, an option or a flag cannot carry. The server names
  the versions it speaks, the client takes the highest it speaks too, and
  the server answers in that one. A version stops being mandatory only
  after a later one was mandatory beside it for at least one release, whose
  notes announced it ("Versions" in protocol.md).
* **Flags of the channel's hello** say what the client understands. None is
  defined; a bit that gets a meaning is not used again for something else,
  and when they run out an option of the hello continues them.
* **Reserved** values (flag bits, free statuses and option types) are not
  used by anyone until protocol.md describes them.
* **HELLO flags** and **trailing bytes** of the GATT stream: both sides
  send 0 and ignore what they do not know. A flag has the same sense as in
  the channel's hello, in either direction: a side uses what needs consent
  only when the other's HELLO has the flag. The bits are numbered apart from
  those of the channel's hello, and none is defined.
* **New CLOSE reasons** may be added; receivers accept unknown reasons.
* **Not extensible without consent or a new version:** new GATT frame types
  (v1 receivers reject them) and, on a channel, what follows the header and
  the options of the hello and the reply.

## Not part of the contract

Server-internal details may change freely: the session socket and its
preamble, daemon options, unit names, log format, window sizes, MTUs,
timeouts, the session limit. The numbers that protocol.md gives a meaning
between the two sides are part of it: 23 and 64 bytes for a receive MTU,
the first four channels, the largest options and probe, the 10 and 30
seconds a server gives a handshake, the 3 seconds within which a client
expects its reply, and the 30 and 120 seconds after which a link without a
channel or without a session may be disconnected; a server may be more
patient with a link, not less.

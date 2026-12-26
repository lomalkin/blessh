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
  A key that is absent means its default, and so does a key with a value
  the client does not understand. A server sends no key twice; of one
  that occurs twice a client takes the first.
* **L2CAP channels:** dynamic PSMs listed by INFO `psm` in the default
  order of the attempts, the first also in the PSM characteristic;
  security level low; the channel handshake (magic `BLSH`, version,
  status read by its range, probe echo, options) in a version from 1 to
  INFO `chan`, then
  raw SSH; one session per channel.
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

## How the protocol grows

* **INFO keys** may be added; `proto` and `name` stay. `mtu`, `busy`,
  `psm`, `chan` and `gatt` have been there since 0.2.0. `s2c_sdu`, `dle` and
  `psm_mtu` came with 0.4.0: hints for the first attempt, which a client
  that does not know them does without at the price of a slower start.
  The default of a new key is what a server that predates the key would
  mean by saying nothing, so it is never a positive claim. A known key
  may get new values: clients take a value they do not understand for an
  absent key.
* **Channels** may be added to the `psm` list or reordered; clients make
  their attempts in the order of "Choosing the channel" (by default the
  listed order), accept a list of any length and may use only its first
  four channels.
* **Characteristics** may be added; existing UUIDs and properties stay.
* **Channel handshake:** options may be added (receivers ignore unknown
  types) and refusal reasons may change (clients show them, never parse
  them). Reply statuses may be added within the ranges of
  protocol.md; the ranges, and what a client does with a status of each,
  stay, so a client acts on a status it does not know by its range. A
  new handshake version is negotiated: `chan` names the highest version
  the server speaks, a client that speaks any version from 1 to
  that one sends the highest both speak, and a server keeps answering
  every version from 1 to its `chan`. Every version starts its hello and
  its reply with `BLSH` and the version byte. Flags stay 0 until a
  version defines them.
* **HELLO flags** and **trailing bytes** of the GATT stream: both sides
  send 0 and ignore what they do not know; a new optional feature gets a
  flag bit and is used only when both HELLOs set it.
* **New CLOSE reasons** may be added; receivers accept unknown reasons.
* **Not extensible without a version bump:** new GATT frame types and a
  different HELLO version (v1 receivers reject both); on a channel, what
  follows the version byte in the hello and the reply of a handshake
  version.

## Not part of the contract

Server-internal details may change freely: the session socket and its
preamble, daemon options, unit names, log format, window sizes, MTUs,
timeouts, the session limit.

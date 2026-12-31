# blessh protocol

This is the specification of blessh on the wire: what a client and a
server exchange, and what each must do so that any client works with any
server. A client or server written from this document, in any language and
on any platform, is compatible with blessh; the implementation in this
repository follows it, and where they differ the document is right or the
difference is a bug. How the protocol may change without breaking
installed peers: [compatibility.md](compatibility.md).

A blessh server is a BLE peripheral that advertises one service. A client
connects, reads INFO and runs SSH over one of two transports: an L2CAP
connection-oriented channel (the main one) or the GATT stream BleStream v1
(the fallback). Either way the bytes are a plain SSH connection to the
server's SSH server.

The key words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119. The
whole document is normative, except platform notes, rationale and
sections whose title asks "why".

## Requirements

The rest of the document defines each item; this list is the checklist
for a new implementation.

A server:

* MUST advertise the service UUID and a name that follows the name rules
  ([Discovery](#discovery), [Names](#names)). It SHOULD advertise without
  the discoverable flags where the platform allows, unless its
  administrator asks otherwise.
* MUST serve the GATT service with the INFO characteristic, readable
  without pairing or encryption, with long reads; INFO MUST contain
  `name`, and the keys that describe the transports it offers
  ([GATT service](#gatt-service)).
* MUST offer at least one transport. A server with L2CAP channels MUST
  list them in `psm`, those a client may need among the first four, name
  in `chan` every version of the channel it speaks, put
  the first PSM in the PSM characteristic, and run the channel handshake
  on every channel ([L2CAP channel](#l2cap-channel)). A server that does
  not serve the GATT stream MUST say so with `gatt=0`. A server SHOULD
  serve the GATT stream: clients without L2CAP (web, Windows, Android
  before 10) have nothing else, and neither has a client towards which
  every channel stalls ([Pairs without a common
  transport](#pairs-without-a-common-transport)).
* SHOULD say in INFO what a client needs to choose a channel that does
  not stall, and only what it knows to be true
  ([Choosing the channel](#choosing-the-channel)).
* MUST carry one SSH session per channel, as plain bytes to an SSH server
  that uses the host's SSH configuration and host keys (on a system that
  has none, a host key that stays the same), and MUST end that
  session when the channel or the link goes away
  ([Lifetime](#lifetime)).
* MUST answer a channel whose hello it has read, header and options, and
  whose session it does not run with a reply that says so, not by closing
  it silently; a channel whose handshake does not complete it closes
  without a reply ([Channel handshake](#channel-handshake)).
* MUST speak, of every transport it offers, the versions that are
  mandatory, and answer a client in the version the client chose
  ([Versions](#versions)).
* MUST remove or escape control characters and invalid UTF-8 in what a
  client sent, the message of a CLOSE above all, before it logs or shows
  it: the client is not authenticated.
* MUST NOT use what a client has to understand first towards a client that
  did not say that it does ([How the protocol is
  extended](#how-the-protocol-is-extended)).

A client:

* MUST find servers by the service UUID whatever the advertising flags
  say, select them by name or address, compare names as the name rules
  say, ignore INFO keys it does not know and take a value it does not
  understand for an absent key ([Reading INFO](#reading-info)).
* MUST speak, of every transport it uses, the versions that are mandatory;
  use a transport only in a version that INFO names, the highest that both
  sides speak; and tell its user when there is none and, where the versions
  show it, which side is the older one ([Versions](#versions)).
* MUST use the L2CAP channels when the platform has L2CAP and there is a
  version for them: make its attempts in the order of
  [Choosing the channel](#choosing-the-channel), run the handshake, and go
  on, to the next attempt or to the GATT stream, as the table of events in
  [Channel handshake](#channel-handshake) says.
* MUST act on the range a reply's status is in, whether it knows the
  status or not ([Channel handshake](#channel-handshake)).
* SHOULD start with the attempt that INFO and its own controller point
  to, and SHOULD NOT carry over from an earlier link which attempt
  worked ([Choosing the channel](#choosing-the-channel)).
* MUST tell the user when no transport is left, distinctly from a timeout
  ([Pairs without a common transport](#pairs-without-a-common-transport)).
* MUST, on the GATT stream, follow the [client rules](#client-rules) and
  not subscribe while INFO has `busy=1` ([Session](#session), step 1).
* MUST pass the SSH bytes unchanged and leave authentication to SSH; it
  SHOULD pin the server's host key, under what its user asked for
  ([Discovery](#discovery)), since BLE names and addresses are not
  authenticated.
* MUST show the reasons of replies and CLOSE messages to the user and
  MUST NOT act on their text. They come from a device that is not
  authenticated, as names do: before it shows them, a client MUST remove
  or escape control characters and invalid UTF-8, SHOULD do the same with
  characters that change the direction of text, and MAY shorten them. It
  shows them as the words of the server ("the server refused the session:
  …"), so that they cannot pass for its own messages or for a prompt.
* SHOULD put a time limit on every step that waits for the server:
  connecting the link and a channel, reading INFO, the handshakes. A
  channel that opens after the client gave it up is closed without a hello.

Both sides MUST ignore unknown flags, options, keys and trailing bytes
where this document says so; that is how the protocol grows
([How the protocol is extended](#how-the-protocol-is-extended)).

A server offers the login of its SSH server to everyone in radio range,
whatever a firewall allows, and SSH's defences by source address do not see
who it is ([SECURITY.md](SECURITY.md)). The link is neither encrypted nor
authenticated: what protects a session is SSH and the host key the client
knows.

Checking an implementation: the test vectors below, for
[INFO](#reading-info), the [handshake](#channel-handshake), the
[choice of the channel](#test-vectors-for-the-choice) and
[BleStream](#test-vectors); against the implementation
in this repository, `blesshctl run` and `blesshctl proxy` on Linux or
macOS, and `blessh-loopback` for the GATT stream without a radio
([testing.md](testing.md)).

## How the protocol is extended

An addition belongs to one of three classes, by what happens when the
other side does not know it. The first that fits is taken: a new version is
for what neither of the others can carry.

| Class | What it is | How it is added |
|---|---|---|
| Can be ignored | a side that does not know it works as before | a new INFO key, or a new option of a hello or a reply. Receivers ignore those they do not know, so nothing announces it |
| Needs consent | a side that does not know it would misread it | the side that has to understand it says that it does, and the other uses it only then. A server says so with an INFO key or, on the GATT stream, a flag in its HELLO; a client with a flag in its hello or HELLO |
| Changes the format | a side that does not know it cannot read on | a new version of the transport ([Versions](#versions)) |

A flag is a statement of the side that sends it, "I understand this", and
asks for nothing. A side that relies on it checks the flag of this very
hello: what an earlier session said does not count.

The hello of the channel handshake has eight flag bits, and so has the
HELLO of the GATT stream; the two are numbered apart. None is defined: all
of them are reserved. Senders set them to 0, receivers ignore them. When
the bits of the channel's hello run out, an option of the hello continues
them.

**Reserved**, here and below, means: not to be used until this
specification describes it. That goes for every flag bit, every free
version, status of a reply, type of an option, reason of a CLOSE and type of
a frame, and for every INFO key that is not described here and does not
start with `x_`. What has had a meaning never gets another one, also when
nothing uses it any more.

### Versions

Each transport has versions of its own: the L2CAP channel, with its
handshake and what follows it, and the GATT stream. A version is a number
from 1 to 255. There is no version of the protocol as a whole.

The server names every version it speaks, in INFO: `chan=1,2` for its
channels, `gatt=1,2` for the stream. No version follows from another: a
server that names 2 only does not speak 1. Every channel of `psm` speaks
every version of `chan`.

The client chooses, before it opens anything:

1. For each transport that its platform has and the server offers, it takes
   the highest version that both speak. A transport without one is not
   used, as if the server did not offer it.
2. It uses the L2CAP channels if there is a version for them, and the GATT
   stream after them or instead of them if there is a version for that.
3. If no transport is left and a version is the reason, it MUST say so
   without trying a channel or the stream, with the versions of both sides.
   For a transport whose highest version on the server is below the lowest
   of the client, the server is the side to update; when the lowest version
   of the server is above the highest of the client, the client is. When
   neither holds, or two transports point to different sides, the client
   calls no side the older one.

When a session is possible and the server names, for a transport that the
client's platform has, a version above the highest that the client speaks,
the client SHOULD tell its user, once and before SSH starts, that the server
speaks newer versions and that an update of the client is worth considering,
and go on. It goes by the numbers alone. An older server that works is not
worth a message.

When one transport is used and the other was left out because of its
version, the client does not say that the server lacks it: when the first
one fails, it says that there is no version in common for the other. A
client whose handshake fails in the chosen version does not try a lower one
by itself.

The client says the version in its first message, the hello of a channel or
the HELLO of the stream, and the server answers in that version, never in
another. The server can have changed since the client read INFO, for
example by an upgrade. A server that does not speak the version of a hello
answers with status 129 ([Channel handshake](#channel-handshake)), one that
does not speak the version of a HELLO with CLOSE reason 2; either SHOULD
name the versions it speaks in its text for people. The user's next try
reads INFO again and finds the right one.

As long as a version is mandatory, two sides that have its transport in
common have a version in common. Who offers or uses a transport MUST speak
its mandatory versions, and MAY speak others:

| Transport | Versions described here | Mandatory |
|---|---|---|
| L2CAP channel | 1 | 1 |
| GATT stream | 1 | 1 |

A version leaves the last column only by a change of this document, and
only after a later one has been mandatory beside it in at least one
release of blessh, whose notes announced it: so implementations of
neighbouring releases understand each other. The one exception is a version
that is unsafe to speak. It leaves the table and the implementations at
once, by a change of this document that the notes of the release name, and
an implementation MAY stop speaking it before that. Its older peers get the
message of step 3.

What all versions have in common, since the choice rests on it:

* the service UUID, the characteristics INFO, RX and TX with their
  properties, the form of INFO and the meaning of `name`, `psm`, `chan` and
  `gatt`;
* on a channel, the ten bytes of the hello and of the reply up to and
  including `options_len`, the form of the options and their limit of 1024
  bytes, and the meaning of the flags, the statuses and the types of the
  options;
* on the GATT stream, the subscription to TX, one frame per write or
  notification, the header of a frame and its number 0 for the first,
  `"BLTM"`, the version and the flags at the start of the HELLO's payload,
  and the CLOSE frame.

Everything else may differ from version to version. A channel that only a
later version could use, or that needs other security, is announced by a key
of its own, not in `psm`. A change to what all versions have in common takes
another service UUID, and with it another protocol, whose servers the
clients of this one do not see.

INFO is not authenticated: a device can name fewer versions than the
server speaks and so make a client use an older one. This gives nothing
away, as SSH protects the session in every version. A version for which that
did not hold would be unsafe to speak. For the same reason the message that
a side should be updated is what the server says about itself, no more.

Test vectors. The client has the versions given for each transport, `-`
for a transport that its platform lacks. The result is the transports in
the order of use, each with its version, or the message:

| INFO | Client: L2CAP | Client: GATT | Result |
|---|---|---|---|
| `name=a;psm=128;chan=1` | 1 | 1 | L2CAP 1, GATT 1 |
| `name=a;psm=128;chan=1,2` | 1 | 1 | L2CAP 1, GATT 1 |
| `name=a;psm=128;chan=1` | 1,2 | 1,2 | L2CAP 1, GATT 1 |
| `name=a;psm=128;chan=2,1;gatt=1,2` | 1,2 | 1,2 | L2CAP 2, GATT 2 |
| `name=a;psm=128;chan=2,3;gatt=0` | 1,2 | 1 | L2CAP 2 |
| `name=a;psm=128;chan=1,3;gatt=0` | 1,2 | 1 | L2CAP 1 |
| `name=a;psm=128;chan=2` | 1 | 1 | GATT 1 |
| `name=a;psm=128;chan=1;gatt=2` | 1 | 1 | L2CAP 1 |
| `name=a;psm=128;chan=1,2;gatt=0` | - | 1 | no transport |
| `name=a;psm=128;chan=2;gatt=0` | 1 | 1 | update the client |
| `name=a;psm=128;chan=2;gatt=2` | 1 | 1 | update the client |
| `name=a;psm=128;chan=1;gatt=0` | 2,3 | 1 | update the server |
| `name=a;psm=128;chan=1,4;gatt=0` | 2,3 | 1 | no version in common |
| `name=a;psm=128;chan=1;gatt=2` | 2 | 1 | no version in common |
| `name=a;gatt=2` | - | 1 | update the client |
| `name=a` | 1 | 1 | GATT 1 |
| `name=a;gatt=0` | 1 | 1 | no transport |
| `name=a;psm=128;chan=1,x,,1,256,0;gatt=0` | 1 | 1 | L2CAP 1 |
| `name=a;psm=128;chan=x` | 1 | 1 | GATT 1 |
| `name=a;psm=128;chan=0` | 1 | 1 | GATT 1 |
| `name=a;gatt=x` | 1 | 1 | GATT 1 |
| `name=a;gatt=` | 1 | 1 | GATT 1 |
| `name=a;gatt=0,1` | 1 | 1 | GATT 1 |
| `name=a;gatt=0;gatt=1` | 1 | 1 | no transport |

## Discovery

The server advertises the service UUID `5b1e7e00-6d2c-4f4a-9a3e-2c1b0e8f4a10`
(16-bit list form is not used) and its name as the local name. The
advertising interval is the server's choice (blessh on Linux: 400 ms).
Clients scan for the UUID and select a server by name or by address.
Neither is authenticated: the SSH host key is.

Service data under this UUID, and UUIDs of the form
`5b1e7eXX-6d2c-4f4a-9a3e-2c1b0e8f4a10` that this document does not describe,
are reserved for later versions; clients ignore what they do not know.

The name is usually in the scan response of a legacy advertisement, so a
client that selects by name scans actively. A server advertises as much of
its name as its platform lets it. A client compares the advertised name
with the wanted one as [Names](#names) says. A server can be heard without
its name or with the beginning of it only (a shortened local name), or the
client's system can show it under another one; a client MAY then connect
to servers that advertise the service and take the name from INFO. Names
are not unique: of two servers with one name a client takes the first it
finds, and the address tells two honest servers apart.

A client looks the host key up, and pins it, under what its user asked
for: the name the user gave or picked, or the address or identifier when
the server was chosen by that. Case makes no difference there, as in SSH.
The client MUST NOT take the name in INFO instead: a device could then
advertise one name, give another in INFO, and pass for a server that is
merely new. A client MAY refuse a server whose INFO names another than the
one asked for. So a device that advertises a server's name can keep clients
from that server, but it cannot pass for it towards a client that knows the
server's key. At the first contact only the user can tell, by the
fingerprint.

A server SHOULD leave the LE General and Limited Discoverable flags out
of its advertisement (the Flags field then holds only "BR/EDR not
supported"), so that it stays out of the device lists of system settings,
where tapping it would only start a pairing that blessh does not use. A
server MAY advertise as discoverable when its administrator asks for it,
and MAY be unable to choose (CoreBluetooth sets the flags itself). Being
left out of those lists hides nothing: the advertisement and its name
remain public. Clients therefore MUST NOT rely on the flags: they scan
for the service UUID with an API that reports every advertisement
(Android's `BluetoothLeScanner`, CoreBluetooth, BlueZ discovery with an
LE filter, WinRT's advertisement watcher), not with a system device
discovery that reports discoverable devices only.

## Names

A server's name follows host name rules (RFC 1123 labels): ASCII letters,
digits and hyphens, parts separated by dots, no part empty or starting or
ending with a hyphen, at most 29 bytes (what fits the scan response of a
legacy advertisement). Names are
compared without regard to ASCII case, and a trailing dot is ignored.

A client takes an advertised name, or a `name` in INFO, that breaks these
rules for no name: it does not match it, store it or pass it on, and shows
it, if at all, escaped as it does reasons. Such a server can still be chosen
by address. A missing name is no reason to refuse a server.

A server that derives its name from the host's takes the first part of the
host name and replaces other characters with hyphens.

## GATT service

| Item | UUID | Properties |
|---|---|---|
| Service | `5b1e7e00-6d2c-4f4a-9a3e-2c1b0e8f4a10` | primary, advertised |
| INFO | `5b1e7e01-6d2c-4f4a-9a3e-2c1b0e8f4a10` | read: ASCII `key=value` pairs separated by `;` |
| RX (client → server) | `5b1e7e02-6d2c-4f4a-9a3e-2c1b0e8f4a10` | write, write without response: GATT stream |
| TX (server → client) | `5b1e7e03-6d2c-4f4a-9a3e-2c1b0e8f4a10` | notify: GATT stream |
| PSM | `abdd3056-28fa-441d-a470-55a75a52553a` | read: u16 little endian, present when the server offers a channel |

No characteristic requires encryption or pairing.

INFO says what the server is and offers. What a client says about itself
has its place in the hello of the channel handshake: in its flags, what it
understands ([How the protocol is extended](#how-the-protocol-is-extended));
in its options, anything else, and no such option is defined yet.

INFO is a string of at most 512 bytes, the limit of an attribute value:
`key=value` pairs separated by `;`. A key is made of lower-case letters,
digits and `_`. A value is made of printable ASCII characters: `;`, `=`,
the space, control characters and bytes outside ASCII never occur in a
value. The values of the keys defined here are of these kinds; a later key
may have another:

| Kind | Form |
|---|---|
| flag | `0` or `1` |
| number | one to five decimal digits without a sign, at most 65535; senders write no leading zeros, and a reader takes them as they are (`064` is 64) |
| list | numbers separated by `,`, none empty |
| name | a server name, as in [Names](#names) |

Some prefixes of a key have a meaning:

| Prefix | Keys that start with it |
|---|---|
| `s2c_` | are about data from the server to the client |
| `c2s_` | are about data from the client to the server: what a client has to observe when it sends. Reserved, none is defined |
| `psm_` | describe the channels: a list with one value for each PSM of `psm`, in the same order |
| `x_` | are not defined here and never will be: for experiments and for other implementations' own keys, best as `x_<implementation>_…` so that two of them do not meet |

A prefix has its meaning at the start of a key only: nothing inside an
`x_` key means anything here. The rule goes one way: a key about one
direction need not carry the prefix. A channel that carries something else
than this document's sessions would be announced by a key of its own,
neither in `psm`, where every client would run SSH on it, nor under a name
with `psm_`, which is a list beside `psm`.

Every key but `name` has a default, which is what its absence
means. A server need not send a key whose value is the default; sent
with that value, the key means the same as its absence.

The keys:

| Key | Value | Absent |
|---|---|---|
| `name` | name: the server's name, the one it advertises | always sent |
| `mtu` | number of 23 or more: the ATT MTU of the bearer the read arrived on (not the MTU of a channel), worked out at every read, for clients that cannot query it | not known |
| `psm` | list: PSMs of the server's L2CAP channels, each from 128 to 255 and none twice, in the default order of the attempts. The list may have any length; a client that needs to tries at least the first four, so a server puts among them every channel that a client may need | the server offers no channel |
| `chan` | list: every version of blessh's transport over L2CAP that the server speaks (`1` today), each from 1 to 255, in any order: of the handshake and of what follows it on the channel ([Versions](#versions)). Sent with `psm` | no channel |
| `psm_mtu` | list: the server's receive MTU on each channel, in bytes, each 23 or more; for all channels or not at all | not known |
| `busy` | flag: `1` while another device than the one that reads [holds the GATT stream](#when-a-device-holds-the-stream). Concerns the GATT stream only | `0` |
| `gatt` | list: every version of the GATT stream that the server speaks (`1` today), each from 1 to 255, in any order ([Versions](#versions)); or `0` alone when it does not serve the stream (a macOS server) | `1` |
| `dle` | flag: `0` when the server's controller, the one that carries the link, is known to have no LE Data Length Extension | it has it, or the server cannot tell |
| `s2c_sdu` | number N of 23 or more, an upper bound: a client whose controller has no LE Data Length Extension should ask this server for SDUs of at most N bytes, because the server's Bluetooth stack is known to stall sending larger ones to such a client ([Choosing the channel](#choosing-the-channel)) | the server's stack does not stall this way, or the server does not say |

A server whose INFO would exceed 512 bytes leaves out `x_` keys first, then
`s2c_sdu`, `dle`, `psm_mtu` and `mtu`, without which a client is only
slower. It never leaves out `psm`, `chan`, a `gatt` other than `1`, or
`busy=1`: absent, they would say something else. The description of a later
key says where in this order it stands. A client MAY ignore what goes
beyond 512 bytes.

The value can be longer than one ATT PDU, so a server serves long reads
(Read Blob) from the requested offset. `mtu` and `busy` are worked out when a
read starts, at offset 0, and the server MUST serve the parts that follow for
that device from the same value: parts of two values make a third one that
was never sent. A client that can exchange the ATT MTU SHOULD still do so
before it reads INFO, for servers before 0.4.0, which worked every part out
anew, and because fewer parts are faster.

Servers before 0.4.0 also send `proto=1`, which is ignored like any key a
client does not know.

INFO can be read by anyone in range, like the advertisement: `gatt`,
`mtu`, `s2c_sdu` and `dle` tell the kind of system and of controller,
`busy` that someone uses the GATT stream. The reason `busy (N sessions)`
of a reply tells how many sessions there are.

### Reading INFO

INFO comes from a device that is not authenticated, so a client reads it
without trusting its form:

* Pairs are split at `;`, and a pair at its first `=`. A pair without
  `=`, an empty pair (after a trailing `;`) and a pair whose key the
  client does not know, an upper-case or an empty one included, are
  ignored. Bytes that are no ASCII spoil only the pair they are in: its
  value is one the client does not understand.
* A server MUST NOT send a key twice. Of a key that occurs twice
  anyway, a client takes the first occurrence and ignores the others,
  also when it does not understand the value of the first.
* A key the client knows with a value it does not understand (of another
  kind, or outside the range the key has) is treated as absent: `dle=2`,
  `busy=yes`, `gatt=x`, `mtu=3` and `s2c_sdu=22` mean what no `dle`,
  `busy`, `gatt`, `mtu` and `s2c_sdu` mean.
* An element of `psm` that is not a number from 128 to 255 (the dynamic
  PSMs of LE), an empty one included, is skipped, together with its element
  of every `psm_` list, and so is one that repeats an earlier element: for
  `psm` this takes the place of the rule above. The "first four channels"
  are counted after that. A `psm_` list with another number of elements
  than `psm` as it was sent is ignored as a whole, and so is one with an
  element that the client cannot parse or that is outside the range the key
  has, also when that element belongs to a skipped PSM.
* An element of `chan` or `gatt` that is not a number from 1 to 255 is
  skipped, and one that repeats another adds nothing. A value of which
  nothing is left is treated as absent, except a `gatt` that is the single
  number 0.
* `psm` without `chan` and `chan` without `psm` mean that the server
  offers no channel.

Test vectors, the INFO of a Linux and of a macOS server:

```
name=my-pi;mtu=517;psm=128,129;chan=1;psm_mtu=1024,64;dle=0
name=my-mac;mtu=515;psm=192;chan=1;s2c_sdu=64;gatt=0
```

What a client makes of `chan` and `gatt` is among the test vectors of
[Versions](#versions).

What the lists of an INFO come to, as PSM/receive MTU of the server where
that is known:

```
psm=128,,129;chan=1                         : 128 129
psm=128,x,129;chan=1;psm_mtu=1024,512,64    : 128/1024 129/64
psm=128,x,129;chan=1;psm_mtu=1024,64        : 128 129
psm=128,129;chan=1;psm_mtu=1024,10          : 128 129
psm=128,x;chan=1;psm_mtu=1024,x             : 128
psm=128,129,128;chan=01                     : 128 129
psm=1,127,128,255,256;chan=1                : 128 255
```

What a client makes of an INFO that is not well formed, a key that
occurs twice included, is among the
[test vectors for the choice](#test-vectors-for-the-choice).

The PSM characteristic carries the first PSM under the UUID that Apple gives
for it (`CBUUIDL2CAPPSMCharacteristicString`). It does not replace INFO: a
client takes PSMs and versions from INFO, on iOS and macOS too, where
`openL2CAPChannel` takes any PSM.

## L2CAP channel

The server listens on LE credit based connection-oriented channels with
dynamic PSMs (0x80 to 0xFF, assigned at start-up) and security level low:
the client connects without pairing or encryption. A Linux server offers
two channels that differ only in the server's receive MTU: 1024 bytes,
then 64 bytes (`--l2cap-mtu 1024,64`, one channel for each number), and says
so in INFO `psm_mtu`. The second exists for senders that stall on large SDUs
([Choosing the channel](#choosing-the-channel)); it is slow, so a client
uses it first only when that section says so, and otherwise when the
first one fails the handshake. A macOS server cannot choose its MTU and
offers one channel.

A channel is one session. It starts with the handshake below, then
carries the SSH connection in both directions, nothing else: the client's
SSH library talks to `sshd -i` as it would over TCP. The channel is a
stream of bytes: where one SDU ends and the next begins means nothing,
in the handshake as in SSH.

### Channel handshake

The client sends a hello right after the channel connects; the server
answers with a reply and echoes the probe. All integers are little endian.

```
hello  = "BLSH" version:u8 flags:u8 probe_len:u16 options_len:u16 options probe
reply  = "BLSH" version:u8 status:u8 probe_len:u16 options_len:u16 options echo
option = type:u8 len:u8 value
```

- `version`: in the hello, the version the client chose
  ([Versions](#versions)), 1 today; in the reply, whatever its status, the
  version of the hello. The ten bytes up to and including `options_len`,
  the form of the options, and the meaning of the flags, the statuses and
  the types of the options are the same in every version, so a server can
  read, and refuse, the hello of a version it does not speak. A version can
  change what follows them, up to the end of the channel.
- `flags`: what the client understands, see
  [How the protocol is extended](#how-the-protocol-is-extended). All bits
  are reserved: senders set 0, receivers ignore them.
- `status`: 0 when the server runs the session. Every other status says
  that it does not, and its range says what the client does then: the
  table of statuses below.
- `options`: at most 1024 bytes. The options of a hello and those of a
  reply are numbered apart: a type means one thing in a hello and may mean
  another in a reply. Defined: in replies of any status but 0, type 1, the
  reason (UTF-8, at most 255 bytes, cut between characters). All other
  types, in hellos and in replies, are reserved; type 200 is used by the
  test vectors as one that is not known, and will not get a meaning.
  Receivers ignore types they do not know, and type 1 in a reply with
  status 0, so options can be added without breaking older peers. A server
  does not send the options of a hello back. Of a reason that occurs twice
  the first counts; whether another option may be repeated, and what that
  means, its description will say. Options are cut off when the `len` of
  one goes beyond `options_len`, and when a single byte is left at their
  end.
- `probe`: `probe_len` bytes (at most 8192) of any content that gives
  nothing away, since it goes out before anybody is authenticated; clients
  send 2048, about the size of an SSH key exchange init, the first large
  message of a session. The server sends its reply as soon as it has read
  the hello's header and options, and well within the 3 seconds after which
  a client takes the channel for stalled; then it writes back the probe,
  before anything of the SSH session. It writes back every byte as it
  arrives, or it MAY hold the echo back until the whole probe is in, for at
  most 1 second after its reply: when that is over, it writes back what has
  arrived, and the rest as it arrives. The echo comes in pieces of any
  size. So the client MUST read the reply and the echo while it still sends
  the probe, since a server that cannot write its echo stops reading, and
  it MUST NOT wait for a part of the echo before it sends the rest of the
  probe. The client sends nothing after the probe until the
  whole echo has arrived; then SSH starts, and what comes after the last
  byte of the echo, in the same SDU too, belongs to it.

On an attempt whose SDUs are small in one direction (the client's receive
MTU on it is at most 64 bytes, or the `psm_mtu` of the channel is:
[Choosing the channel](#choosing-the-channel)), a probe of 2048 bytes
takes seconds and, cut into small SDUs, shows no more than one of them
does. The client MAY send a probe as long as that receive MTU instead,
the smaller one if both are at most 64 bytes; the clients in this
repository do. A receive MTU above 64 bytes does not shorten the probe,
also when it is the N of `s2c_sdu`.

The statuses of a reply. A client acts on the range a status is in and
need not know the status itself:

| Status | What the client does | Named now | Reserved |
|---|---|---|---|
| 0 | has its session: in version 1 the echo follows, then SSH | 0: accepted | |
| 1 to 63 | a final refusal: it ends the whole connection attempt, on every channel and on the GATT stream, and shows the reason | 1: refused, the general refusal | 2 to 63 |
| 64 to 127 | this attempt only: the client goes on to its next attempt, which can be on the same channel with another receive MTU | 64: not on this attempt | 65 to 127 |
| 128 to 191 | not now: the client ends the whole connection attempt and shows the reason; trying again later may work | 128: busy; 129: the server does not speak the version of the hello | 130 to 191 |
| 192 to 255 | takes the attempt for failed and goes on to its next attempt | none | all |

A reply with another status than 0 has `probe_len` 0 and no echo. After it
the server reads on and discards what arrives, and closes the channel when
the client has closed it, or after 2 seconds: on some systems a close
overtakes the data written before it, and the client would take the refusal
for a failed channel. The client ignores the `probe_len` of such a reply and
the options it does not know. A reply with status 1 MUST have a reason option
and any other such reply SHOULD; a client accepts one without. Reasons are
text for people; clients show them, or that none was given, and never parse
them.

Which status a server sends: 128 with a reason like `busy (4 sessions)` when
its session limit is reached; 129 for a version it does not speak; 1 with a
reason like `session unavailable` when it cannot start the SSH server or is
stopping, and for every other refusal.

A status that this specification adds comes from the range that says what a
client is to do with it, so that a client older than the server does the
right thing. What a status from 192 to 255 means is not said yet, so a
client MUST NOT read one as a refusal.

A client that got "not now" does not try again by itself: that is for its
user to decide.

Platform notes: before 0.4.0 the servers in this repository sent `busy` with
status 1; what older clients make of 128 is in
[compatibility.md](compatibility.md).

The client checks the reply and the echo, the form of a reply before its
status: a reply that is not well formed is no refusal, whatever its status.
What ends an attempt, and what the client does then:

| Event | The client |
|---|---|
| The channel does not connect | makes its next attempt |
| Nothing of the reply or the echo arrives for 3 seconds (`--stall-timeout`): the channel counts as stalled | closes it and makes its next attempt |
| The handshake as a whole takes more than 30 seconds | closes the channel and makes its next attempt |
| The reply does not start with `BLSH`, has another version than the hello, has options that are too long or cut off, or is accepted with another `probe_len` than the hello's | closes the channel and makes its next attempt |
| The echo differs from the probe, or the channel closes before the echo is complete | closes the channel and makes its next attempt |
| The reply is well formed and has another status than 0 | does what the table of statuses says for its range. Where that ends the connection attempt, there is no further attempt, on a channel or on the GATT stream: the server's limit applies to every transport. The user can tell "not now" from a refusal |
| No attempt is left | uses the GATT stream where the platform has one and INFO names a version of it that the client speaks; otherwise there is [no transport](#pairs-without-a-common-transport). While INFO has `busy=1` it stays away from the stream and says that no channel works, that another client holds the stream, and that trying again later may work |
| The GATT stream fails too: no HELLO in time, a CLOSE, no RX or TX | shows why and ends the connection attempt |

The stall timeout runs from the moment the channel is open and starts
again with every byte of the reply or the echo. It does not bound a peer
that sends a byte now and then, hence the limit for the whole handshake.
Both run also while the client cannot send its probe because the channel
takes no more data: that is a stall like any other, and a refusal that
arrives meanwhile counts.

INFO comes from a device that is not authenticated, and more than a hundred
PSMs fit in it, each of which can cost a stall timeout or more. So a client
need not try them all: it MUST try the first four before it gives the
channels up, and whether it goes on is its own choice. The clients in this
repository do not.

Whether the server answers a channel that it does not serve depends on
how far the handshake came:

* Once it has read a whole and valid hello, header and options, and
  decides not to run the session, the server MUST answer with a reply of
  another status than 0: the client learns that the channel works, what to
  do next, and why.
* A hello of a version that the server does not speak is valid as far as
  its header and options go, and gets status 129. What its `probe_len`
  says does not matter then.
* A channel whose handshake does not complete is closed without a
  reply. That is a channel that sends something else than a hello: one
  that does not start with `BLSH`, has version 0, has options that are
  longer than 1024 bytes or cut off, or asks for a probe of more than
  8192 bytes. It is also a channel whose hello, header and options, is
  not complete 10 seconds after the channel opened. A channel whose
  handshake is not complete 30 seconds after it opened, the probe read and
  the whole echo written, is closed without another word. A server need not
  wait longer than that to get another reply out either.

A channel counts against the session limit from its hello on, so while its
probe is under way it does; before its hello it does not. It gives its place
back when the channel is closed, the link goes down or the server does not
run the session, whatever the server still has to clean up: the place of a
client's own failed attempt must not turn its next one away.

The handshake shows that the channel carries data both ways before SSH
starts; without it, a stalled channel looks like a hung login. The probe
goes out in SDUs as large as the client's stack makes them, up to the
server's receive MTU. The echo has no sizes of its own: the server writes
back the pieces in which the probe reached it, at once or held back, so the
SDUs of the echo are about as large as those pieces, and at most the
client's receive MTU. The handshake therefore does not prove that large
SDUs pass from the server to the client, and with a short probe it does
not prove it for the other direction either. It caught the stalls that
were seen, in either direction: there the probe reached the server in
large pieces or not at all. Its cost is one round trip and the probe:
about 0.1 to 0.3 seconds on a typical link with a probe of 2048 bytes. In
small SDUs the same probe takes 2 to 5 seconds, about what a stall costs,
which is why such an attempt has the short probe; that one shows that SDUs
of the small size pass both ways, and nothing about larger ones in the
direction that is not small. The GATT stream has no probe: that it does
not stall where a channel does is an assumption, which nothing seen so far
contradicts.

Platform notes: the Linux server in this repository holds the echo back when
its adapter is on a serial line (UART), as on many Raspberry Pi boards, and
nowhere else. There Linux can lose bytes on their way to the controller
while others come in from it, and the controller then stops until it is
reset; a probe and its echo under way at the same time are such traffic, at
every login. What it costs: the echo starts later, by the time the probe
takes, and a channel that stops in the middle of the probe is found up to 1
second later.

Test vectors (version 1, a 4-byte probe `abcd`; real clients send 2048
bytes):

```
hello, probe "abcd"         : 42 4c 53 48 01 00 04 00 00 00 61 62 63 64
reply, accepted             : 42 4c 53 48 01 00 04 00 00 00   (then the echo 61 62 63 64)
reply, refused "busy"       : 42 4c 53 48 01 01 00 00 06 00 01 04 62 75 73 79
reply, refused, no reason   : 42 4c 53 48 01 01 00 00 00 00
reply, status 64 "no"       : 42 4c 53 48 01 40 00 00 04 00 01 02 6e 6f
reply, status 128 "busy"    : 42 4c 53 48 01 80 00 00 06 00 01 04 62 75 73 79
reply, status 192, no reason: 42 4c 53 48 01 c0 00 00 00 00
hello with an option of the unknown type 200, value "x"
                            : 42 4c 53 48 01 00 04 00 03 00 c8 01 78 61 62 63 64
the server's reply to it    : 42 4c 53 48 01 00 04 00 00 00   (then the echo)
a reply with such an option, which the client ignores
                            : 42 4c 53 48 01 00 04 00 03 00 c8 01 78   (then the echo)
hello of version 2          : 42 4c 53 48 02 00 04 00 00 00 61 62 63 64
reply of a server that speaks version 1 only, reason "v1"
                            : 42 4c 53 48 02 81 00 00 04 00 01 02 76 31
```

The last pair shows the server's rule: a client that follows `chan` does
not send version 2 to a server that says `chan=1`, unless the server
changed after INFO was read. After the
replies with the statuses 64 and 192 a client makes its next attempt;
after those with 128 and 129 it ends the connection attempt, as after a
refusal. The ends of the ranges are the statuses 1, 63, 64, 127, 128,
191, 192 and 255.

### Choosing the channel

A large SDU sent to a peer whose controller has no LE Data Length
Extension (LE feature bit 5) can stall, depending on the sender's
Bluetooth stack: nothing arrives until the receiver asks for small SDUs.
The handshake catches it, at the price of the stall timeout. So that a
pair which is known to stall does not pay that price at every session,
each side says what it knows about itself, and the client starts with the
attempt that fits.

A receive MTU is **small** when it is at most 64 bytes. A Bluetooth stack
is a **stalling** one when it was seen to stall sending large SDUs to a
controller without the extension; today that is Apple's CoreBluetooth, and
no other was seen to.

An attempt is one channel of the server and, for a client that can choose
it, the client's receive MTU. Which receive MTUs such a client asks for,
and how many, is its own business, with one condition: a small one MUST be
among them, for every channel it tries. The clients in this repository have
two, their usual one of 1024 bytes and 64 bytes, or the usual one alone
when the user set it to 64 or less.

By default the attempts are: every channel in the order of `psm` with the
largest receive MTU, then every channel with the next one, and so on. A
client that cannot choose its receive MTU has one attempt per channel.

Before its first attempt a client decides two things, each on its own:

* **The receive MTU to start with**, by whether the server's sending would
  stall. When INFO has `s2c_sdu=N`, the client knows that its own
  controller, the one that carries the link, has no LE Data Length
  Extension, and it can choose its receive MTU, it SHOULD start with the
  largest of its receive MTUs that is at most N, and with N itself when it
  has none that small. The attempts with that receive MTU, on every
  channel, come before all others; the others follow, largest first.
* **The channel to start with**, by whether its own sending would stall.
  When the client's own stack is a stalling one, and INFO has `dle=0` and a
  `psm_mtu` with a small receive MTU in it, it SHOULD take the first
  channel whose `psm_mtu` is small before the others: for each receive MTU
  in turn, that channel comes first. The other channels keep their order.

`s2c_sdu` never takes an attempt away: a client that follows it still has
its other receive MTUs, the small one among them. A client that cannot
tell whether its controller has the extension acts as if it had.

What this covers: the first decision is open only to a client that knows
its controller and chooses its receive MTU, the second only to a client
whose stack stalls, towards a server that knows its controller and has a
channel with a small receive MTU. Every other pair, a server that says
nothing and a client that cannot ask its controller among them, makes its
attempts in the default order and pays one stall timeout for each attempt
that stalls.

The later attempts make up for a hint that leads into a stall, and for
nothing else. A hint that wrongly leads to small SDUs gives a session that
works and is many times slower with bulk data, with nothing to show it. So
a client that starts with a smaller receive MTU than its largest, or with
another channel than the first, because of a hint SHOULD say so to the
user, or in a log that is written by default.

A client SHOULD NOT remember from one link to the next which attempt
worked. A remembered attempt keeps being right after the reason for it
is gone (one stalled handshake, another adapter, another machine at the
same address), and a small receive MTU that is not needed is slow in
the way just described. Within one link none of this can happen, and a
client MAY start there with the attempt that worked.

A link can go down during the attempts. A client that then makes a new one
for the same request of its user SHOULD go on with the attempts it has not
made, or the same stall could take down every link in turn. The GATT stream
gets a link of its own if need be. The attempts are finite, and so are the
links. When the new INFO has another `psm`, the server has started anew, and
so does the client.

A server:

* SHOULD send `s2c_sdu` when its stack is a stalling one, and MUST NOT
  send it otherwise. N is the largest SDU that is known to pass.
* SHOULD send `dle=0` when it knows that its controller has no LE Data
  Length Extension, and MUST NOT send `dle=0` otherwise.
* SHOULD send `psm_mtu` when it knows the receive MTU of its channels.
* SHOULD, when it sends `dle=0` and can choose its receive MTUs, have a
  channel with a small one among its first four, above all when it does not
  serve the GATT stream: a client whose stack stalls has nothing else.

#### Pairs without a common transport

Not every client connects to every server, and the attempts above do not
change that:

* A client that has only the GATT stream (web, Windows, Android before
  10) and a server with `gatt=0` have no transport in common.
* A server with `gatt=0` whose only channel stalls towards the client,
  and a client on a controller without the extension that cannot choose
  its receive MTU (a phone, a Mac): every attempt stalls, and nothing is
  left.

A pair without a version in common is another matter, with a message of its
own ([Versions](#versions)).

A server that serves the GATT stream has neither gap, which is why it
SHOULD. A client that ends up without a transport MUST say so, in a way
that differs from a timeout and from a server that was not found: that
every channel stalled, or that none worked, and why the GATT stream is no way
out: the server has none, the client has none, or there is no version in
common for it. It SHOULD name the hint in INFO that explains
the stalls: `s2c_sdu`, or `dle=0` for a client whose own stack stalls.

#### Test vectors for the choice

The clients: N chooses its receive MTU and knows that its controller has
no extension; E chooses it and has the extension; U chooses it and cannot
ask its controller; S cannot choose it, and its stack stalls; P cannot
choose it, and its stack does not stall; B chooses it, has no extension,
and its stack stalls. The receive MTUs of those that choose are 1024 and
64, and all of them try four channels at most; a client with other receive
MTUs, or with more channels, has other attempts by the same rules. An
attempt is written PSM/receive MTU, or as the PSM alone for a client that
cannot choose.

| INFO | Clients | Attempts in order |
|---|---|---|
| `name=a;psm=128,129;chan=1` | N E U B | `128/1024 129/1024 128/64 129/64` |
| `name=a;psm=128,129;chan=1` | S P | `128 129` |
| `name=a;psm=192;chan=1;gatt=0;s2c_sdu=64` | N | `192/64 192/1024` |
| `name=a;psm=192;chan=1;gatt=0;s2c_sdu=64` | E U | `192/1024 192/64` |
| `name=a;psm=192;chan=1;gatt=0;s2c_sdu=64` | S P | `192` |
| `name=a;psm=192;chan=1;s2c_sdu=48` | N | `192/48 192/1024 192/64` |
| `name=a;psm=192;chan=1;s2c_sdu=48` | E U | `192/1024 192/64` |
| `name=a;psm=128,129;chan=1;s2c_sdu=64` | N | `128/64 129/64 128/1024 129/1024` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64;dle=0` | S | `129 128` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64;dle=0` | P | `128 129` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64;dle=0` | N E U | `128/1024 129/1024 128/64 129/64` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64` | S | `128 129` |
| `name=a;psm=128,129;chan=1;dle=0` | S | `128 129` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024;dle=0` | S | `128 129` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,x;dle=0` | S | `128 129` |
| `name=a;psm=128,129;chan=1;psm_mtu=64,1024;dle=0` | S | `128 129` |
| `name=a;psm=128,129;chan=1;psm_mtu=2048,1024;dle=0` | S | `128 129` |
| `name=a;psm=128,129,130;chan=1;psm_mtu=1024,64,48;dle=0` | S | `129 128 130` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64;dle=0;s2c_sdu=64` | B | `129/64 128/64 129/1024 128/1024` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64;dle=0;s2c_sdu=64` | N | `128/64 129/64 128/1024 129/1024` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64;dle=0;s2c_sdu=64` | S | `129 128` |
| `name=a;psm=192;chan=1;s2c_sdu=200` | N | `192/64 192/1024` |
| `name=a;psm=192;chan=1;s2c_sdu=200` | E U | `192/1024 192/64` |
| `name=a;psm=192;chan=1;s2c_sdu=2048` | N | `192/1024 192/64` |
| `name=a;psm=192;chan=1;s2c_sdu=small` | N | `192/1024 192/64` |
| `name=a;psm=192;chan=1;s2c_sdu=22` | N | `192/1024 192/64` |
| `name=a;psm=128,129;chan=1;psm_mtu=1024,64;dle=2` | S | `128 129` |
| `name=a;psm=128,129;chan=1,2` | P | `128 129` |
| `name=a;psm=128,129;chan=2` | P | none |
| `name=a;psm=128,129;chan=0` | P | none |
| `name=a;psm=128,129` | P | none |
| `name=a;psm=128;chan=1;psm=129` | P | `128` |
| `name=a;psm=128,129,130,131,132;chan=1` | P | `128 129 130 131` |
| `name=a;psm=128,129,130,131,132;chan=1;psm_mtu=1024,1024,1024,1024,64;dle=0` | S | `128 129 130 131` |

An N between two of the client's receive MTUs leads to the smaller one; an
N that is not below its largest changes nothing; an N below 23 is no value,
and neither is `small`. Of the two `psm` the first counts. The last two
lines are clients that stop after the first four channels, as they may:
the choice is made among the channels a client tries, so a small one
behind them is not found.

Platform notes. What was seen to stall is one combination: a sender on
Apple's CoreBluetooth and a receiver on Linux whose controller has
27-byte LE packets, with the Mac as the server and as the client. The
first large SDU never arrives, also with the stall timeout raised to 30
seconds; with SDUs of 64 bytes the session works, and bulk data in that
direction is slow (0.4 to 1 KB/s). Which of the two sides causes it is
not established. A macOS server therefore sends `s2c_sdu=64`, and a
macOS client starts with the first small channel of a server that says
`dle=0`. Senders on Linux were not seen to stall; the Android client
passed the handshake and its sessions on the first channel of such
servers. A Linux program without privileges cannot read the LE features
of its controller; it reads the supported commands instead (Read Local
Supported Commands), where a controller without the extension lacks the
LE data length commands.

### Lifetime

The session ends when either side closes the channel or the link goes
down; the server then ends sshd's session (EOF, SIGHUP). When sshd ends
first, the server sends what it still had to say before it closes the
channel, with a time limit for a client that takes no more data, and leaves
the close to the client for up to 2 seconds, as after a refusal. A client MAY
open several channels on one link, one session each.

The server does not disconnect a link that carries a channel, a session of
the GATT stream or a handshake of one. A link that carries none of these,
and on which the client has used the service, is the server's to disconnect,
but not while the client may still be making its attempts: the server MUST
leave it alone for thirty seconds after the client connected, last read INFO
or closed its last channel, whichever came last. After that it MAY disconnect
the link at any time, and a client MUST NOT rely on an idle link staying up:
it gives the opening of a channel less than thirty seconds. Three things end
the wait early:

* the end of a session of the GATT stream, one that was turned away or never
  got through its handshake included, since the client's attempts on channels
  are over then ([Session](#session), step 4);
* a server that runs short of links or memory: it MAY disconnect any link
  that carries no session, and refuse channels when they are opened;
* a server that stops.

A server goes on advertising while it can take another link, and MAY stop
while it cannot.

A client that reuses a link SHOULD read INFO before it opens its channel.
This makes the loss of the new channel unlikely, not impossible: a
channel opened at the moment the server disconnects the link is lost with
it. The client sees the link go down and MAY start over on a new link.

Disconnecting belongs to one link: once it is down, nothing of it touches
the client's next link, even from the same address.

Linux reports a peer's close or a lost link on an L2CAP socket as an
error (`ECONNRESET`, `ECONNABORTED`, `ETIMEDOUT`), not as end of file;
the errno names the HCI reason.

Platform notes: Linux clients open the channel through the kernel
(`AF_BLUETOOTH`, `BTPROTO_L2CAP`, `BT_SECURITY_LOW`), bluetoothd is not
involved; Android uses `BluetoothDevice.createInsecureL2capChannel` (API
29); iOS and macOS `CBPeripheral.openL2CAPChannel`. Web Bluetooth and
Windows have no L2CAP API and use the GATT stream.

## GATT stream: BleStream v1

BleStream carries one reliable, ordered, flow-controlled byte stream in each
direction over the RX and TX characteristics. Every ATT write to RX and
every notification on TX carries exactly one frame. A frame goes to the
device it is for and to no other: many GATT libraries notify every
subscriber unless told otherwise. A frame never exceeds
min(ATT_MTU − 3, 500) bytes. The 500 byte cap leaves room below the 512
byte attribute limit: BlueZ acting as GATT client was seen to drop larger
writes without response when EATT is enabled.

The client writes RX with write without response or with write request
(write with response); the server treats both alike. Either way a frame
fits in one ATT PDU: long writes (Prepare/Execute Write), which split a
value across PDUs, are not allowed, and a server MAY refuse them with an ATT
error.

BleStream relies on the link layer for reliable, ordered delivery and
assumes a single ATT bearer: the connection's unenhanced ATT bearer. With
several bearers (EATT), frames can overtake each other by any number of
positions, so v1 does not support EATT; both sides SHOULD have it off
(BlueZ: `Channels = 1` in the `[GATT]` section of `main.conf`, the default
since 5.67; on older BlueZ the server package keeps EATT off by turning off
the kernel's ECRED mode; phones open EATT only on encrypted links, and
blessh links are not encrypted).

### Frames

```
offset 0   u8      type
offset 1   u16 LE  sequence number
offset 3   ...     payload
```

Each direction numbers its frames 0, 1, 2, … (wrapping at 65536); every
frame type consumes a number. The receiver processes frames strictly in
sequence order. As a tolerance, not a guarantee, a frame that arrives early
(up to 64 ahead) is held until the gap is filled; anything else, a second
frame with the number of a held one included, is a protocol error. A
receiver short of memory MAY hold fewer, or none, and take what it cannot
hold for a protocol error. Implementations log a warning on the first early
frame, since on a single bearer it does not happen.

| Type | Name | Payload |
|---|---|---|
| `0x01` | HELLO | `"BLTM"` (4 bytes), version u8 (= 1), flags u8 (= 0, all reserved), window u32 LE |
| `0x02` | DATA | stream bytes (may be empty) |
| `0x03` | CREDIT | u32 LE: additional DATA bytes the peer may send |
| `0x04` | CLOSE | reason u8, optional UTF-8 message |

HELLO flags are sent as 0 and receivers ignore unknown bits; receivers also
ignore bytes after the window field. Both are reserved for compatible
extensions ([How the protocol is extended](#how-the-protocol-is-extended)).

CLOSE reasons: 0 normal, 1 busy (another client holds the stream, or the
session limit is reached), 2 protocol error, 3 session unavailable (server
could not start sshd, or is shutting down), 4 timeout. A CLOSE without a
payload has reason 0; a receiver takes a reason it does not know, all of
which are reserved, for an error of the peer. A CLOSE is one frame, so its
message is cut, between characters, to what fits.

Protocol errors, answered with CLOSE reason 2, besides those named elsewhere
(numbers out of order, a second HELLO, another version, more DATA than
granted): a frame shorter than its
header, a frame of an unknown type, a HELLO that is shorter than its
fixed part or has another magic, and a CREDIT whose payload is not 4
bytes long. Before the peer's HELLO only a HELLO with sequence number 0
can be such an error; everything else is ignored then
([Session](#session), step 2).

### Session

1. The client reads INFO and stays away while it has `busy=1`: the GATT
   stream carries one session at a time. When it read INFO before it tried
   the channels, which can take many seconds, it SHOULD read it again right
   before it subscribes; one that cannot acts on the value it has. It
   subscribes to TX notifications and sends HELLO on RX (sequence 0). The
   server sends its HELLO on TX once both characteristics are in use. Both
   HELLOs may cross; neither side sends DATA before it has received the
   peer's HELLO. The client's HELLO has the version it chose
   ([Versions](#versions)), 1 today, and the client does not wait for the
   server's before it sends it. A server that speaks more than one version
   waits for the client's HELLO and answers in its version.
2. Until the peer's HELLO has arrived, a side accepts only a HELLO or a
   CLOSE (e.g. busy) with sequence number 0 and silently ignores every
   other packet: on a reused connection, frames of the previous session (a
   late CLOSE, a CREDIT in flight) can still arrive. A second HELLO, a
   version that the side does not speak and, for the client, another version
   than that of its own HELLO end the session with CLOSE reason 2.
3. After the handshake the server starts the SSH session; the stream then
   carries raw SSH protocol bytes in both directions.
4. Either side ends the session with CLOSE. The server then drops the BLE
   connection if the link carries no channel ([Lifetime](#lifetime)); it
   leaves the client some seconds to disconnect first (blessh: 10), and the
   device [holds the stream](#when-a-device-holds-the-stream) until it is
   gone. In that time a client MAY start a new session on the same connection
   instead, with a new HELLO and sequence numbers that start at 0 again:
   this is the reused connection of step 2; servers before 0.4.0 can drop
   the connection under it. A BLE disconnect without CLOSE ends the session
   as well; the server never resumes a session on a new connection.
5. A device that subscribes while another one
   [holds the stream](#when-a-device-holds-the-stream) gets CLOSE 1,
   and the server drops its connection if the link carries no channel. Where
   the platform tells devices apart, what a device writes that does not hold
   the stream never touches the session of the one that does.

The server allows the handshake 10 s (default) after the client starts using
the characteristics, and a client SHOULD wait no longer for the server's
HELLO.

### When a device holds the stream

One device at a time holds the stream, and INFO MUST have `busy=1` for every
other device as long as it does. The holder itself does not read `busy=1`:
what holds the stream is the device, whichever of its programs uses it.

* It begins when nobody holds the stream and the device subscribes to TX or
  writes to RX, whichever comes first. A HELLO is not needed: a subscriber
  that has not sent one holds the stream, until the time for the handshake
  is over and the server has disconnected it.
* It ends when the device is gone, not when its session is over. The device
  is gone when its link is down, or when it has unsubscribed from TX and has
  no session: another device can then start without being touched by what
  this one does next. A server that is not told of the unsubscribing waits
  for the link. To unsubscribe during a session ends the session, like the
  loss of the link.
* After a session, and after a handshake that failed, the device holds the
  stream for the seconds it has to disconnect (step 4), and while the server
  disconnects it after that. In this time it may start its next session.
  The server MUST limit this time (blessh: 10 s, and the two or three that
  its disconnect takes). Where it leaves the link up, because the link
  carries a channel, the device stops holding the stream when the seconds
  are over.
* A device that is turned away because another one holds the stream does not
  hold it at any time, though it may be subscribed until the server has
  disconnected it. One that is turned away because of the session limit was
  the first to come: it holds the stream until it is gone.

A client that reads `busy=1` cannot tell a running session from these last
seconds of one. It stays away in both cases and SHOULD tell its user that
trying again later may work; the stream can be free a few seconds later. The
client in this repository ends at once with such a message and does not wait.

Servers before 0.4.0 stop sending `busy=1` when the session ends. A client
that starts then, while the last one is still subscribed, can fail to start
or lose its session, for the reasons that follow; trying again later works.

### Why a turned-away client must not subscribe

A second subscriber can end the first client's session, by mistake or on
purpose, before the server can turn it away: BlueZ closes another device's
notification socket when a subscribed device disconnects (5.82 to at least
5.87), and before 5.69 all devices share one write and one notification
socket, so that a second subscriber gets none of its own. Hence `busy`, also
after a session until the device is gone, and hence the fresh read of it.
Two programs on one device share one link, and `busy` does not tell them of
each other. The L2CAP channel has none of this: every channel is its own
socket.

### Flow control

Each side announces in HELLO how many DATA payload bytes it can buffer
(`window`). The sender keeps a credit counter: it starts at the peer's window,
each DATA frame subtracts its payload length, and each CREDIT frame adds its
value. DATA is only sent while the counter is positive and never exceeds it.
A window of 0 is allowed: the peer then sends no DATA until a CREDIT
arrives. The counter can grow beyond 2^32 − 1 and MUST NOT wrap; it MAY stop
at a maximum.

The receiver returns credit as the application consumes data (written to sshd
or handed to the SSH library), batching CREDIT frames once at least a quarter
of its window has been consumed. A peer that sends more than it was granted is
closed with reason 2.

Control frames (HELLO, CREDIT, CLOSE) are not subject to credit.

Rationale: BlueZ queues notifications without limit and drops writes without
response if the daemon falls behind, and mobile stacks offer no backpressure
for notifications. With credits the receiver bounds every queue on the path;
the link layer is already reliable, so no retransmission is needed.

### Client rules

* Use write without response for RX and keep only the OS-permitted number of
  writes outstanding (Android: wait for `onCharacteristicWrite`; iOS: wait for
  `canSendWriteWithoutResponse`). Where writes without response can be lost
  silently (a lost frame ends the session), use write with response, one
  write at a time; uplink throughput is lower. A web page cannot tell, so it
  SHOULD use write with response, and it does one GATT operation at a time,
  the writes of CREDIT frames included: the browser may reject a second one.
* Frame size = min(negotiated ATT MTU − 3, 500) (Android: request MTU 517
  first; iOS and macOS: `maximumWriteValueLength(for: .withoutResponse)`,
  at most 500, for either write type). A client that cannot query the MTU
  (Web Bluetooth) uses the `mtu` key of INFO. The value is that of the
  read, and such a client cannot see the MTU exchange, so it reads INFO for
  this last, just before it starts the stream. Without the key, it starts
  at 20 and may raise the size to the longest TX notification received: one
  bearer has one MTU for both directions.
* Pass DATA bytes to the SSH layer unchanged; never decode text per packet.

### Test vectors

```
HELLO v1 window=0x4000, seq 0 : 01 00 00 42 4c 54 4d 01 00 00 40 00 00
DATA "ab", seq 0x0102         : 02 02 01 61 62
CREDIT 0x01020304, seq 7      : 03 07 00 04 03 02 01
CLOSE normal "ok", seq 9      : 04 09 00 00 6f 6b
HELLO v1 window=0x4000, seq 0, with flag bit 7 set and two more bytes; read as the first
                              : 01 00 00 42 4c 54 4d 01 80 00 40 00 00 aa bb
CLOSE without payload, seq 3  : 04 03 00
```

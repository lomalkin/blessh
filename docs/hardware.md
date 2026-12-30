# Verified hardware

The machines blessh has been run on, with the release each was last
checked with and what to know about it. The checks are those of
[testing.md](testing.md): sessions, transfers both ways, upgrades. A
machine that is not here has not been tried; that is all it means.

## Servers and Linux clients

Every Linux machine below was checked as a server and as a client.

| Device | System | BlueZ | Last checked | Notes |
|---|---|---|---|---|
| Raspberry Pi 3 Model B+ | Raspberry Pi OS (Debian 13), 64-bit | 5.82 | 0.4.0 | The controller can stop answering after hours of heavy use |
| Raspberry Pi Zero 2 W | Raspberry Pi OS (Debian 12), 64-bit | 5.66 | 0.4.0 | Slow link; the controller can stop answering under load |
| Raspberry Pi Zero 2 W | Raspberry Pi OS (Debian 13), 64-bit | 5.82 | 0.4.0 | Slow link |
| Raspberry Pi 5 | Raspberry Pi OS (Debian 13), 64-bit | 5.82 | 0.4.0 | As a server; as a client its link setup often fails |
| ThinkPad X250 | Ubuntu 26.04 | 5.85 | 0.4.0 | One client device at a time |
| PC with Intel Wireless-AC 9460/9560 Bluetooth | Ubuntu 24.04 | 5.72 | 0.3.1 | One client device at a time |
| arm64 board with a MediaTek MT7921 | Debian 13 | 5.82 | 0.3.1 | One client device at a time |
| MacBook Pro, Apple silicon | macOS 15.7 | | 0.4.0 | Server and client |
| MacBook Pro, Apple silicon | macOS 27.2 | | 0.3.4 | Client, also against 0.4.0 servers; the server was installed and upgraded |

## Phones

| Device | System | App | Last checked | Notes |
|---|---|---|---|---|
| Google Pixel 2 XL | Android 11 | ConnectBot blessh r4, r5 | 0.4.0 servers | Some connects take 10 s longer |
| Google Pixel 8 Pro | GrapheneOS (Android 17) | an early build of the app | 2026-10 | |
| Huawei P9 | Android 8 | an early build of the app | 2026-10 | |
| iPhone 16e | iOS 27.2 | no blessh client; a general BLE app | 0.3.1 servers | [linux.md](linux.md#iphone-and-ipad-clients) |

## What to know about the devices

* **Speed.** Between machines whose controllers have the LE Data Length
  Extension (the laptop, the PC, the Macs, the Pi 3 B+ and the Pi 5): 9 to
  25 KB/s each way. With a Raspberry Pi Zero 2 W, which has not: 1 to 2
  KB/s to another Linux machine (200 KB in 90 to 140 s), and logins take 3
  to 11 s instead of 3 to 4. A phone gets 15 to 18 KB/s from a Pi Zero 2
  W and 38 to 72 from the others.
* **Raspberry Pi 3 B+ and Zero 2 W: the controller can stop answering.**
  After hours of heavy use, or in the middle of a session under load, the
  controller reports "hardware error 0x00" or stops completing packets
  (`command tx timeout` in the kernel log). A reboot brings it
  back. After a hardware error the kernel can also take the adapter down:
  `blessh server status` then shows it as off, and `bluetoothctl power
  on` does not bring it back. A controller that is silent with its
  adapter still on shows in status as well
  ([linux.md](linux.md#a-controller-that-does-not-answer)).
* **Raspberry Pi Zero 2 W.** Downloads of 100 KB and more from one Pi
  Zero 2 W to another stall part of the time; uploads and interactive
  sessions work. It sits below blessh: the sending board's controller stops
  completing packets. What a Mac sends to such a board arrives whole, but
  slowly, at 0.4 to 1 KB/s
  ([protocol.md](protocol.md#test-vectors-for-the-choice), platform
  notes). Raspberry Pi OS on Debian 12 needs nothing set by hand: the
  package turns off what makes BlueZ 5.66 ask phones to pair
  ([linux.md](linux.md#bookworm-bluez-566-eatt-and-pairing-requests)).
* **Raspberry Pi 5.** As a server it passed every run. As a client its
  link setup failed in a quarter to nearly all of the sessions, where
  other clients reached the same servers without a miss.
* **Intel Wireless 7265, Bluetooth part** (USB id `8087:0a2a`, in laptops
  and small PCs of about 2015): the controller can stop taking data while
  everything still shows it as working. The adapter is on, `blessh server
  status` has no complaint, other machines see the server, but every
  connection to and from the machine times out. On the two machines tried
  it happened within the first few sessions started from them. Switching
  the adapter off and on (`bluetoothctl power off`, then `power on`) helps
  until the next time. It comes with the controller's firmware: with the
  file of today's `linux-firmware` it happened on both machines, with that
  of 2015 on neither in short tests. Another adapter is the safe way out.
* **Controllers with extended advertising** (the laptop, the PC and the
  MediaTek board; an adapter that reports a `MaxAdvLen` above 31): the
  server takes one client device at a time, since the kernel does not
  advertise again while a client is connected; other devices do not find
  it until then. Several sessions from one device work. The Raspberry Pi
  controllers take a second device.
* **Desktop systems with WirePlumber** publish BLE MIDI, which makes
  BlueZ clients try to pair ([client.md](client.md#linux)).
* **Google Pixel 2 XL, Android 11.** In a third to all of the connects,
  depending on the day, Android drops the app's first request; the app
  tries again after 10 s and connects.
* **macOS.** A Mac that sleeps does not serve; a session open from
  another machine stands still while it sleeps and goes on when it wakes
  ([macos-server.md](macos-server.md)).

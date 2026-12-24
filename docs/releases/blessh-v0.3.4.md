The Linux server gets a variable for each setting, and its status says
more about the Bluetooth adapter under it.

* Linux server settings: `/etc/default/blessh` has a variable for each
  common setting, `BLESSH_NAME`, `BLESSH_ADAPTER`, `BLESSH_MAX_SESSIONS`,
  `BLESSH_L2CAP` and `BLESSH_DISCOVERABLE`. `BLESSH_ARGS` works as before
  and wins where both are set, so a file from 0.3.3 or earlier needs no
  change. A server started with a setting that is not valid stops and
  names it.
* Upgrades no longer ask about `/etc/default/blessh`. The package creates
  the file at the first installation and leaves it alone from then on;
  `/usr/share/blessh/default` has the variables of the installed version.
  An upgrade from 0.3.3 keeps your file as it is.
* `blessh server status` on Linux shows the settings that apply and where
  each comes from, and says when a variable is not valid, when a name in
  the file is not a setting, and when the file changed after the server
  started. It names the adapter the server uses, with its address.
* `blessh server status` on Linux asks the adapter's controller for its
  version: `Controller  answers, Bluetooth 5.0`, or `does not answer` for
  a controller that went silent while the kernel and BlueZ still show the
  adapter as on (seen on Raspberry Pi boards under load). Status then ends
  with 3, as it does when the server is not running, so a script can act
  on it. The check uses the probe tyetladd proposed.
* `BLESSH_UNBLOCK_BLUETOOTH_ON_START=yes` lifts an rfkill block of
  Bluetooth each time the server starts. It is off by default, and meant
  for a machine where BLE is the way in: Raspberry Pi OS can leave
  Bluetooth blocked after a kernel upgrade, and status now notes a system
  that starts with its radios blocked. Reported by aluminique.
* Linux client: when the Bluetooth adapter is off, blessh says why (blocked
  by rfkill, or switched off) and what switches it on; an adapter that
  does not exist is named, with those the machine has. `BLESSH_ADAPTER`
  chooses the adapter for the list, for `blessh scan` and for the
  connection alike.
* `blessh server status` on Linux reads the login policy with OpenSSH
  10.6 as well, which prints sshd's settings with capital letters; it
  would have shown "passwords no" there whatever the setting.
* Homebrew: the text shown after installation is up to date.
* Documentation: "How it works" in the README, with a diagram; known
  limits of the client in `docs/client.md`; `docs/hardware.md` is a short
  list of the machines blessh was checked on; `CONTRIBUTING.md` and a form
  for problem reports.

The protocol, the transports and the macOS program did not change: 0.3.3
clients and servers work with 0.3.4 in both directions.

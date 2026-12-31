# Development

Building, testing and releasing blessh. Repository conventions:
[AGENTS.md](AGENTS.md); test tiers and the hardware procedure:
[testing.md](testing.md).

## Layout

```
crates/blessh-core     protocol code without I/O, shared by every platform
crates/blessh-ble      Bluetooth layer: BlueZ (Linux) and CoreBluetooth (macOS)
crates/blessh-server   the server as a library
crates/blessh-client   the one program, blessh: client, and the commands of blesshctl
packaging/linux        Debian package: systemd units, sshd_config, maintainer scripts,
                       the installer script
packaging/macos        Info.plist, the sshd launchd job, tarball and signing
packaging/homebrew     the formula template for the tap
tests/                 end-to-end tests, fuzzing, package tests
ci/local/              the CI release build in docker, without GitHub
```

Details of each component: [architecture.md](architecture.md).

## Checks

```
cargo fmt --check && cargo clippy --all-targets -- -D warnings
tests/old-words.py                      # no command by its name from before 0.5.0
cargo test                              # protocol, relay, client and server unit tests
cargo build && tests/e2e-loopback.sh    # ssh ↔ simulated BLE ↔ sshd -i, no radio needed
tests/e2e-vhci.sh                       # both transports over BlueZ with btvirt (root; testing.md)
tests/docker/build-deb.sh               # the Debian package, in a Debian container, into dist/
tests/docker/test-package.sh            # install, configuration checks and purge in a clean Debian
tests/e2e-cycles.sh <server>            # many short sessions against a server nearby
tests/release-scripts.sh                # the scripts of the release job, with stand-ins (Linux)
tests/doc-links.py                      # links between the documents, and to them from the program
```

`blessh-loopback` runs both ends of the GATT stream over a simulated link
(small MTU, packet reordering) and is what the loopback test uses.

## macOS builds

The workspace builds on macOS as well, with the CoreBluetooth client and
server.

```
packaging/macos/build-tarball.sh                                    # universal program into dist/
BLESSH_TARGETS=aarch64-apple-darwin packaging/macos/build-tarball.sh # one architecture, quicker
packaging/homebrew/render.sh blessh dist/blessh-<version>-macos.tar.gz [url]   # the formula
```

The universal build needs both Rust targets (`rustup target add
aarch64-apple-darwin x86_64-apple-darwin`). With `BLESSH_SIGN_IDENTITY`
set to a code signing identity in the keychain, the program is signed with
it (`packaging/macos/sign.sh`), so that macOS keeps the Bluetooth
permission across builds; otherwise it is signed ad hoc. To try a formula
before release, put the rendered file with a `file://` URL into a local
tap (`brew tap-new --no-git <user>/local`) and install from there.

## Releases

| Branch or tag | What it is |
|---|---|
| `main` | the last release; it moves to the tag of the next one |
| `dev` | where changes are merged; may describe what is not released yet |
| `release/X.Y.Z` | made from `dev` for the tests before a release; only corrections go in |
| `blessh-vX.Y.Z-rc.N` | release candidate N, a pre-release on GitHub |
| `blessh-vX.Y.Z` | the release, on the commit of the candidate that passed the tests |

Set `version` in the workspace `Cargo.toml` to X.Y.Z, commit, then tag a
candidate, and when it has passed the tests, the same commit once more:

```
git tag blessh-vX.Y.Z-rc.1 && git push origin blessh-vX.Y.Z-rc.1
git tag blessh-vX.Y.Z blessh-vX.Y.Z-rc.1 && git push origin blessh-vX.Y.Z
```

For either tag CI (`.github/workflows/blessh.yml`) builds the Debian
packages and the macOS tarball and publishes a GitHub release with them,
the installer script `install.sh` for exactly this version, `SHA256SUMS`
(`ci/release-files.sh`) and the notes: `docs/releases/blessh-vX.Y.Z.md` if
present and the commit subjects since the last release
(`ci/release-notes.sh`).

* A release also puts its formula into the Homebrew tap, and becomes what
  `releases/latest` leads to. `https://blessh.org/install.sh`, the address
  in the README, runs `install.sh` from there, so every release must carry
  it. A release tag on a commit without a candidate is refused.
* A candidate is a pre-release: neither `releases/latest` nor the tap
  offers it. To install it: its own `install.sh`; on a Mac its `blessh.rb`,
  in a local tap (above).

| Build | Version |
|---|---|
| of a branch or pull request | `X.Y.Z~ciN` |
| candidate | `X.Y.Z~rcN` |
| release | `X.Y.Z` |

They sort in this order. GitHub allows no `~` in the names of files, so
those of a candidate have a dot there (`blessh_X.Y.Z.rcN-1_arm64.deb`).
`blessh --version` prints the version and the commit, `blessh X.Y.Z~ciN
(c7b971c)`: package builds pass the version to the compiler as
`BLESSH_VERSION` (`ci/deb-version.sh`), CI passes the commit as
`BLESSH_COMMIT`. A plain `cargo build` prints the workspace version and the
commit of the work tree.

Repository secrets used by the release:

| Secret | Use |
|---|---|
| `HOMEBREW_TAP_DEPLOY_KEY` | deploy key with write access to the tap `lomalkin/homebrew-tap`; the release commits the rendered formula there |
| `BLESSH_SIGN_P12`, `BLESSH_SIGN_P12_PASSWORD` | base64 of a PKCS#12 file with one code signing identity, and its password; the macOS program is signed with it |

Without them the release still happens: the formula is not published and
the program is signed ad hoc.

The signing identity can be self-signed: macOS keys the Bluetooth
permission to the program's identifier and certificate, not to a trusted
chain, so the same certificate in every release keeps the permission
across upgrades. Make one with the system's openssl (LibreSSL; OpenSSL 3
writes PKCS#12 files that `security import` rejects):

```
umask 077; d=$(mktemp -d); cd "$d"
printf '[req]\ndistinguished_name=dn\nx509_extensions=ext\nprompt=no\n[dn]\nCN=blessh signing\n[ext]\nbasicConstraints=critical,CA:false\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=critical,codeSigning\nsubjectKeyIdentifier=hash\n' > cert.cnf
/usr/bin/openssl req -x509 -newkey rsa:3072 -sha256 -days 3650 -nodes -config cert.cnf -keyout key.pem -out cert.pem
export pw=$(/usr/bin/openssl rand -base64 24)
/usr/bin/openssl pkcs12 -export -inkey key.pem -in cert.pem -name "blessh signing" -passout env:pw -out blessh-signing.p12
base64 -i blessh-signing.p12 | gh secret set BLESSH_SIGN_P12 -R lomalkin/blessh
printf '%s' "$pw" | gh secret set BLESSH_SIGN_P12_PASSWORD -R lomalkin/blessh
```

Keep `blessh-signing.p12` and its password in a password manager (a new
certificate makes every Mac ask for the Bluetooth permission once more),
then remove the directory.

Without CI, `ci/local/build.sh blessh-vX.Y.Z` runs the same checks and
builds the same Debian packages and `install.sh` in docker on any x86_64
Linux host, and writes the release notes next to them; publish with `gh
release create blessh-vX.Y.Z <out>/*.deb <out>/install.sh
<out>/SHA256SUMS --title "blessh X.Y.Z" --notes-file <out>/notes.md`,
a candidate with `--prerelease`.

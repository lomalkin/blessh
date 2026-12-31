#!/usr/bin/env python3
"""Finds commands of blessh as they were called before 0.5.0 (`blessh scan`,
`blessh server status`) in the files of a repository: after `blessh` comes a
server, and the commands are those of `blesshctl`. Prints each place and ends
with 1 if there is one.

Usage: old-words.py [directory]        default: this repository
"""

import os
import re
import subprocess
import sys

# A command can go on in the next line, in a comment after its mark; a path
# to the program can be in quotes.
GAP = r"""['"]?\s+(?:(?://[/!]?|\#|\*)\s+)?"""
SERVER = r"(?:run|session|enable|disable|status|help|--help|<command>|\.\.\.)"
OLD = [
    rf"(?<![\w.-])blessh{GAP}(?:scan|proxy|help|enable|disable|status)\b",
    rf"(?<![\w.-])blessh{GAP}server{GAP}{SERVER}(?!\w)",
    # As a list of arguments, in Rust and Ruby.
    rf'"server",\s*"{SERVER}"',
]

# Where old words are right: the file or directory, the text ("" for all of
# it), and why.
EXCEPTIONS = [
    ("docs/releases/", "", "the notes of a version have the commands of its time"),
    ("docs/client.md", "`blessh scan` connects to one called", "a server of that name"),
    ("crates/blessh-client/tests/command_line.rs", "", "servers with such names"),
    ("tests/old-words.py", "", "this list"),
]

FOUND = [
    "blessh scan --format json",
    "ProxyCommand blessh proxy my-pi",
    "`blessh server status`",
    "what `blessh\nserver status` prints",
    "//! runs `blessh server\n//! run`",
    '"$BIN/blessh" server run $ARGS',
    'run [opt_bin/"blessh", "server", "run"]',
    "blessh server enable|disable|status",
    "blessh server --help",
]
NOT_FOUND = [
    "blesshctl scan",
    "blessh --ctl run",
    "the blessh server runs",
    "a blessh server; status says",
    "blessh-server.service",
    "`blessh` scans for up to 15 seconds",
    "blessh alice@server status",
]


def places(text):
    """The lines and the texts of the old words in a file."""
    for old in OLD:
        for m in re.finditer(old, text):
            yield text.count("\n", 0, m.start()) + 1, m.start(), m.group()


def excepted(path, text, at):
    for where, words, _ in EXCEPTIONS:
        if path == where or (where.endswith("/") and path.startswith(where)):
            i = text.find(words)
            if not words or i <= at < i + len(words):
                return True
    return False


for sample in FOUND:
    assert list(places(sample)), f"not found: {sample!r}"
for sample in NOT_FOUND:
    assert not list(places(sample)), f"found: {sample!r}"

os.chdir(sys.argv[1] if len(sys.argv) > 1 else os.path.dirname(__file__) + "/..")
# Also files that are not committed yet; also as root in a container, where
# the files are another user's.
files = subprocess.run(
    ["git", "-c", "safe.directory=*", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    capture_output=True, text=True, check=True,
).stdout.split("\0")
count = 0
for path in sorted(set(filter(os.path.isfile, files))):
    with open(path, "rb") as f:
        data = f.read()
    if b"\0" in data:
        continue
    text = data.decode(errors="replace")
    for line, at, words in places(text):
        if not excepted(path, text, at):
            print(f"{path}:{line}: {' '.join(words.split())}")
            count += 1
print(f"{count} commands by their old names" if count else "no command by its old name")
sys.exit(count > 0)

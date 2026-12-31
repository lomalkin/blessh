**`blessh` connects, `blesshctl` manages**

Commands and servers shared one place on the command line, so a server
called `scan` or `server` could be taken for a command. Now a server,
`user@server`, or nothing for the list comes after `blessh`, and the
commands have moved to `blesshctl`, which the packages install beside it.
The old forms are gone: `blessh scan` looks for a server called `scan`.

| Before | Now |
|---|---|
| `blessh server enable`, `disable`, `status` | `blesshctl enable`, `disable`, `status` |
| `blessh scan` | `blesshctl scan` |
| `blessh proxy my-pi` | `blesshctl proxy my-pi` |
| `blessh server run` | `blesshctl run` |
| `blessh help` | `blessh --help`, `blesshctl --help` |

What to do after the upgrade:

| If you have | then |
|---|---|
| `ProxyCommand blessh proxy my-pi` in `~/.ssh/config` | write `ProxyCommand blesshctl proxy my-pi`. Until then `ssh my-pi` ends with `no blessh server named "proxy" found`. Should ssh ask about a key for `blessh-proxy`, say no: somebody nearby has a server of that name |
| scripts with `blessh scan` or `blessh server …` | change the command; options, output and exit status are the same. The old form looks for a server of that name for about 15 seconds and fails; with an option, as in `blessh scan --timeout 5`, ssh ends it with `unknown option` and its own help |
| `blessh proxy` without a server | name the server; it used to connect to the first one it heard |
| a Linux machine with the server on | nothing. The comments in an `/etc/default/blessh` from before still name the old commands; the settings are the same |
| a Mac with the server on | nothing: the server restarts with the new version once no session is open, and brings its service file up to date |
| a reason to go back to an older version | on Linux install its package; on a Mac install it and, before you leave that session, run `nohup brew services restart blessh >/dev/null 2>&1 &`. Without it the server does not start at the next login |

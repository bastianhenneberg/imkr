# Install and update

Linux on x86_64 or aarch64 and macOS on Apple silicon, no toolchain needed:

```bash
curl -fsSL https://raw.githubusercontent.com/bastianhenneberg/imkr/main/install.sh | sh
```

That puts the latest release into `~/.local/bin`. `PREFIX` picks another root and
`IMKR_VERSION` another tag: `curl -fsSL … | IMKR_VERSION=v0.1.0 PREFIX=/usr/local sh`.

With a Rust toolchain, from crates.io or straight from the repository:

```bash
cargo install imkr --locked   # once imkr is on crates.io
cargo install --git https://github.com/bastianhenneberg/imkr --locked
```

## The Wabe

imkr tells the machine's Wabe which pane an agent runs in and for whom (see
[AI Brain](ai-brain.md#the-wabe-which-pane-for-whom)). It needs Wabe 0.8.0 or later, which
speaks protocol 2. imkr runs without one; its agents are then just not reported.

The installer, `imkr upgrade` and `imkr hosts sync` say in one line how the Wabe stands, and
`imkr wabe` says it at any time:

```text
wabe: 0.8.0 (~/.local/bin/wabe), new enough for imkr
wabe: 0.7.4 (~/.local/bin/wabe) is older than the 0.8.0 imkr needs; imkr's agents are not reported to it until the Wabe is upgraded
wabe: none here; imkr runs without it, its agents are not reported until a Wabe 0.8.0 or later is set up
```

The Wabe is the `wabe` on the PATH, else `~/.local/bin/wabe`, asked with `wabe --version`;
nothing else of it is touched. imkr installs and upgrades no Wabe yet: that takes the Wabe's own
install path (a backup of its database, its service, a way back), which is still to come. On
macOS the Wabe does not run yet, and the line says so. `imkr wabe` exits 1 when imkr's agents do
not reach a Wabe, for scripts.

## macOS

imkr runs on macOS (Apple silicon) like on Linux: sessions, panes, agents and their states,
other machines, `imkr update` and `imkr upgrade`. What a pane runs and where is read through
libproc instead of `/proc`; the code that knows the difference lives in `src/platform/`.

What differs:

| | |
|---|---|
| Release binaries | Apple silicon only (`aarch64-apple-darwin`); Intel Macs build from source |
| `revive_at_boot` | systemd only: on macOS nothing starts the sessions at boot, and `imkr boot` says so |
| The Wabe | does not run on macOS yet: imkr works without it, its agents are not reported |
| `imkr screen` | Hyprland only, see [Computer use](computer-use.md#other-systems) |
| Desktop notifications | sent through `notify-send`, which macOS does not have: none appear. The bell, the red tab and the inbox work |
| Pasting an image | read with `wl-paste` or `xclip`, so not from the macOS clipboard. Copying text works through the terminal (OSC 52) |
| Moving a pane's process to another session | the process is watched through a kqueue instead of a pidfd. A signal checks first that it has not exited; only if it exits, is reaped and its pid is reused in that very moment could it reach another process |

## Tab completion

Tab completes imkr's commands and options, and the names that exist right now: sessions, other
machines, hives, templates, accounts, plugins, layouts, contacts, and agent addresses for `msg`.
One line in the shell's rc file:

```bash
eval "$(imkr completions zsh)"    # ~/.zshrc, after oh-my-zsh or compinit
eval "$(imkr completions bash)"   # ~/.bashrc
```

The names are asked for when Tab is pressed (`imkr complete sessions` and so on), so a session
started a second ago is there.

## Updates

A new version does not need a restart:

```bash
imkr upgrade                                     # the whole thing, in one
cargo install --path . --locked && imkr update   # from a checkout
```

`imkr upgrade` asks for the newest release, stops right there if it is the one already
running, and otherwise downloads the archive for this machine, checks its sha256, and
replaces the binary it was started from — by renaming inside the same directory, so nobody
ever sees a half-written file. It then moves a running session over, the same way `imkr
update` does. The installer is still a way to update (it overwrites the binary it finds),
but it writes to `~/.local/bin`, which shadows a cargo install rather than replacing it.

`imkr update` tells the running server to become the new binary. It execs it in the same
process, which keeps every pane's pty, the socket and the attached clients' connections open, and
hands over layout, names and screens (history included) in a file. Shells and agents keep
running, the attached clients just redraw. Only the server is updated: a client started before
restarts itself as the new binary within a few seconds, at the same place, the session on another
machine included (clients from before 0.7 keep their old code until they attach again).

## Build

```bash
cargo build --release
cargo install --path . --locked   # put this checkout on PATH as `imkr`
cargo clippy --all-targets -- -D warnings
cargo test
```

A tag `vX.Y.Z` matching the version in `Cargo.toml` builds the release binaries and attaches
them to its GitHub release, which is where `install.sh` downloads from.
A job GitHub cancels for want of a runner is rerun by the workflow `rerun unacquired`, up to a third attempt.

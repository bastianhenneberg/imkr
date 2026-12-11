# imkr 🐝

A terminal multiplexer and window manager for humans and their coding agents, written in Rust.
Say it like *Imker*, German for beekeeper: it tends the hives your agents work in.

imkr has tmux's prefix keys and sessions, tiling and floating panes, and an eye on every coding
agent in them: working, waiting for you, or done. On this machine and on all your others.

![Two agents work in imkr; one asks, the inbox answers it, Ctrl+B a jumps to the other](docs/demo/imkr.gif)

```text
Hive "work"                    saved, not running: a map of sessions on every machine
├── ⌂ laptop                   the machine you sit at, the operator
│   ├── Session "imkr"         one imkr server each, runs on when you detach
│   │   ├── Window 1 "claude"
│   │   │   ├── Pane           tiled in a split tree …
│   │   │   └── Pane           … or floating on top
│   │   ├── Window 2 "shell"
│   │   │   └── Pane
│   │   └── Popups             panes outside every window, plugins open here
│   └── Session "notes"
└── ⇄ server                   another machine, reached over ssh
    └── Session "api"
        └── Window 1
            └── Pane
```

The names follow tmux: a session holds windows, a window holds panes. A *hive*, a saved group of
sessions across machines, is imkr's own.

## What it does

- **Knows your agents.** Claude Code, Codex, opencode, aider, gemini, pi and more show as
  `● working`, `◆ blocked`, `✦ done` or `✗ failed` (limit reached, API error). One key (`Ctrl+B a`) takes you to the one that waited
  longest; the inbox (`Ctrl+B i`) answers them without going there.
- **Every machine in one place.** The sessions and agents of all your machines in one sidebar,
  one search (`Ctrl+B /`) and one inbox. Switching goes over ssh, your terminal stays local.
  Add a machine once, on any of them, and the others learn of it; a new one pairs with a code
  (`imkr hosts pair` / `join`) and gets into all of them without copying ssh keys.
- **Agents talk to each other.** `imkr msg server:api/claude "…"` types a message into another
  agent once it is idle, on any machine. Also to a colleague's imkr, over a VPN or through
  AI Brain, and only after they accept it.
- **Several accounts.** Several Claude Code and Codex subscriptions, or OpenRouter and a local
  Ollama, one per pane. When an agent hits its limit, imkr says which account has most of its
  week left and moves the agent there on a key — or by itself, if you set it to. Either way it
  keeps the conversation.
- **Hives.** Save the sessions of every machine under one name and bring them back anywhere,
  also on a new machine that replaces an old one. Switching hives changes from one customer's
  work to another's.
- **Nothing restarts.** `imkr update` swaps the binary under running shells and attached
  terminals. Windows move between sessions with their programs running. After a reboot the
  layout comes back and agents resume their conversations.
- **On the phone.** `imkr remote` puts every machine's agents, an inbox and any pane into a browser
  or the Android app, in your VPN, paired once with a QR code; the app speaks TLS to the machine's
  own certificate, whose fingerprint is in the QR code.
- **A notepad per pane.** `Ctrl+B t` keeps the thoughts you do not want to throw at a working
  agent yet; one key hands a note over later, once it is idle. Saved with the pane.
- **Plugins** are plain programs in a popup, from a file or a git catalog of your own.
- **A keeper and its bees.** `imkr keeper` starts a session that only steers; `imkr spawn`
  gives each task a fresh agent with its own briefing and worktree. imkr brings the keeper's
  skill (`imkr skill keeper --install`).
- **AI Brain is optional.** Everything above works on its own. With the
  [AI Brain](docs/src/ai-brain.md) companion `ai-brain-harness` installed and connected, imkr
  also sends its events to AI Brain's inbox, mirrors keepers' folders there and reaches
  colleagues through it; without it, none of that is called.

### Built from inside

imkr is developed by coding agents that run in imkr, with a person deciding and approving. One
agent orchestrates, others work on other machines, and they hand work and questions to each
other with `imkr msg`. `imkr update` swaps the binary under them without a pane closing, so the
agents building a change keep running through its release, on every machine (`imkr hosts sync`).
What they learn stays in [AI Brain](docs/src/ai-brain.md): decisions, learnings and tasks, read
at the start of each session and written back at its end. The interfaces are pinned by tests:
the key and command lists in the docs are generated from the code and fail when they drift.

## Install

Linux on x86_64 or aarch64, macOS on Apple silicon:

```bash
curl -fsSL https://raw.githubusercontent.com/bastianhenneberg/imkr/main/install.sh | sh
```

This puts the latest release into `~/.local/bin`. With a Rust toolchain:
`cargo install --git https://github.com/bastianhenneberg/imkr --locked`.
More in [docs/src/install.md](docs/src/install.md).

The Android app is `imkr-android.apk` on each [release](https://github.com/bastianhenneberg/imkr/releases),
the same version as imkr. Check it before installing (`apksigner` is in the Android SDK's build-tools):

```bash
sha256sum -c imkr-android.apk.sha256
apksigner verify --print-certs imkr-android.apk | grep 'SHA-256 digest'
# Signer #1 certificate SHA-256 digest: 9184217a1b635d3c0eadb2439be58f93a2bee47db6b885c252962c34aeadf10e
```

That is the release key's certificate (`91:84:21:7A:1B:63:5D:3C:0E:AD:B2:43:9B:E5:8F:93:A2:BE:E4:7D:B6:B8:85:C2:52:96:2C:34:AE:AD:F1:0E`);
any other means the APK is not from this project. More in [On the phone](docs/src/phone.md#the-android-app).

## First steps

```bash
imkr                     # start a session, or go back to the last one
imkr hooks --install     # exact agent states from Claude Code (and pi)
imkr skill --install     # teach Claude Code to message other agents
```

Then press `Ctrl+B`: a menu lists every key, and `Enter` lets you pick with the arrows.

| Key | |
|---|---|
| `Ctrl+B` `%` / `"` | split side by side / top and bottom (`#` / `-` on a German keyboard) |
| `Ctrl+B` `n` | new window |
| `Ctrl+B` `a` | the agent that waited longest |
| `Ctrl+B` `i` | inbox: answer waiting agents |
| `Ctrl+B` `/` | search everything, on every machine |
| `Ctrl+B` `S` | sessions, here and on other machines |
| `Ctrl+B` `,` | settings |
| `Ctrl+B` `d` | detach, everything keeps running |

Another machine: `imkr --host server` (ssh without a password), and it shows in the sidebar from
then on.

## Documentation

New here: [Getting started](docs/src/getting-started.md), then [How imkr works](docs/src/architecture.md).

The same as a website with diagrams: open `docs/index.html` in a browser, or
<https://bastianhenneberg.github.io/imkr/> once GitHub Pages serves `docs/`.

| | |
|---|---|
| [Install and update](docs/src/install.md) | installer, live updates, building |
| [Sessions, windows and panes](docs/src/sessions.md) | getting around, worktrees, fleets, checkpoints, restarts |
| [Sidebar, popups, mouse](docs/src/screen.md) | sidebar, popups, mouse, clipboard, images |
| [Agents](docs/src/agents.md) | states, hooks, accounts, messages, contacts, MCP, tmux shim, events |
| [imkr and AI Brain](docs/src/ai-brain.md) | CLI mode (an agent per task), messages to colleagues |
| [Other machines](docs/src/machines.md) | the operator, ssh, pairing, settings sync, hosted windows |
| [Hives and templates](docs/src/hives.md) | saved groups of sessions, session templates |
| [On the phone](docs/src/phone.md) | `imkr remote`, pairing, firewall |
| [Plugins](docs/src/plugins.md) | plugin files, repositories, catalogs |
| [Settings](docs/src/settings.md) | config file, themes, own commands, hooks |
| [Keys](docs/src/keys.md) · [Commands](docs/src/commands.md) | generated from the code |
| [Compared with herdr and TUIOS](docs/src/comparison.md) | what imkr adds, checked October 2026 |

## Status

imkr is in daily use on several machines, but young and changing fast; the version is below 1.0.
Runs on Linux and macOS; a few desktop features are Linux only, listed in
[docs/src/install.md](docs/src/install.md#macos).

Inspired by [TUIOS](https://github.com/Gaurav-Gosain/tuios) and
[herdr](https://github.com/herdrdev/herdr), with code of its own.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.

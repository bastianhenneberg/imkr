# imkr — notes for contributors and coding agents

imkr is a terminal multiplexer and window manager for coding agents, written in Rust.
Sessions → windows → panes, like tmux; floating panes, BSP tiling, agent status in a
sidebar, a server/client split over a Unix socket, and an optional phone view (`imkr remote`).

## Stack

- UI: `ratatui`. `crossterm` is a direct dependency only for its `serde` feature (input
  events travel from client to server over the socket). Its version must match the one
  ratatui uses — `cargo tree -d | grep crossterm` must stay empty.
- PTY: `portable-pty`.
- Terminal emulation: `alacritty_terminal`, behind `src/term.rs` (`term::Parser`).
  Answers to the program (cursor position, colours, size) are collected by `answers()` and
  written back through a `dup` of the PTY master.

## Architecture

- `imkr server` (started in the background by the first client, via `setsid`) owns the
  PTYs and the layout and renders. The client is thin: raw mode, forwards input events,
  writes the server's ANSI output to stdout. Wire format: `src/protocol.rs`
  (tag + length + payload, frames capped at 16 MiB).
- The server renders with `Viewport::Fixed` into a socket writer. **Never** call
  `terminal.clear()` or `terminal.resize()`: both query the server's (non-existent) TTY.
  On resize the terminal is rebuilt.
- Window logic (tiling tree, floats, focus) is pure geometry in `src/workspace.rs` and is
  tested there. In the UI, CLI and docs a workspace is called a **window**; internally
  (code, save files, protocol, CLI JSON) it stays `workspace` for compatibility.
- Locks: use `crate::locks::{Recover, RecoverRw}` (`lock_ok()`, `read_ok()`,
  `write_ok()`), never `lock().unwrap()` — a poisoned lock must not take the server down.
- Every `unsafe` block carries a `// SAFETY:` comment; clippy denies undocumented ones.
- Nothing secret on a command line: argv is readable by every account on the machine.
  Pass message text and webhook addresses on stdin.

## Tests that start the app or a PTY

Tests must never reach the real desktop:

- Every test config contains `notifications = "off"`.
- Put a fake `notify-send` first on the test `PATH`, point session/system D-Bus at
  non-existent test-local sockets, and drop inherited `DBUS_*`, `DISPLAY`,
  `WAYLAND_DISPLAY`, `XAUTHORITY`.
- Use a private `XDG_RUNTIME_DIR` and an own HOME/config/state/socket world.
- Check that the fake resolves before any app process starts.

## Commands

```bash
cargo run                       # start; Ctrl+B q quit menu, Ctrl+B d detach
cargo run -- kill-server        # stop the server
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo deny check
cargo shear
```

## Conventions

- Code, comments and docs in English.
- A change comes with a test that fails without it.
- Docs: `README.md` is the landing page (short: pitch, install, first steps, links).
  Sources live in `docs/src/` (Markdown); `python3 docs/build.py` builds the site
  `docs/*.html`. Describe new features in `docs/src/`, build, and commit both.
  `docs/src/keys.md` and `commands.md` are generated from `BINDINGS`/`USAGE`
  (a test fails on drift): `IMKR_WRITE_DOCS=1 cargo test docs_`.
- Demo GIF: `vhs docs/demo/demo.tape` (its own test world from `docs/demo/setup.sh`).
- License: MIT OR Apache-2.0.

## Android app: skills and gates

The Android app (`android/`, Kotlin + Jetpack Compose) is a thin view over the Rust core
in `mobile/core` (crate `imkr-mobile`, UniFFI). Load these skills before touching either:

- `android-app-setup` — project structure, traps, the gates below, R8 keep rules.
- `android-security` — token storage in the Keystore, backups, FLAG_SECURE, deep links.
- `rust-mobile-core` — what belongs in the core, the UniFFI boundary, building the core.

`android/build.sh` builds the core for Android, generates the bindings and runs every gate
of the app; a warning fails it, nothing is suppressed or baselined:

```bash
android/build.sh   # ktlintCheck detektMain detektTest lintRelease testDebugUnitTest
                   # assembleDebug assembleRelease (R8)
```

Kotlin in `android/app` compiles with `allWarningsAsErrors` and passes ktlint and detekt
(unused-code rules on); the generated bindings live in `android/core`, which only Lint
checks. Lint runs with `warningsAsErrors` and `UnusedResources`. `.imkr.toml` lists these
checks with the Rust ones for review bees.

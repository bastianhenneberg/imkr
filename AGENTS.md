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
- The crate is a library with a thin program (`src/bin/imkr.rs`). Its modules stay private;
  `imkr::embed` is all another program gets, e.g. the desktop app. The client shows a session on
  a `Surface` (`src/surface.rs`): `Terminal` here, a window there. Such a program has other
  threads and goes on after a client ended: no client state in statics, no change to the
  environment, and imkr processes are started through `protocol::own_exe()`.
- The server renders with `Viewport::Fixed` into a socket writer. **Never** call
  `terminal.clear()` or `terminal.resize()`: both query the server's (non-existent) TTY.
  On resize the terminal is rebuilt.
- Window logic (tiling tree, floats, focus) is pure geometry in `src/workspace.rs` and is
  tested there. In the UI, CLI and docs a workspace is called a **window**; internally
  (code, save files, protocol, CLI JSON) it stays `workspace` for compatibility.
- Locks: use `crate::locks::{Recover, RecoverRw}` (`lock_ok()`, `read_ok()`,
  `write_ok()`), never `lock().unwrap()` — a poisoned lock must not take the server down.
- Whether a file changed since the last look is asked through `src/seen.rs`, never by comparing
  its modification time: two writes within one tick of the kernel's clock leave the same one.
- Every `unsafe` block carries a `// SAFETY:` comment; clippy denies undocumented ones.
- Nothing secret on a command line: argv is readable by every account on the machine.
  Pass message text and webhook addresses on stdin.
- imkr is meant to run on Windows later; today Linux and macOS. Put new platform-dependent
  code (processes, signals, paths, PTYs, sockets, shell calls) behind one named place instead
  of scattering it, and between equal dependencies pick the one that supports Windows. No
  Windows code yet — just nothing that rules it out.

## Tests that start the app or a PTY

Tests must never reach the real desktop:

- Every test config contains `notifications = "off"`.
- Put a fake `notify-send` first on the test `PATH`, point session/system D-Bus at
  non-existent test-local sockets, and drop inherited `DBUS_*`, `DISPLAY`,
  `WAYLAND_DISPLAY`, `XAUTHORITY`.
- Use a private `XDG_RUNTIME_DIR` and an own HOME/config/state/socket world.
- Check that the fake resolves before any app process starts.
- A test world started by hand (to try a change in the real app) gets its own socket and an
  environment without the caller's imkr variables: `env -u IMKR -u IMKR_SOCKET -u IMKR_SESSION
  -u IMKR_PANE -u IMKR_GATED …` (with the last one it takes you for another machine, and panes
  of sessions from before 0.21.229 may have it). Stop its server through that socket or by a
  checked PID, never with a bare `imkr kill-server`, which reaches the server you run in.
- Delete through a variable only with a guard: `rm -rf "${D:?}"/x`, never `rm -rf $D/x`.

## Commands

```bash
cargo run                       # start; Ctrl+B q quit menu, Ctrl+B d detach
cargo run -- kill-server        # stop the server
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
cargo shear
python3 tests/mobile_api.py     # after cargo build: the API the phone apps use
```

The workspace builds big test binaries; on a shared machine cap the jobs
(`CARGO_BUILD_JOBS=4`).

## Conventions

- Code, comments and docs in English.
- A change comes with a test that fails without it: take the fix back once and watch the
  test fail, for every new check or guard.
- Commits follow Conventional Commits (`feat(android): …`, `fix(cli): …`).
- `CHANGELOG.md`: add your lines under an `## Unreleased` heading at the top (create it if
  it is missing); the version is set when a release is cut.
- Docs: `README.md` is the landing page (short: pitch, install, first steps, links).
  Sources live in `docs/src/` (Markdown); `python3 docs/build.py` builds the site
  `docs/*.html`. Describe new features in `docs/src/`, build, and commit both.
  `docs/src/keys.md` and `commands.md` are generated from `BINDINGS`/`USAGE`
  (a test fails on drift): `IMKR_WRITE_DOCS=1 cargo test docs_`.
- Demo GIF: `vhs docs/demo/demo.tape` (its own test world from `docs/demo/setup.sh`).
- License: MIT OR Apache-2.0.

## Phone apps: parity and connections

**Client parity.** A feature of the phone view lands on Android and iPhone in the same change;
what both need goes into `mobile/core`. If one has to wait, the change says which and why, and a
task exists for it.

**Connections.** Check for every change to them. This is the goal; not all of it holds today:

- A better route is connected first and replaces the old one only once it answers.
- Reading may be repeated. What changes something (send, answer, close, mark) is never repeated
  by itself: when its answer is lost, the app says that it does not know whether it arrived.
- What the user typed survives a lost connection.
- A refused pairing or a wrong certificate ends the attempts; only a lost connection is tried
  again, with growing pauses.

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

## Apple app: skills and gates

The iPhone app (`apple/`, SwiftUI, iOS 17+) is a thin view over the same core, through its
Swift bindings. Load `rust-mobile-core` before touching the core, `swiftui-pro` and
`swift-concurrency-pro` for the Swift side, `xcode-project-setup` before changing the project.
The Xcode project is generated by XcodeGen from `apple/project.yml`: change that file, never a
`.pbxproj`. In `mobile/core/uniffi.toml` the Swift side renames the core's `State` record to
`MachineState` (SwiftUI's `@State` would be ambiguous).

`apple/build.sh` needs a Mac with Xcode; it builds the core for the simulator, generates the
bindings and the project, and fails on any warning:

```bash
apple/build.sh   # swift-format lint, Swift 6 build with warnings as errors, unit tests,
                 # UI tests against a private imkr world (apple/testworld.py) in its own simulator
```

Blocking core calls (network) run through `Blocking` on threads of their own, never on Swift's
cooperative pool or the main actor; models are `@MainActor @Observable` and are tested with the
fakes in `apple/Tests/Fakes.swift`.

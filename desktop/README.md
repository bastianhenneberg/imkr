# imkr-desktop

imkr in a window of its own: the same sessions, keys and looks as in a terminal, without one. The
window is a client of imkr's server like any other. Close it and the session goes on.

An early version for Linux (Wayland and X11). It builds on macOS, where nobody has used it yet.
There are no packages so far; `python3 package.py` makes an archive with the licence texts of
everything in the program.

## Build and start

imkr itself has to be installed, it runs the sessions.

```bash
cd desktop
cargo build --release          # Debian: libxkbcommon-dev libxkbcommon-x11-dev libfontconfig-dev
                               #         libfreetype-dev libxcb1-dev pkg-config
target/release/imkr-desktop
```

| Option | |
|---|---|
| `-s NAME` | that session, started if it does not run. Without it the one used last |
| `--host HOST` | a session on another machine, through ssh. Needs a key that asks for nothing, and no imkr here |

`Ctrl+Shift+V` or `Shift+Insert` pastes, up to 16 MB. What you mark with the mouse is copied, as in a
terminal, and so can a program in a pane. A click with `Ctrl` opens a link. What you type or click
before the session shows goes nowhere.

## Settings

`desktop.toml` beside imkr's `config.toml`. What is wrong in it is said in the
window, a font that is not installed too.

```toml
font = "JetBrainsMono Nerd Font"   # else the system's monospace font
font_size = 12                     # in points
```

Colours are those of the Omarchy theme imkr follows, or of the theme set in imkr.

## Not there yet

Input methods, pictures, a question asked before the session starts (which one, or
ssh's for a password), more than one window. With `notifications = "terminal"` nothing is shown, as
there is no terminal to do it; `"system"` works.

## For developers

A workspace of its own, so that what a window needs stays out of imkr's lock file, build and checks.
The client is imkr's: `imkr::embed`.

| File | |
|---|---|
| `src/screen.rs` | what the client draws on, and where it gets keys from |
| `src/view.rs` | the window: paints, and hands on what the user does |
| `src/runs.rs`, `src/boxes.rs`, `src/palette.rs` | a row of the grid as text, lines and colours |
| `src/fonts.rs`, `src/fontconfig.rs` | which font draws what the window's own lacks |
| `src/keys.rs`, `src/mouse.rs`, `src/clipboard.rs` | what the user does, as a terminal would tell it |
| `src/e2e.rs` | the window on a real server, in a world of its own |

```bash
(cd .. && cargo build)         # the tests run this imkr
cargo test
cargo clippy --all-targets -- -D warnings
cargo deny check
```

After a change of imkr's version run `cargo update -p imkr` here: `Cargo.lock` names it.

`IMKR_DESKTOP_TIMES=FILE imkr-desktop` writes how long pictures take, with memory and load, and
nothing of what is shown.

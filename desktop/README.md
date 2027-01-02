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

Input methods and the desktop's emoji picker type at the session's cursor. What you are still composing
is underlined there, and the program in the pane gets it once it is final. While the input method is on
it takes the key after `Ctrl+B` too, as in a terminal: switch it off for imkr's keys.

Programs can show pictures with kitty's graphics protocol, as PNG or plain pixels. `Ctrl+V` in a session
on another machine brings a picture from your clipboard there. Only pictures sent along are shown: the
name of a file is not opened, whichever machine it is meant for. One that is not shown leaves a frame
that says why. The limits:

| | |
|---|---|
| one picture | 8192 pixels along an edge, 24 megapixels (96 MB unpacked) |
| all of them | 128 MB as sent, 192 MB unpacked (each counts 0.5 MB more), 2048 pictures, 1024 places, painted over the screen 4 times |

## Settings

`desktop.toml` beside imkr's `config.toml`. What is wrong in it is said in the
window, a font that is not installed too.

```toml
font = "JetBrainsMono Nerd Font"   # else the system's monospace font
font_size = 12                     # in points
option_as_alt = true               # for a Mac, see below
```

On a Mac, Option writes the character the layout has there, `@` or `[` on a German keyboard. Then it is
no Alt: `Alt+1`…`9` for marks do not work. With `option_as_alt = true` it is one, and writes nothing.
While a Japanese or Chinese input method is on, a Mac gives it the keys with Option first, so there
Option probably writes a character all the same. That is not tested.

Colours are those of the Omarchy theme imkr follows, or of the theme set in imkr.

## Not there yet

Animated pictures, a question asked before the session starts (which one, or ssh's for a password),
more than one window. With `notifications = "terminal"` nothing is shown, as
there is no terminal to do it; `"system"` works.

## For developers

A workspace of its own, so that what a window needs stays out of imkr's lock file, build and checks.
The client is imkr's: `imkr::embed`.

| File | |
|---|---|
| `src/screen.rs` | what the client draws on, and where it gets keys from |
| `src/view.rs` | the window: paints, and hands on what the user does |
| `src/runs.rs`, `src/boxes.rs`, `src/palette.rs` | a row of the grid as text, lines and colours |
| `src/pictures.rs` | pictures: what is taken, unpacked and let go of |
| `src/fonts.rs`, `src/fontconfig.rs` | which font draws what the window's own lacks |
| `src/view/typing.rs`, `src/compose.rs` | keys and input methods, and text still being composed |
| `src/keys.rs`, `src/mouse.rs`, `src/clipboard.rs` | what the user does, as a terminal would tell it |
| `src/e2e.rs` | the window on a real server, in a world of its own |
| `src/testdir.rs` | a test's folder, which goes with the test |

```bash
(cd .. && cargo build)         # the tests run this imkr
cargo test
cargo clippy --all-targets -- -D warnings
cargo deny check
```

After a change of imkr's version run `cargo update -p imkr` here: `Cargo.lock` names it.

`IMKR_DESKTOP_TIMES=FILE imkr-desktop` writes how long pictures take, with memory and load, and
nothing of what is shown.

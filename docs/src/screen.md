# Sidebar, popups, mouse and clipboard

## Sidebar

A sidebar on the right, like the rail in TUIOS, lists every window with its project (the
focused pane's directory) and what its agents are doing, every session as a tree, and the git
branch of the focused pane with its changed files.

The session tree reads like the phone app's: each machine (`⌂` the one you sit at, `⇄` the
others), its sessions, their windows and panes, and the sessions started for each under it,
joined by lines. Every window has a line of its own — its number and name in the window's
colour, and at the right how many panes it has (`1 pane`, `2 panes`) — and under it each pane
on a line: the agent's state (`✢` works, `◆` waits for you, `◔` waits for a job of its own in the
background, `✓` quiet, `✦` done, `✗` failed) or `$` for a shell, the program and how long the
agent has been so, with what it says it does underneath. A window of one pane too, as in the
app. A click on a window's line (or Enter on it, with the keyboard in the sidebar) shows that
window; in another session it goes there, to its agent's pane. A click on a pane's line goes to
the pane. An empty row sets each session off from the one above it;
between a keeper's bees the keeper's line runs on through it, so its tree still reads as one. A session shows a button ` ?N ` in honey for its open
questions (with *Ctrl+B K answers* under your own session), `⚑` for a
keeper's, `◷` when marked for later, and at the right a circle per agent with its window's
number, in its state's colour: red waits for you, yellow works (dim: its turn is over, a job of
its own still runs), magenta failed, green is done, grey is quiet — `1 2`, each number on its
state's colour like a small button, is an agent at work in each of two windows (with `nerd_font`,
round circles). A session with sessions under it (a keeper and its bees) then shows how they
are, down to the deepest, in one mark: a bee (`∴` without `nerd_font`) in the colour of the most
urgent state among them — waiting for you, then failed, working, done, idle — and how many of them
are in it: `∴1` in red is one bee waiting for you, `∴3` in yellow three at work and none waiting
or failed, a green one all done. What each does shows under it; their questions are their own
buttons. *Ctrl+B ?* ends with a legend of these symbols, in the theme and font in use.

The colours are the app's, taken from the theme (`theme` in the config), so every theme brings
its own: a machine in bold cyan, a window's number in bold in the window's colour and its name in
the same colour. A line has the colour of what it comes from, all along, its joints and the empty
rows between sessions too: under a machine its cyan, under a keeper and a bee the keeper's colour,
under a window the window's, under a session of its own its name's. A state colours no line: the
circles, the bee after a row and an agent's glyph show it.

A keeper's symbol and name and the bee before a bee's name are in the keeper's colour: in every
theme the bright yellow Claude Code writes *Update available* in (256-colour 220, `#ffd700`), so
they stand apart from working agents, whose yellow or honey reads as orange beside it. A light
theme (`mode = "light"` in its `colors.toml`) takes the same gold darker (94, `#875f00`), to
read on its pale ground. `keeper = "#rrggbb"` in a theme's `colors.toml` sets it. A bee's name
stays in the text's colour. The app keeps its honey.

Windows leave the theme's yellow out (honey in `imkr`), so none looks like a keeper. A theme
whose yellow is too close to its text, or no yellow or orange at all (a hue outside 25–70°, like
Matte Black's red), leaves out its other yellow (`bright_yellow`), then its orange, by the same
test, then its accent; failing all of them, the one of its own other colours that stands
furthest apart. A theme with a `keeper` of its own leaves that out.

With `nerd_font = true` (*Nerd Font* in the settings) the tree carries the app's icons instead,
the Material Design icons Nerd Fonts include: a terminal (`md-console`) before a session, a hive
(`md-hexagon_multiple_outline`) for a keeper's instead of `⚑`, a bee (`md-bee`) for one started
for another, a clock (`md-clock_outline`) instead of `◷`, a window (`md-application_outline`)
before a window's number and a prompt (`md-console_line`) instead of `$`; the circles are the
font's too. The machines keep `⌂` and `⇄`, agents their state, as in the app. Each icon is
followed by a space, so a terminal that draws it two cells wide (foot, Ghostty) does not push
the line along.

```text
Sessions             all ▾
⌂ codingmachine
├ ?1 ⚑ imkr               1
│ ├ 1 imkr           1 pane
│ │ └ ✢ claude           40s
│ │     Orchestrating the bees
│ ├ 2 web           2 panes
│ │ ├ ✓ claude           40s
│ │ └ $ zsh
│ └ android               1
│   └ 1 android      1 pane
│     └ ◆ claude          2m
└ ⚑ laravel-rust-starter  1
  │ by laravel-rust/0
  └ 1 starter        1 pane
    └ ✢ claude           12s
⇄ laptop
└ site                    1
  └ 1 site           1 pane
    └ ✢ claude           12s
```

`[sidebar] compact = true` (*Sidebar compact* in the settings) draws the tree shorter, as it was
before: a window of one pane is one line, its number before its agent, its name only where it
differs from the session's (`1 docs › ✢ claude`); a window of more panes keeps a line of its own
with its panes under it.

```text
⌂ codingmachine
├ ?1 ⚑ imkr               1
│ ├ 1 ✢ claude           40s
│ ├ 2 web           2 panes
│ │ ├ ✓ claude           40s
│ │ └ $ zsh
│ └ android               1
│   └ 1 ◆ claude          2m
```

A click on a session goes there (on its ` ?N ` button opens its questions), on a pane goes to that pane,
also in another session or on another machine. Enter or a click on a changed file shows its
diff in a floating pane, `o` in the sidebar opens it in `$EDITOR`. `Ctrl+B b` shows or hides it
(as in TUIOS), `Ctrl+B e` moves the keyboard into it, the settings put it left or right.

With many sessions the tree can show fewer: *here*, *machine* or *all*. *Here* is the session
you are in with its family, the whole tree it sits in as *all* draws it: a keeper with all its
bees and theirs, from the keeper or from any of its bees, bees on other machines included; a
session of its own shows alone, and a keeper started by a keeper heads a tree of its own.
*Machine* is one machine's sessions, at first the one your session runs on; a click on a
machine's line (`⌂ codingmachine`, `⇄ laptop`) shows that one's, and `m` with the keyboard in the
sidebar (`Ctrl+B e`) the next machine's. A click on the word at the right of the tree's heading
(or Enter on it), or `a` in the sidebar, goes round *here*, *machine*, *all*; the heading says
which: `here ▾`, the machine's name (cut with `…` when it is long), `all ▾`. `[sidebar] sessions = "here"` (or `"machine"`), or
*Sidebar sessions* in the settings, makes it the start. In the tab layout it is the `Sess` tab
that changes.

While the tree shows fewer than all, a line under it says what waits for you elsewhere — what
needs your answer, as a shut row would: `elsewhere  ?2  ∴1` is two open questions (the questions
button) and a red bee for one session whose agent waits for a yes. Failed and done agents do not count, as in the app's *Needs me*; they still show in the
tree. A click on the line, or `w` in the sidebar, goes to the next session that waits: the next
in the order *all* lists them after yours, round to the top; one on a machine that is off never
does. Nothing waiting elsewhere, no line. The choice holds for every session on the machine,
kept beside the width (below), until `sessions` in the config changes.

```text
Sessions            here ▾
⌂ codingmachine
└ ⚑ laravel-rust-starter  1
  │ by laravel-rust/0
  └ 1 starter        1 pane
    └ ✢ claude           12s
elsewhere  ?1  ∴1
```

Its width is 38 columns unless `[sidebar] width` says otherwise. Drag its edge towards the
panes to make it wider or narrower, or in the sidebar (`Ctrl+B e`) press Ctrl+←/→ (one column)
or Alt+←/→ (five), like resizing a pane: the edge moves the way the arrow points. The panes
beside it rewrap at once. What is set this way holds for every session on the machine and
survives a restart, without touching the config file. The session tree needs about the length
of a window's name plus 18 columns to show it whole: 30 shows 12 characters, 38 shows 20,
44 shows 26. On a 120-column terminal the default leaves 82 columns to the panes; below 76
columns (plus `gap_x`) the sidebar hides.

*Sidebar layout* in the settings (`[sidebar] layout = "tabs"`) shows one section at a time
behind tabs instead of all under each other: `Win` (windows), `Plug` (plugins and popups), `Sess` (the
session tree and phones), `Git` and `Files`, each only while it has something to show. A tab that
is not open still says what needs you in it — `Win◆` an agent of yours waits, `Sess ?2 ∴3` two
open questions and, as a shut row, a bee for the sessions in their most urgent state (here three
at work), `Git3` three changed files — so nothing hides behind
it. A click on a tab opens it; with the keyboard in the sidebar (`Ctrl+B e`) `[` and `]` open
the tab before and after. Each terminal attached to the session keeps its own tab; a new one
starts on the tab chosen last. With `nerd_font` a tab is its icon — the window and the terminal
of the tree, a branch (`md-source_branch`) and a folder (`md-folder_outline`) — and the open
one adds its name, which leaves room for what the others say. An empty row keeps the bar off
the open section's heading; it stays when the section scrolls.

```text
 Win◆  Sess  Git3  Files

Sessions
⌂ codingmachine
├ ?1 ⚑ imkr               1
```

In `Ctrl+B S` each session has a dot per agent, in its state's colour and with the number of
its window on it: `1 2` is window 1 waiting and window 2 working; two dots with one number are
two agents in one window. Windows without an agent have no dot.

Below that is the file tree of the focused pane's project (its repository, or else its
directory), as in TUIOS: click a folder or press `Enter` on it to open it, `h` closes it again,
a file opens in `$EDITOR` in a floating pane. Changed files are coloured, `f` in the sidebar
jumps to the tree, the mouse wheel scrolls the sidebar. `Sidebar files` in the settings turns it
off.

## Notepad

`Ctrl+B t` opens a notepad in the focused pane, along its right side (or in its middle, or
at its bottom: *Notepad at* in the settings, `notes_at`): for the thoughts that come while
its agent works and that you do not want to throw at it yet. Type a line and Enter keeps it;
the agent notices nothing. The pane's frame shows `✎2` while two notes wait.

| Key | |
|---|---|
| typing, `Enter` | keep the line as a note |
| pasting | into the line; several lines become a note each |
| `↑` `↓` | pick a note |
| `Enter` on a picked note | hand it to the pane's agent: typed in once it is idle, never into a question; the note stays, struck through |
| `y` | copy it |
| `e` | take it back into the line to change it |
| `x` | remove it |
| `Esc` | close the pad; the notes stay, and a line still being typed is kept as a note |

The notes belong to the pane and are saved with it: they come back after an update, a reboot,
moving the window to another session, and when an ended session is brought back. From a shell
or another agent:

```bash
imkr note --pane 3 "check the login tests before merging"
imkr note ls --pane 3
```

`imkr notepad` does what the pad does, for scripts and other programs: `imkr notepad --pane 3`
lists the notes numbered, `✓` before those handed over (`--json` for a program), `add` keeps the
text on stdin as a note, `send I` hands note I to the agent and `rm I` removes it. From a
terminal the number is enough; a script also gives the note's text on stdin, and the command
refuses when the pad changed meanwhile and that note is no longer there. The phone's app has the same notepad behind the notes button in a
pane's bar ([On the phone](phone.md#the-android-app)).

## Popups

A popup is a pane outside every window, shown over the active one: a TUI you want at hand
without giving it a pane or a window. `imkr popup --name pm -- deploy-tui` starts it the
first time and shows it; the same command, or `Ctrl+B Space`, hides it and shows it again. It
keeps running while hidden, so the program keeps its state, and it survives `imkr update`. Keys,
pastes and the mouse go to it while it is shown; a click outside hides it. `Ctrl+B z` makes it
fill everything but the bars, sidebar included, and back; its frame then says `popup · full`.
`Ctrl+B !` turns a popup into the pane of a window of its own, named after it, for when it should
stay, and back: on a pane without a popup shown, `Ctrl+B !` makes the pane a popup. On a full
popup `Ctrl+B !` makes it small again first, like `z`, as a full popup already looks like a window. The sidebar lists the popups under *Popups*: a click
shows one, or hides it, `x` in the sidebar (`Ctrl+B e`) ends it. It closes when its program ends.
Plugins build on this.

## Mouse

The terminal's title shows the window and the focused pane, e.g. `imkr · 2 api · claude`.


- Click a pane to focus it, click a window tab to switch to it, `+` after the tabs opens a
  new window.
- The buttons in a pane's top border split it side by side (`┃`) or top and bottom (`━`), zoom
  it (`⤢`) or close it (`×`, asks first). Floating panes have `×` only.
- The sidebar's bottom border opens a new window, a new floating pane or the settings; its
  edge towards the panes, dragged, sets its width. The session tree's heading goes round its
  views (`here ▾`, the machine, `all ▾`), a machine's line shows only that machine's sessions,
  the `elsewhere` line goes to the next session waiting.
- Right click a pane for its menu (split, zoom, float, rename, move to another window, make it
  a popup, close), a window tab for the window's (rename, layout, move to another session, new
  window, worktree). Programs that use the mouse get the right click; Shift+right click opens
  the menu over them.
- Drag the border between two panes to resize them.
- Drag a floating pane by its title bar, resize it by its bottom right corner.
- Drag over text to select it, it is copied when you let go. A double click copies a word.
- The wheel scrolls back through the history, typing jumps back to the live screen.
- `Ctrl`+click opens a link: a URL written as text, or a hyperlink a program marks (OSC 8, like
  `ls --hyperlink` or Claude Code's file links). It opens on the machine you sit at, also when
  the session runs on another one; only `http(s)`, `mailto` and `file` links.
- Programs that use the mouse themselves, like nvim or htop, get the events. Hold Shift to
  select text in them anyway.

Copying uses OSC 52, so it works over SSH as well. Your terminal has to allow it (kitty,
Alacritty, Ghostty, foot and WezTerm do).

## Clipboard

Text you select is copied with OSC 52, so it lands in the clipboard of the machine your terminal
runs on, over ssh too. What programs in panes copy the same way, nvim or an imkr on another
machine reached by `ssh` in a pane, is passed on to your terminal (like tmux's `set-clipboard`);
requests to read the clipboard are not.

## Images

Programs that show images with the kitty graphics protocol (icat, chafa, yazi, timg, mpv's
kitty output, …) work in imkr when your terminal draws them: kitty, Ghostty and WezTerm.
imkr answers their question whether images work, passes the image data on and places the
images where the program put them. They scroll with the text, come back in the scrollback, and
hide while a menu or a floating pane covers them. In other terminals, and inside tmux, nothing
changes: programs hear no answer and fall back to text. `IMKR_GRAPHICS=1` or `0` overrides
the detection, the setting `images = false` turns it off.

A pane keeps the newest 4096 places where images show, its scrollback included.

Programs have to send the image data along. One that names a file or shared memory instead is told
that this does not work: your terminal would open it on your machine, while the program may run on
another.

On a slow line, images come in parts, those you see first, and the screen is drawn in between: what
you type shows at once, and `Ctrl+B d` leaves without waiting for them. Where an image takes longer
than a second, a dim line in its place says how far it is (`image: 1.2 of 3.0 MB`). That needs this
version on both machines; with an older imkr on your side, keys show after a second or so while
images come.

`imkr update` keeps the images, also one a program is still sending, up to 64 MiB in all: what shows
first, then the newest. They do not go along when a window moves to another session.

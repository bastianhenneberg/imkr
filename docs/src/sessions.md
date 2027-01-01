# Sessions, windows and panes

## Getting around

```bash
imkr              # attach to the session, or start one
imkr attach       # attach, fail if there is no session
imkr kill-server  # stop the server and every shell in it
imkr keys         # list the key bindings
imkr version      # what is installed
imkr upgrade      # fetch the latest release and become it
imkr -s work      # the session `work`, started if needed
imkr ls           # the running sessions with panes and agents
```

The first `imkr` starts a server in the background. It owns the shells and keeps them
running after you detach or close the terminal. The socket lives in
`$XDG_RUNTIME_DIR/imkr/`, set `IMKR_SOCKET` to use another one. Several terminals can attach
to the same session, as in tmux: they all show it and type into it, at the size of the smallest
one (the rest of a larger terminal is filled with dots), and the control bar says how many are
attached. Each terminal shows its own window: switching windows in one leaves the others where
they are (setting *Own window per attached terminal*, off for tmux's behaviour, where all show
the same). `Ctrl+B d` detaches only the terminal it was pressed in, `imkr attach -d` detaches all
others. `Ctrl+B D` does the same from inside: it detaches every other terminal, so the one you
sit at sets the size again (handy after the session was shown on a smaller screen elsewhere).
Their sessions keep running.

Sessions are separate servers with their own panes, socket and saved layout. `imkr -s NAME`
(or `attach -t NAME`) picks one. Without a name, `imkr` goes back to the session used last.
If there is none, it (like `imkr --host H`) goes to one that runs there, with the session list
open, and if none runs, it asks for the name of a new one (this directory's name offered). It
never starts a session called `default` of its own accord. `Ctrl+B S` switches between them without leaving the terminal,
and named sessions show their name in the control bar. In that menu `n` starts a new session (on
which machine, if others are known, is asked first),
`x` ends the selected one, `r` renames it (like `imkr rename-session NAME`, `-s OLD` for
another one), `s` saves all running sessions as a hive and `h` opens the hives.
A new session never opens an old one because it has the same name: for the name of one that
does not run, imkr asks (Enter: new and empty, the old one goes into the archive; `r`: the old
one back), and the name of a running one gets a number (`work-2`). Picking a session in the list
or in the archive is what brings one back.
A few names are refused, as imkr keeps files of its own by them beside the sessions' layouts:
`session`, `contacts`, `marks`, `remote-devices` and the like. A session an older imkr saved under one comes
back as `contacts-2`, by `imkr revive contacts` as well as with its hive.
A message to an ended session names that destination and says whether it was *stopped*
(crash or reboot) or *closed* deliberately, with `imkr revive NAME` to bring it back.
A remote session's rejection is returned directly; only transport failures queue the message.
Typed in a pane, `imkr` shows other sessions (`imkr -s other`, `imkr --host H -s other`), but
not the pane's own: `imkr`, `imkr attach` and `imkr -s OWN` (through `--host` back to this
machine too) say so and stop, and picking the own session in the list of a session shown there
leaves the client where it is. A session shown inside one of its own panes would shrink to that
pane and show itself again and again, like a mirror facing a mirror. As in tmux, which says
"sessions should be nested with care", you can still do it: start imkr with
`env -u IMKR_PANE`.
Every list (sessions, agents, hives, marks, machines) takes `/` to search: typing narrows it to
what matches every word, in name, machine, session or directory, Esc clears the search.
Sessions an agent started for its workers (`imkr new --by`) sit under it with an arrow — see
[sessions started for an agent](agents.md#sessions-started-for-an-agent).

`Ctrl+B w m` moves the active window to another session: pick a running one, or `n` for a new
one, started for it. E.g. to gather the windows of one project in a session of their own
(`imkr move-window --window N NAME` from a script). Its programs keep running, nothing restarts: the ptys are passed to the other
server over its socket. The window keeps its name and, if free, its number. Agents in it keep
reporting to the session they came from, which passes it on while it runs; after that their
state comes from what imkr sees on the screen.

`Ctrl+B w t` asks for a branch and opens a window of that name in a git worktree of the focused
pane's repository: `.worktrees/<repo>/<branch>` in the folder the repository is in, a new branch
or the existing one, or the worktree made before. So agents work side by side without touching
each other's files, and the folder with your projects shows only projects. From a shell, also
with what to run in it:

```bash
imkr worktree fix-login -- '<claude>'  # window "fix-login" in ../.worktrees/api/fix-login, running claude
```

A new branch starts where the main checkout's branch stands upstream (`origin/main`), not at
the main checkout's own commit, which nobody may have pulled for days. `imkr worktree`,
`imkr spawn --worktree` and `imkr fleet` fetch that upstream first, for at most 10 seconds and
without asking for a password; `Ctrl+B w t` takes it as last fetched, so as not to hold up the
screen. The main checkout itself is not touched, and the new branch tracks nothing, so a push
from it never lands on `main`. Exceptions, each said with a `WARNING` on stderr where it is not
plain: a main checkout holding all of upstream and commits not pushed yet starts the branch there
(nothing is lost); one that went apart from upstream gives upstream, without its own commits; a
failed fetch gives upstream as fetched before; a branch without upstream gives the local commit.

`.worktrees` is hidden but stays below the folder with your projects on purpose: Claude Code
trusts a worktree through the folders above it or through its main checkout, so a repository
trusted only through `~/Development` keeps that trust for its worktrees. Elsewhere, set the folder
in the config; Claude Code then asks once per repository that is not trusted itself:

```toml
[worktree]
dir = "~/.local/share/imkr/worktrees"   # worktrees go to <dir>/<repo>/<branch>
```

Worktrees made before next to the repository (`<repo>--<name>`) are still found by `ls`,
`merge`, `rm`, fleets and `Ctrl+B w t`, by their branch, their folder or the name in it
(`imkr worktree rm login` for `api--login` on branch `arbeit/login`); new ones go to the new place.

Worktrees stay when the window closes. When the work is done:

```bash
imkr worktree ls              # each with what is uncommitted or not merged yet
imkr worktree merge fix-login # merge into the branch checked out here, then remove it
imkr worktree rm fix-login    # remove worktree, its windows and branch
```

`merge` needs both checkouts clean and undoes a merge that conflicts; it merges into the branch
the main checkout has, never switching it. `rm` refuses while there is work not committed or not
merged, `--force` drops it.

A new worktree has what git keeps, not `.env` and the like. `.imkr.toml` at the repository's
root says what it gets besides, and `[worktree]` in the config the same for every repository:

```toml
[worktree]
copy = [".env", ".env.*"]            # copied from the main checkout (globs: * and ?)
symlink = ["storage/app/public"]     # linked to the main checkout's
post_create = ["composer install"]   # run in the new window before its program
pre_remove = []                      # run before merge or rm removes it; failing stops that
```

`dir` belongs to the config only: where things go on your disk is not a project's to say. A
list in `.imkr.toml` replaces the config's, unless it holds `"<global>"`, which brings the
config's in at that place: `copy = ["<global>", "storage/*.key"]`. Careful with `symlink`:
whatever writes into a linked directory writes into the main checkout, so link nothing a build
or `composer install` changes (`vendor`, `node_modules`) unless that is what you want.

A fleet puts several agents on the same task, each in a worktree of its own, to pick the best
result:

```bash
imkr fleet speed -n 3 "make the start-up faster"   # windows speed-1 … speed-3 running claude
imkr fleet speed --diff                            # what each one committed and changed since
```

`--agent codex` (or any agent that takes the prompt as its argument) runs another one.

With *Git checkpoint after each agent turn* on in the settings, imkr keeps the state of an
agent's repository each time it finishes a turn: a commit of every file, new ones too, on
`refs/imkr/checkpoints/<session>-<pane>`, only when something changed. Your branch, index and
files stay as they are. All worktrees of a repository share them.

```bash
imkr checkpoints                       # each agent's, numbered from its oldest: a number never changes
imkr checkpoints diff 4                # what changed since checkpoint 4, new files too
imkr checkpoints restore 4             # shows what would change, asks, brings the files back
imkr checkpoints restore 4 -- src      # only this folder
imkr checkpoints restore api-3:4       # whose, when several agents have some
```

A restore changes files, never the branch, the index or a commit, and loses nothing in silence:

- The files as they are go into a commit of their own first, new ones too. The command ends with
  the one that undoes it, e.g. `imkr checkpoints restore before-001`, for the same paths if you
  gave some.
- It refuses while an agent works or asks something in this folder, and while a merge, rebase or
  conflict is open. `--yes` only answers the question, it does not lift this. If a session does
  not answer, imkr cannot tell whether an agent works there: it says so before it asks, and with
  `--yes` it refuses.
- A file that changes in the meantime stops it; what is in the file stays.
- Ignored files (an `.env`, a build folder) are in no checkpoint. Where one would be overwritten,
  the restore refuses and names it. What the checkpoint's own `.gitignore` ignored stays as it is,
  even if the `.gitignore` of now does not name it. So does what was ignored before an earlier
  restore, however often you go back, and no later checkpoint takes it in until you `git add` it.
  But after going back to an older `.gitignore`, a file that only the newer one names is a new
  file for git: your next `git add .` takes it in.
- The same for a folder that is a git repository of its own: a checkpoint holds only which commit
  it was at. It is never moved or removed, and neither is a submodule. If it is no repository any
  more, its files stay as they are too.

Files come back the way git keeps them: of the permissions only whether a file can be run, so one
that only you could read may be readable for others afterwards, and line ends as your
`.gitattributes` has them.

An editor that saves a file in the very moment it is written can still
collide with the restore: close it first.

| Key | Action |
|---|---|
| `Ctrl+B` `%` (or `#`, `\|`) | Split the pane side by side |
| `Ctrl+B` `"` (or `-`) | Split the pane top and bottom; `#` and `-` need no Shift on a German keyboard |
| `Ctrl+B` `x` | Close the pane (asks first) |
| `Ctrl+B` `r` | Name the pane (`Ctrl+B` `w` `r` names the window) |
| `Ctrl+B` `z` | Zoom: the pane alone over the whole window, again to go back |
| `Ctrl+B` `{` / `}` | Swap the pane with the previous / next one |
| `Ctrl+B` `>` `1`–`9` / `n` | Move the pane into that window (made if needed) / a new one; it keeps running, a window left empty goes |
| `Ctrl+B` `=` | Give all panes equal sizes |
| `Ctrl+B` `w` `l` | Layout for this window: `even-horizontal`, `even-vertical`, `main-vertical`, `main-horizontal`, `tiled` as in tmux, or one saved with `s`. Its panes take the places in order and keep running, places left get a shell; `imkr layout NAME`, `imkr layout save NAME`, `imkr layout ls` from a shell |
| `Ctrl+B` `f` … | Floating panes menu: `f` float/tile, `n` new, `o` next, arrows move |
| `Ctrl+B` `Shift+←↑↓→` | Move a floating pane |
| `Ctrl+B` `n` | New window, asks for its name right away (Esc closes it again) |
| `Ctrl+B` `N` | New window in another session, on any machine: pick it, go there, name the window |
| `Ctrl+B` `Space` | Show or hide the popup used last |
| `Ctrl+B` `z` | Over a popup: fill everything but the bars, and back |
| `Ctrl+B` `!` | Popup ⇄ pane: the shown popup becomes a window of its own, else the focused pane a popup |
| `Ctrl+B` `w` … | Windows menu: `1`–`9`, `c` new, `n`/`p` next/previous, `m` move to another session, `=` renumber 1, 2, 3 … |
| `Ctrl+B` `1`–`9` | Go to window, an empty one starts a shell |
| `Ctrl+B` `←↑↓→` | Focus the pane in that direction |
| `Ctrl+B` `o` | Focus the next pane |
| `Ctrl+B` `;` | Back to the pane focused before, across windows |
| `Ctrl+B` `g` | Go to any pane: type to filter by window, name, program, state or directory |
| `Ctrl+B` `/` | Search everything: panes, windows, sessions and agents on every machine, plugins, marks, hives and every command with its keys. Words in any order, Enter goes there or does it |
| `Ctrl+B` `a` | Jump to the agent that has waited longest for you, then to finished ones |
| `Ctrl+B` `A` | Every agent here and on other machines, those waiting first: Enter or digit goes there |
| `Ctrl+B` `s` `l` | While you were away: each agent that did something since the last terminal detached, waiting ones first, with when it started (✢), asked (◆) and finished (✦). Opens by itself when you come back after a minute or more and something happened |
| `Ctrl+B` `v` | Review the changes of the focused pane's repository (against the last commit, new files too): `j` `k` move, `n` `p` next / previous file, `c` notes the line, `x` removes the note, `s` sends all notes to the pane as one prompt, typed in once its agent is idle. Notes not sent stay for the next review |
| `Ctrl+B` `i` | Inbox: the agents on every machine that wait for you, then those done, each with its question. A digit picks that option, typed text and Enter answer, Enter alone goes there. Answers only ever go to the agent whose question is shown. `Ctrl+Y` and `Ctrl+N` [allow once or deny](agents.md#allowing-a-command-from-the-inbox) the command shown there |
| `Ctrl+B` `W` | Every window everywhere, in every session on every machine, with its agents' state and programs: Enter or digit goes there, `/` searches |
| `Ctrl+B` `P` | Every pane everywhere, after its window (`1 api › claude`): Enter or digit goes there, `/` searches |
| `Ctrl+B` `m` / `M` | Mark the pane for `Alt+1` … `Alt+9`, like Harpoon / list the marks: Enter goes there, `J` `K` reorder, `x` removes |
| `Alt+1` … `Alt+9` | Straight to a marked pane, in any session, on any machine (setting *Marks on Alt+1-9*) |
| `Ctrl+B` `[` or `y` | Copy mode: scroll back with vim keys (`Ctrl-U`/`Ctrl-D`, `Ctrl-B`/`Ctrl-F`, `g`/`G`), `w`/`b`/`e` by words, `/` and `?` search down and up, `n`/`N` next, `s` jump (Enter or Space takes the yellow, nearest match), `v` select, `V` select lines, `y` copy, `q` quit. A board in the corner shows all of these keys; `i` hides it (setting "Copy-mode keys") |
| `Ctrl+B` `j` | Jump like flash.nvim: type a few characters, every match in every pane on screen gets a label, its key puts the copy cursor there, into the other pane too. To mark: jump, `v`, jump again (`s`) to where it ends, `y` |
| `Ctrl+B` `u` | Copy mode, one page up right away (`PgUp` works too) |
| `Ctrl+B` `E` | The pane's whole history in `$EDITOR` |
| `Ctrl+B` `c` … | Your commands from the config, e.g. `g` for lazygit |
| `Ctrl+B` `Ctrl+←↑↓→` | Resize by one cell (`Alt` for five), floating panes too |
| `Ctrl+B` `q` | Quit menu: detach, close the pane or end the session |
| `Ctrl+B` `d` | Detach, the shells keep running |
| `Ctrl+B` `Q` | Quit: end the session and every shell in it (asks first) |
| `Ctrl+B` `b` | Show or hide the sidebar |
| `Ctrl+B` `e` | Into the sidebar: `j`/`k` move, `Enter` go, `r` name, `x` close, `Esc` back |
| `Ctrl+B` `F` | Focus mode: only the focused pane, no bars, sidebar or borders; again to leave |
| `Ctrl+B` `s` | Session menu: switch, new, rename or end this session, detach, hives, save all as a hive |
| `Ctrl+B` `S` | Session list straight away: switch, end, rename, save as a hive |
| `Ctrl+B` `H` | Hives straight away: bring back, save, update, rename or delete saved groups of sessions |
| `Ctrl+B` `,` | Settings |
| `Ctrl+B` `R` | Reload the config file |
| `Ctrl+B` `?` | Show all keys |
| `Ctrl+B` `Ctrl+B` | Send `Ctrl+B` to the shell |

Pressing `Ctrl+B` opens a menu with every key, like which-key in Neovim. `f` and `w` open
submenus, `⌫` goes back. Without remembering a key: `Enter` (or `↓`/`↑` in submenus, where the
arrows mean nothing else) picks from the menu with the arrows: `↑`/`↓` in a column, `←`/`→` to the
column beside, `Enter` or `Space` runs the entry and picks on in a submenu, `⌫` goes back. After
`Ctrl+B` alone the arrows still change the pane.
Focus, move and resize repeat: for 600 ms after one of them, arrow keys work without the prefix.
A pane closes when its shell exits, imkr exits with the last pane.

## Later at the computer

A session can be marked *later at the computer*: a quick reminder, without a note, that it wants
you once you sit at a keyboard again — set from the phone on the way, or at the computer before
you leave. The mark belongs to the session, not to a window or a pane, and shows as `◷` before
its name in the sidebar, in the session list and in `imkr ls`, on every machine that lists it,
and as a small clock in the app. The search (`Ctrl+B /`) lists every marked session first, with
when and from where it was marked. Opening the session does not take the mark off; only taking it
off does.

| Where | How |
|---|---|
| Session menu | `Ctrl+B` `s` `L` marks the session you are in, or takes the mark off |
| Session list | `l` on a session, also one on another machine |
| Shell, agents | `imkr later` marks the session it runs in (`-s NAME` another), `imkr later --clear` takes it off |
| App | a long press on the session: *Later at the computer*, or *Not later any more* |

The mark notes when it was set and by whom: the machine's name, the device's name from the
app, or what `imkr later --by NAME` says. It is saved with the session, so it stays through a
restart, an update and when the session is closed and brought back.

## Restarts

imkr saves the layout to `~/.local/state/imkr/session.json` while it runs: windows,
splits, floating panes and each pane's directory. If the server dies with the machine, the next
`imkr` brings the layout back, shells start in their old directories, and agents are resumed:
Claude Code, Codex and pi by the session id their hooks report (`claude --resume <id>`,
`codex resume <id>`, `pi --session <id>`), opencode,
aider, goose and cursor-agent with their last conversation in that directory. They start with
the options from `[agent_commands]`: with `codex = "codex --yolo"` that is
`codex --yolo resume <id>`. An agent whose session imkr does not know — Codex without its hooks
(`imkr hooks --install`), or one that was never asked anything — is not guessed at: imkr says
which pane it was in, and `codex resume` there lets you choose. *Resume agents
after a restart* in the settings starts them, only types the command for you to start with
Enter, or leaves them off; `[resume_commands]` in the config sets the command per agent
(`{session}` for the id, `""` turns one off), e.g. `gemini = "gemini --resume latest"`. Each pane's history
comes back too, as text above a line *restored after a restart*: the last 3000 lines are kept
every 20 seconds in `scrollback/<ID>/` next to the file, readable by you only. It goes by the
session's id, not its name: a session brought back from the archive under another name
(`imkr revive ID`) has its history, and a new session of the same name does not touch it;
`imkr forget` deletes it with the session. Messages that had not reached their agent are kept in
`mail/<ID>.json` the same way and [go to it again](agents.md). Processes
cannot survive a restart. Ending the session on purpose (`Ctrl+B Q`, `kill-server`, or
exiting the last shell) deletes the file and keeps the layout in the hive `last`.

`Ctrl+B S` says how long a session's agents have been quiet, e.g. `✓1 2d ago`, so an old one
stands out among many; a session without agents shows neither time nor state. `o` hides the old
ones and shows them again: those not running. A running session always shows, however long its
agents have been quiet, as in the sidebar. `a` switches to the archive, sessions ended before the
ten in the hive `last`, grouped by hive; `Ctrl+B s a` opens it directly (see [Hives](hives.md)).
Saving all sessions as a hive is `Ctrl+B s v`. `imkr ls` gives the
time too.

When the session you are in ends, imkr does not drop you: you land in another session running
on this machine, with the session list open, to go on from there (`Esc` stays, `Ctrl+B d`
leaves). Has this machine none left, you land in the session you visited last on another one,
or in any that runs there — a machine without a session of its own is a workplace like any
other, and from there every machine's sessions are a keystroke away. imkr remembers where you
went, so plain `imkr` goes back there instead of starting an empty session here. Only when no
session runs anywhere does imkr end, and plain `imkr` then starts afresh instead of bringing
back an empty copy of the ended one.

Sessions that do not run are listed with `◌`, in `Ctrl+B S` as a group of their own after the
running ones (`o` hides them and quiet ones) and in `imkr ls`; the sidebar shows running ones only:
*stopped* ones (the machine restarted, or the server crashed) and *closed* ones (ended on
purpose). Each says its id and what comes back with it, its agents or *shell only*, so a closed
session is told apart from an archived one of the same name. Enter brings one back with its
layout and agents, `x` forgets it. Starting a session under the name of a closed one brings that
one back as well, not an empty session beside it: `imkr -s NAME`, a plain `imkr` going back to
it, a client on another machine. After the machine
restarted, the first `imkr` brings back every session that ran when it went down, not just the
one it goes to (setting *Restart all sessions after a reboot*); closed ones stay closed. From a
shell:

```bash
imkr ls              # ◌ deckbox   stopped 21:57, 2 panes in 2 windows · 3f09c2a1b4e7 · claude
imkr revive deckbox  # back, without attaching
imkr forget deckbox  # its saved layout is deleted
```

On a machine nobody sits at, a server say, nobody runs that first `imkr`. There, turn on
*Restart sessions at boot, without a client* (`revive_at_boot = true`; it stays on that machine,
`settings sync` does not carry it). imkr then keeps a systemd user unit,
`~/.config/systemd/user/imkr-revive.service`, which runs `imkr boot run` when the user's systemd
starts: the sessions that ran when the machine went down come back with their windows, splits,
history and shells. Closed ones stay closed, and no agent starts at boot, whatever *Resume
agents after a restart* says — nobody is there to watch it. The panes keep their agent and its
session, and the agents are picked up again when the first client attaches (where the shell
is still in front), as *Resume agents after a restart* says. `Ctrl+B S` shows the sessions as
running. Turning the setting off removes the unit.

The user's systemd starts at boot only with linger; without it, at the first login. imkr says
what is missing, in the settings row (`on · no linger`), when the setting changes, and in
`imkr boot`:

```bash
imkr boot                    # setting, unit, what is missing, which sessions ran last
loginctl enable-linger       # systemd starts the user's units at boot, before any login
```

Only Linux with systemd so far; on macOS nothing starts the sessions at boot yet, and
`imkr boot` says so.

### Each session in its own scope

Wherever the user's systemd runs, every session's server starts in a systemd scope of its own,
`imkr-NAME-….scope` under `app.slice` (through `systemd-run --user --scope`). A scope is a
cgroup, and the cgroup is what systemd-oomd ends when memory and swap run out: one session
then goes, the one using the most swap, not every session that was started from the same place.
Before, all the sessions `imkr boot run` brought back shared `imkr-revive.service` and died
together, and the unit stayed *failed*; a server started over ssh sat in the login's scope.
The scope keeps `OOMPolicy=continue`: when the kernel ends one process in it, a compiler say,
the rest of the session runs on.

```bash
systemd-cgtop -m user.slice/user-$(id -u).slice/user@$(id -u).service/app.slice  # memory per session
systemctl --user list-units 'imkr-*.scope'
```

Without the user's systemd (`$XDG_RUNTIME_DIR/systemd/private`) or `systemd-run`, and when
`systemd-run` refuses, the server starts as before, and the session's log says so.

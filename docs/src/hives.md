# Hives and templates

## Hives

A hive is a group of sessions saved together under a name: their windows, splits, floating
panes and directories. `Ctrl+B H` opens the hives, and every key it takes is listed in it:

| Key | Action |
|---|---|
| `Enter` or digit | Bring the hive back: start each of its sessions that does not run |
| `s` | Save the running sessions as a new hive |
| `u` | Update the selected hive with the sessions running now (asks first) |
| `r` | Rename the hive |
| `x` | Delete the hive (asks first), running sessions keep running |

Every session that ends on purpose (`Ctrl+B Q`, `x` in the sessions menu, `kill-server`) puts
its layout into the hive `last`, so bringing `last` back reopens everything that was open, each
session as its own server again. Sessions already running are left alone, and a running
session is marked with ● in the list.
`last` keeps the ten sessions ended most recently. Older ones go into the **archive**, never
away, each filed under the hive it belonged to. The archive has a view of its own: `Ctrl+B s a`,
or `a` in `Ctrl+B S` (`a` again goes back), the active hive's first, Enter brings one back, `x`
forgets it. It shows the archive of every machine, grouped by hive and machine
(`▣ kunde · workstation`): each machine gives its own along with the hives, so one that is off
still shows. Enter brings a session back where it was archived; if that machine does not answer,
imkr asks whether to start it here instead, from its archived layout; once that machine answers
again, it drops exactly that entry from its archive. `imkr archive` lists them
all on the command line, each with its id and its agents (or *shell only*); the view shows the
same. Sessions stopped by a crash or a reboot are not in
`last` and always come back.

A name is a label, not the session (#10630). Every session has an id of its own, so the archive
can hold several of one name, each listed and brought back by itself (`imkr revive ID`, `imkr
forget ID`; one whose name is taken by then comes back with a number, `work-2`). Typing the name
of a session that does not run as a **new** session never brings that one back on its own: imkr
asks — Enter starts an empty one and puts the old one into the archive, `r` brings the old one
back. The name of a running session gets a number instead (`work-2`).

```bash
imkr hive save work       # the running sessions as the hive `work`
imkr hive ls              # every hive with its sessions and age
imkr hive restore work    # start what of `work` does not run
imkr hive switch work     # only `work`: bring it back, end the rest (asks, naming them)
imkr hive rename work api
imkr hive rm api
```

Switching (`w` in `Ctrl+B H`) changes context, say from one customer to another: the hive comes
back, then every running session it does not have ends, on its machines too, and goes into
`last` as any ended session does. It asks first and names them, because work can end with them.

The hive you switched to, or saved last under a name, is the **active** one, marked `● active` in
`Ctrl+B H` and `●` in `imkr hive ls`. Switching saves it first, as it is at that moment, so going
from `kunde-a` to `kunde-b` and back loses nothing done in between.

Hives are saved pictures, not something that runs: sessions run on their own, whichever hive
they came from. Enter in `Ctrl+B H` brings a second hive's sessions in next to the running ones,
so two terminals can work in two hives at once; `w` is the hard switch that ends the rest.

`imkr save` and `imkr restore` are short for `hive save` and `hive restore`. Hives live in
`~/.local/state/imkr/saves/`, plain JSON, easy to copy or back up.

### Hives across machines

A hive is a map of every machine: saving it takes the sessions here and, through ssh, those of
every other machine known (see [Other machines](machines.md)); one that is off keeps what the hive had of it.
The hive is then given to every machine that answers, and every imkr fetches the hives of the
others once a minute, the newest of a name winning. So a hive saved on the laptop is there on
the desktop at home and on the server, and `last`, each machine's own ended sessions, stays
where it is.

Bringing it back works from any machine in it: this machine's missing sessions start here, the
other machines are made known, start their missing sessions if they answer, and show as
*offline* with their last sessions greyed out if they do not. Each of them learns of this
machine too, so a new one joins by restoring a hive. A machine in the hive that this one does
not know yet is only connected to if you agree: `imkr hive restore` and `imkr hive switch` ask
for each in a terminal. Without one, and from `Ctrl+B H`, it is left alone, and the result says
so: any paired machine can have brought the hive, and a name in it can stand for another host in
your `~/.ssh/config`.

```bash
imkr hive restore work --from workstation               # a new machine: fetch it from there first
imkr hive restore work --from workstation --take laptop # and bring the broken laptop's sessions here
imkr hosts                                               # the other machines this one shows
imkr hosts add desktop                                   # or forget one with `rm`
imkr hosts sync                                          # the latest release on all of them
imkr settings sync                                       # settings with all of them, what changed wins
imkr hosts tailnet                                       # the machines of your Tailscale network
```

Machines are told apart by `/etc/machine-id`, so two machines set up alike may share a hostname
(both `omarchy`, say); give each a `name` in its settings to tell them apart on screen too.

ssh between the machines has to work without a password (keys, an agent) and they have to reach
each other, e.g. over a VPN like NetBird or Tailscale; imkr only uses it.

## Templates

A template is what a new session starts with: its windows, their splits, the directories and
the commands typed into them. When there are templates, `Ctrl+B s n` asks for one after the
name, *empty* first. Each is a TOML file in `~/.config/imkr/templates/`:

```toml
title = "Coding"
root = "~/Development/{session}"   # {session} is the new session's name

[[window]]
name = "claude"
command = "<claude>"   # the agent as [agent_commands] starts it, see Agents

[[window]]
name = "terminal"
[[window.pane]]
command = "nvim"
[[window.pane]]
split = "right"   # or "down": of the pane before, or of pane `of = 1`, 2, …
size = 40         # percent the new pane gets
cwd = "src"       # relative to root
```

After the template, `Ctrl+B s n` asks for the session's directory: suggested is the template's
`root`, without one the directory of the focused pane. The directories that fit what is typed
are listed under it, on the machine the session starts on (another one through ssh): `↑`/`↓`
choose one, Tab takes it or completes like a shell, `Ctrl+W` goes up one; relative `cwd`s of the template start there. Commands are typed
into a fresh shell, so the shell stays when they end. A window that starts `claude` or `codex` asks first which
account it runs in, when more than one is logged in (Esc: the default); it starts as
`imkr account run claude:NAME -- <command>`. Templates come along to other machines
like plugins, and `~` is that machine's home. Missing directories are created on the
machine starting the session, including parent directories. If creation fails, the error
names the session and path; the session does not start in another directory. `/` stays
the filesystem root. `imkr new --start --dir PATH` also creates a missing session directory;
ordinary new panes require their explicit directory to exist.

```bash
imkr template save coding          # this session's windows, splits and agents as `coding`
imkr template ls
imkr template start coding api     # start session `api` from it, without a terminal
```

`template save` puts the directory the panes share into `root`, as `{session}` when it is
named like the session, and writes agents as their command; other programs are left out, as
the template should not run what happened to run.

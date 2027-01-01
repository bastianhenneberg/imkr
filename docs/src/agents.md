# Agents

Every pane running a coding agent shows what it is doing: `✢ working`, `◆ blocked` (it waits
for you), `◔ background` (its turn is over, but a job it started still runs), `✦ done`
(finished while you were elsewhere), `✓ idle` or `✗ failed` (its turn ended in an error: a used
up limit, a refused login, an API error; magenta, with the reason). A window
tab turns red when an agent there waits or failed, the bell rings, and `Ctrl+B a` takes you to it.
An agent counts as failed when its `StopFailure` hook says so, or, without hooks (Codex, or a
Claude Code before 2.1.78, which `imkr hooks --install` leaves the hook out for), when it
is quiet for 5 seconds with an error like „usage limit“ or „API Error“ at the bottom of its screen. You also get a desktop notification when an agent waits or finishes
while you look elsewhere or are detached: through `notify-send`, or as OSC 9 for terminals like
Ghostty and WezTerm, or not at all (setting `notifications = "system" | "terminal" | "off"`).

**Waiting in the background.** Claude Code can end its turn while a job it started still runs —
a shell with the tests, a monitor, a background agent — and takes it up by itself when the job
ends. Such an agent is not done and needs nothing from you: imkr shows it as `◔ background`, in
the working colour, dim, in the sidebar, the tabs, `imkr agents`, the phone and its API. It does
not count as waiting for you (only `◆ blocked` and open questions do), rings nothing and sorts
after the working ones. When the job ends and the agent works on, it is `✢ working` again —
even though no hook says so, its spinner does; when the job ends without a turn after it, the
agent is done (`✦` while you were elsewhere, with the notification). No hook tells about
background jobs, so imkr reads them where Claude Code shows them: its status row under the last
answer (`✻ Crunched for 3m 9s · done 3:25 PM · 1 shell, 6 monitors still running`) and its
footer (`⏵⏵ bypass permissions on · 2 background tasks`, also cut to a narrow pane:
`· 1 shell ·`), never what the agent or a command wrote. Codex has background terminals too, but
polls them within its turn and does not wake up for them, so it is never `background`;
`imkr wait --until background` waits for the state.

A desktop notification says what happened and to whom: the tool in the title (*Codex · finished
its turn*, *Claude · is waiting for your answer*, *Agent* when imkr does not know which), the
project, window and bee in the text — never the terminal title or a piece of the screen. Events
that come within a second for the same session and kind become one notification (*15 bees need
your attention*, each bee named in the text), questions and errors first. Agents on other
machines are announced by one imkr on this machine, not once per session you have open here.
A message that did not arrive in ten minutes gives one *message delivery delayed*, and an
`imkr update` does not repeat it.

imkr recognises claude, codex, opencode, aider, gemini, crush, goose, amp, cursor-agent, qwen,
kilo and pi. It guesses from their output and from questions on the screen. Other agents and
their questions go into the config (`extra_agents = ["my-agent"]`,
`question_phrases = ["Proceed now?"]`), and `imkr explain --pane N` says why a pane counts as
the agent it is, in its state, or as none. For exact states, let the agent report them with
hooks. For Claude Code:

```bash
imkr hooks --install    # puts them into ~/.claude, on every machine you run agents on
imkr hooks              # or just prints them for ~/.claude/settings.json
```

`--install` writes `~/.claude/hooks/imkr-agent-state.sh`, adds its hooks to
`~/.claude/settings.json` next to your other hooks (backed up as `settings.json.bak-imkr`, imkr's
own from before replaced), and works where `~/.cargo/bin` is only on interactive shells' PATH.
Waiting is reported both by permission requests and, for agents running with permissions
skipped, by the notification that a question waits. Agents started after it report their state.
Where pi is set up (`~/.pi/agent`), `--install` also puts an extension into its extensions that
reports pi's state the same way: working while it runs, done after its turn, waiting when an
error stays after pi's own retries.

Where Codex is set up (`$CODEX_HOME`, else `~/.codex`), `--install` also puts its hooks into
Codex's `hooks.json`, after the ones already there (backed up as `hooks.json.bak-imkr`). Codex
asks once to trust them („Hooks need review“, `t` trusts all). From then on Codex tells imkr its
state, its session — so a restart or an account switch picks up exactly this conversation, not
the newest one — and the prompts it took, so a message typed into it is confirmed, not only
typed. Its hooks also fetch the messages waiting for it, as Claude Code's do (see [How a message
reaches an agent](#how-a-message-reaches-an-agent)), so a Codex that is hardly ever idle still gets
them at the end of its turn. A Codex whose hooks were not trusted runs none of them and gets its
messages typed in once it is idle. Quiet alone is not idle there: with `tui.animations = false`
Codex writes nothing while an answer pauses, so imkr also looks whether its screen still offers
`esc to interrupt`, above its input line or in the status below it. While it does, messages wait;
if that lasts ten minutes, the sender is told. Checked with Codex 0.175.
Codex starts its session with the first prompt, so a Codex that was never asked anything has
none to resume.

Codex command/MCP approval dialogs and structured questions (`request_user_input`, including notes)
count as blocked while their live confirmation or submission controls are visible. This
also applies while Codex redraws a spinner, after navigating the dialog, or when an older
hook report still says working or idle. Old dialog text above the normal composer does
not count. This screen detection was checked with Codex 0.163.0, including narrow panes;
plain questions in an assistant's prose and other dialog layouts are not inferred from
question marks. Codex uses the same blocked styling and inbox entry as other agents.

Claude Code asks even with permissions skipped: a built-in safety check stops a command such as
`rm -f $P/*` (*Dangerous rm operation on possibly-empty variable path*, *Do you want to proceed?*)
and blocks it by itself after two minutes. Its permission hook says blocked, and the agent is
`◆ blocked` while the dialog shows. Once it is answered, or blocked by itself, no hook fires
until the agent's next tool starts, which can be minutes away while the command runs or it
thinks; imkr goes by its screen then: while its spinner runs right above its input line, which
the dialog replaces, and nothing on its screen asks, it is `● working`. A dialog that shows keeps
it blocked, spinner or not. `imkr explain` says so. Checked with Claude Code 2.1.341.

`Esc` takes a question of Claude Code or Codex away, and no hook says so. So imkr takes it for over
once the agent has been at rest for two and a half seconds: its input line in sight and empty, no
dialog there, no turn running and nothing typed into its pane in that time. Then it is no longer
blocked anywhere, in the sidebar, the inbox, `imkr agents`, on the phone and on other machines, and
messages that waited go in after five seconds of quiet. `imkr explain` says that it went by the
screen. The other way round a question the agent's hooks told of keeps it `◆ blocked` for as long as
its dialog is there, whatever a hook says after it: of two helper agents one asks and the other goes
on. Checked with Claude Code 2.1.233 and 2.1.358 and with Codex 0.175.

- With something written in its input line the agent stays blocked after `Esc`, until you send or
  empty that line. Claude Code and Codex hold a question back while you write, some without a word
  of it on the screen, and imkr cannot tell that from one that is over.
- A menu you open yourself, `/model` say, does not make the agent blocked. Messages wait all the same
  (`a menu or dialog is open there`) until it is closed: they would be taken for your choice.

The hooks call `imkr status working|blocked|idle|clear`, which knows its pane from
`$IMKR_PANE` and does nothing outside imkr. It reads the hook's JSON from stdin: a subagent
finishing does not mark the agent done, and the session id is kept to resume the agent later. The
transcript's path comes along too: imkr reads the model and context of the agent's last answer
from its end and shows them as `opus 5.5 · 300k` in `Ctrl+B A`, the inbox, `imkr agents` and,
for the focused agent, in the sidebar.

All Codex of one `CODEX_HOME` share a background server (seen with 0.175), and the hooks and the
commands a Codex runs are started by that server, with the environment of the Codex that started it
first: `IMKR_PANE` may name another pane. imkr therefore goes only by what is proven. A turn is a
pane's own if its prompt is, word for word, what was sent from that pane's input line, by hand or
by imkr, or what stands on the command line of its Codex (`codex "PROMPT"`). Hooks of that turn and
commands run in it then count for that pane.

Where nothing proves it, imkr does not guess. The hook reports nothing and fetches no messages;
the pane goes by its screen, as without hooks, and its messages are typed in when it is idle. What
would do or say something through imkr (`imkr msg`, `spawn`, `note` …) is refused, as it would
speak in another agent's name; a command that only reads (`imkr ls`, `agents`, `read ADDRESS` …)
goes on. This is the case for:

- the same text sent by hand or with `imkr send` in two panes at the same time (`imkr msg` names
  the pane in the message, so the same one to several is told apart);
- the same prompt on the command line of two Codex in one directory (`codex "PROMPT"`), until the
  next prompt;
- a turn no pane sent: `codex exec` run by a Codex, `codex queue`, the turn of a Codex that was
  closed, or left running for another session (`← for agents`);
- the rest of a turn in which something was chosen from a list, like that of `/model`: the list may
  have opened another session;
- a command that Codex makes another prompt of, like `/plan TEXT` and `/init`;
- a prompt typed by hand that imkr could not read whole in the input line, as it is longer than the
  input line shows: 600 characters are in a pane 80 columns wide, and too many in one of 40;
- a session here that does not answer within two seconds, or still runs imkr 0.21.228 or older: the
  same text may have been sent there. The refusal names it, and every Codex is known again with its
  next prompt after that;
- a Codex that runs outside imkr, or had its turn before `imkr update` from 0.21.228 or older: its
  next prompt is recognised again.

`codex --no-daemon` is the way out: it runs a Codex without the shared server, and its hooks and
commands have the right pane from the start. In Codex's sandbox its commands need imkr's hooks as well:
from in there it cannot be seen that no other Codex is meant.

Its limits:

- Without imkr's hooks for Codex (`imkr hooks --install`) no turn is known, so such commands are refused
  in every Codex with the shared server.
- In Codex's sandbox imkr is reached only with network access.
- imkr does not see what is sent outside it, and not always what an input line holds: where the prompt
  of such a Codex is at the same moment word for word what a pane sent, the turn counts for that
  pane.
- An environment changed on purpose, with another `IMKR_PANE` or `IMKR_SOCKET`, is left as it is.
- A command that runs without any of imkr's variables, as Codex or the command took them out of its
  environment, still counts as the user's, as one typed in a plain terminal does.
- Two imkr worlds (another `XDG_STATE_HOME`, say) should not share one `CODEX_HOME`: what imkr keeps in
  files, like the question board, may be written in the world of the Codex that started the server.

An agent started by the pane's agent — a `codex exec` run by Claude Code, say — inherits
`$IMKR_PANE`, and its hooks call `imkr status` for that pane too. They change nothing there: imkr
compares the agent the hook speaks for (`--agent`, which Codex's hooks pass; Claude Code's name
their event and pass none) with the one running in the pane, and drops the report of another, so
the pane keeps its session, state and messages. A hook that does not say which agent it is, like
pi's extension, is taken as before.

What an agent says it is doing shows under it in the sidebar, after it in `Ctrl+B A` and in
`imkr agents`, on every machine: the title it gives its terminal. Claude Code keeps a short
summary of its task there; spinners in front are cut off, and a title that only names the
program is left out.

Scripts and agents can drive imkr too:

```bash
imkr list [--json]                        # panes with program, state and directory
imkr send --pane 3 "run the tests"        # type into a pane, then Enter
imkr new --window 2 -- claude --resume    # start a command in a new pane
imkr new --float                          # a floating shell
imkr -s api new --start --window 0 -- claude
                                          # a session of its own for an agent
imkr rename "tests"                       # name the pane this runs in
imkr wait --pane 3 --until ready          # wait until an agent is idle or done
imkr read --pane 3 --lines 20             # what it wrote last
imkr rename --window 2 api                # name a window
imkr notify "tests are green"             # a notification, titled after this pane
imkr notify --title build "done in 42 s"  # with a title of its own
```

`send` refuses, typing nothing, when something unsent already stands in the pane's input
line, and quotes the start of it: its Enter would send that text along. Imagine an `/exit`
or a `git push --force` somebody left in an agent's line, set off by the next instruction
sent to it. For two seconds after keys went in without Enter it refuses as well: the
program may not have drawn them yet. `send --append` types after it as `send` used to.

`send --clear` throws the line away without sending anything (with text: then sends it) —
but only a line imkr typed in itself, with nobody typing into the pane after it: a message
whose Enter was swallowed, say. A line written by hand, or one imkr cannot show it filled
(it knows only while it runs, not over a restart or `imkr update`), stays where it is and
`send` says what stands there: it may be a person's work, which was never stored anywhere.
Whoever typed it deletes it in the pane.

imkr can see the input line of Claude Code, also with a session's name in it or a status line of
yours under it, of Codex, and of a shell that marks the end of
its prompt (OSC 133 `B`, which imkr's own shell integration sends since 0.21.140). Where it
cannot — pi, vim, a shell without such marks — `send` refuses as well: it cannot know what
stands there, and in a shell its Enter would run it. `--append` types anyway.

A menu or a dialog takes keys, not text: `send --key` types named ones, one after the other
(`imkr send --pane 3 --key down,down,enter`): `up down left right enter esc tab shift-tab
space home end pageup pagedown` and the digits.

What asks for rights — whether to trust a folder (Claude Code, Codex), a conversation of
another login, a command or tool to allow — is the user's to answer, never an agent's. While
a pane shows one, `send` types nothing, not with `--append` and not with `--key`, and says
so; the same goes for `imkr run`, the tmux shim and `imkr spawn`'s first message. Only the
user's own ways in type there: the pane itself, the web page and an answer on the board.
That holds on another machine too: there the board and the web page reach the pane over
ssh with `send --for-the-user`, an option refused from inside a pane.
`imkr spawn` carries the trust its starter's account has in the folder over to the bee's
account before the bee starts, so a bee in another account than its keeper's does not stop
at the question; a folder its starter never trusted it leaves to the user.

Every `send` is listed in `imkr mail` with who typed it, also the refused and cleared ones.
The sender is what the sender says about itself: attribution, not proof. It tells a mix-up
apart, not a lie.

`notify` goes out the way the settings say (a desktop notification through `notify-send`,
OSC 9 to the terminal, or none) and shows up in the control bar as well.

`--start` starts the session first if it does not run yet, which is how an agent gives another
one a session of its own. Together with `--window 0` the command then takes the place of the
empty shell a new session starts with: one window, one pane, the agent in it, reachable as
`session/0` (it is typed into that shell, which waits under it). Without `--window` the command gets a pane of its own beside
the empty shell (`session/1`), as `new` does in any session. In a session that already runs,
`--window 0` opens a window of its own as before.

### Sessions started for an agent

An agent that opens a session for each of its workers leaves a mark on them, so that a list of
twelve sessions still says which belongs to whom:

```bash
imkr -s api new --start --window 0 --by laptop:imker/0 -- claude
imkr agents --all --by laptop:imker/0     # only the agents in sessions started for that pane
```

Typed **in** a pane, `--start` sets it by itself: the session is marked as started for the pane
the command ran in (`machine:session/pane`), and `--by` is only needed to name another one. A
`new` in a session that already runs marks nothing — the session somebody works in is not its
own agent's errand.

The mark belongs to the session and lives in its saved layout: it survives a restart, a crash,
`imkr revive` and `imkr update`. Everywhere sessions are listed as a tree — the sidebar,
`Ctrl+B S`, the phone app — a session started for another sits under it; `imkr ls` and
`imkr ls --json` (`by`) name who started it:

```text
Sessions
├ imker
│ ├ api                 1
│ └ web                 1
└ nightly
    by laptop:imker/0 — gone
```

**When the orchestrator's session is renamed** (`imkr rename-session`), its workers follow: the
sessions running on its machine, and the layouts kept there of those that do not run (stopped,
closed, archived, in a hive), now name the new name. Its panes still have the old name in their
environment — a running shell's cannot change — and imkr reads it as the new one while the
renamed session runs, so a worker started from there afterwards, and a message sent from there,
name the new one too; a keeper takes its folder of bees along. Workers on other machines keep
the old name. To put a running session under another one, or none:

```bash
imkr -s api set-parent laptop:imker/0
imkr -s api set-parent --none
```

A keeper's session (`⚑`) always heads its own tree, also when another keeper started it: its
bees sit under it, and the line under its name still says who started it — for messages and the
report when it is done, not for its place.

Across machines as well: a worker on another machine than its orchestrator leaves its own
machine's group and sits under the orchestrator, with its machine after its name, its state
and its dots as anywhere else. It is listed there only, not a second time in its own group;
Enter or a click goes there as before.

```text
⌂ laptop
└ ⚑ imker
  └ brain-waechter · workstation  1
    └ enkel · workstation         1
⇄ workstation
└ solo
```

When the orchestrator cannot be seen — gone, or its machine does not answer — the worker stays
in its own machine's group and names it underneath. `Ctrl+B O` shows the same tree with the
messages between them.

**When the orchestrator is gone** — its pane closed, its session ended — the session says
`— gone` and goes back to the top level. It keeps running: the mark says who asked for the
work, not who is allowed to live. A machine that cannot be reached says nothing either way,
so a laptop that is off does not make its workers look orphaned.

### Several accounts, and the freest one when one is used up

One machine, several Claude Code and Codex subscriptions, and providers Claude Code reaches by
address and key (OpenRouter, a local Ollama). Each account is an environment the agent starts
with: a subscription gets a directory of its own (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`) holding only
its login, and everything else links to `~/.claude` or `~/.codex`, settings, hooks, skills, MCP
servers and the conversations. So a conversation goes on in another account where it stopped.
`~/.claude` itself is what they all share; with a login of its own it shows as `~/.claude` too.

```bash
imkr account add claude privat          # logs it in: Claude Code starts in it, /login, /exit
imkr account add codex work             # `codex login` in it
echo "$KEY" | imkr account add claude router --url https://openrouter.ai/api \
                                             --model qwen/qwen3-coder --token-stdin
imkr account add claude local --url http://localhost:11434 --token ollama --model qwen3-coder
imkr account                            # every account, in the order to fall back in
imkr account use privat                 # new shells of this session start in it
imkr account switch privat --pane 3     # restarts the agent in pane 3 in it, same conversation
imkr account run privat -- claude       # one command in it
imkr account sync                       # share what is new in ~/.claude, MCP servers again
imkr account default alice          # marks it as the standard: new shells start in it
imkr account rename acme info        # running agents go on: the old directory links to the new
imkr account rename info acme        # and back: an old link there gives way
```

Every account has the name you gave it, whoever is logged in to it: the list shows the name
first and the login beside it, also when it is logged out (*logged out (was bob@…)*, with the
`imkr account login` that logs it in again). Commands take that name only; a login name that is
no account's says which account it is in (*info is logged in to account acme*).
`(standard)` is a mark you set with `imkr account default NAME` on any account, logged in or
not; it stays there while its login is gone, and the list says where new agents start
meanwhile. Without a mark, `~/.claude` is the standard. A pane keeps the account
it started in, also when the default changes later. `imkr settings sync` brings the list of accounts to the other
machines, without logins: log in there once with `imkr account login NAME`.

Every agent's frame says what it runs on, after its state: `claude ✢ working · alice · opus 5.5`
(the subscription by its address before the @, then the model), or `· Ollama · qwen3-coder` for a
provider. The account named there, in `imkr list` and `imkr agents` and to the Wabe is the one
the agent's own process runs in, by its `CLAUDE_CONFIG_DIR` or `CODEX_HOME`: an agent started by
hand in another account (`imkr account run`, plain `claude` after a switch) is named in that one.

`Ctrl+B k` starts an agent and asks which account it runs in: every account of Claude Code and
Codex (those installed), logged out ones marked, the default selected; Enter or its number starts
it. With only one account logged in, it starts right away. It starts in the focused pane, or in a
new pane beside it when a program runs there; `p` in the list switches to a new window instead
(until imkr ends). `new_agent_in = "window"` in the config makes the new window the default. What it starts
is `[agent_commands]` in the config, else the agent's name:

```toml
[agent_commands]
claude = "claude --dangerously-skip-permissions --chrome"
```

The same command starts wherever an agent is written as a placeholder: `<claude>` in a session
template, in `imkr new -- '<claude>' …` and `imkr worktree NAME -- '<codex>'`, and in
`imkr fleet --agent claude`. `<agent>` stands for `default_agent` (`claude` unless the config
says otherwise), and `<claude@work>` starts it in the account `claude:work` right away instead of
asking. Each machine fills in its own `[agent_commands]`, and a template saved from a running
session writes its agents this way.

`Ctrl+B s c` lists them: Enter puts the focused agent into the chosen account, `u` new shells of
this session, `d` makes it the standard of this machine (like `imkr account default`), handy
when an account is used up for the week: new shells in every session start in the other one.
Each account also shows how full its week is where that was measured in the last ten minutes,
so the list says what it costs to pick one. Switching ends the focused agent. Choosing another
account of the same agent resumes its conversation; choosing another agent (Claude ↔ Codex)
saves a local handoff before ending the source, then starts the target with its configured
`[agent_commands]` command and a short instruction to read it. A conversation ID is never
passed between agents. In a shell, Enter chooses the account for new shells.
A same-agent restart is typed into
its shell as `imkr account run claude:privat -- claude --resume <id>`, so no key shows on the
screen; the session id comes from the hooks.

The handoff lives in `<state>/handoffs/<id>/` (`~/.local/state/imkr/handoffs/` by default):
`source.jsonl` is the complete local transcript snapshot; `handoff.md` contains a bounded
extraction of the first user message, recent compaction summaries and the last 24 readable
messages, plus identity, working directory, branch/HEAD/status references, keeper status and directory,
notes and pending mail. Directories are private (0700), files 0600. imkr writes and syncs
the package before stopping the source. It needs no source-model call, available tokens or
summary request. Both handoff starts and native resumes explicitly enter the source
process's captured working directory, even when its waiting shell stayed elsewhere.
An unavailable directory refuses the switch before termination; if it disappears during
the restart, the target refuses to launch and prints an error instead of using the shell's directory. The target can read the full snapshot when the extraction is insufficient.
It follows current permission rules: historical transcript and tool text grant no approvals.

For Codex without hooks, imkr looks for an open transcript in the foreground process tree,
checks its session metadata and working directory, and uses the source process's `CODEX_HOME`.
An exact hook/session identity can also locate the file. For an existing managed
Codex with no mapped rollout FD, read its local `/status` (no model turn or tokens),
then pass that full UUID explicitly with `account switch ... --source-session UUID`.
It must agree with any recorded hook ID and identify exactly one readable source
transcript with matching metadata and source CWD. Wrong IDs, missing saved history
(including fresh zero-turn sessions), mismatches and ambiguity refuse before SIGTERM.
imkr never types `/status` automatically and never searches by newest file/CWD alone. A matching working directory alone,
the newest unrelated session and an ambiguous `--last` are insufficient. If the transcript
cannot be identified or read, or persistence fails, the switch refuses and keeps the source
running. A draft or an unsent message still holds a requested switch back; pending mailbox
messages keep their existing delivery guards. Same-agent account changes keep native resume;
Codex without an exact resume identity refuses instead of guessing. Both native resume
and cross-agent starts retain the configured `[agent_commands]` flags, including policy
flags such as Codex `--yolo` or Claude `--dangerously-skip-permissions`; changing the
configuration alone does not restart running agents.

Work-managed/shared-daemon Codex can hold its rollout outside the foreground process tree.
Without an exact hook/session identity or an explicitly supplied `/status` UUID this
case is deliberately blocked. `/status` is a local UI identity source, not a machine
protocol implemented by imkr. `--no-daemon` is optional launch configuration, never
globally forced; a zero-turn session still may have no JSONL to hand off. Local Codex
CLI/PTY probes do not establish a full paid-model managed 0.166 round trip.

For a reviewed current briefing, use `imkr account switch codex:work --pane 3 --brief
/absolute/path/SUMMARY.md`. The CLI resolves relative paths on the host where it runs;
the target-host server reads the selected UTF-8 text and copies it as private `brief.md`
inside the same durable package **before ending the source**. Missing, unreadable or
empty briefs refuse the switch. The first target prompt says to read this saved brief
first and reconcile it with the historical handoff before any task actions; superseded
historical tasks must not be resumed. The original brief can disappear after saving. Relative references inside it keep their
original reference directory (the canonical selected file's parent, including for symlinks).
The first prompt names that directory and grants target access to it separately from the
new snapshot; it must be treated as read-only evidence. References such as
`source/transcript.jsonl` are never reinterpreted as the new snapshot's `source.jsonl`.
If cited sources are unavailable, the target must stop and report the missing evidence.
The selected brief supplies current context, while historical tool text still grants no
permissions. The public `91fd2ca` server rejects the new switch request entirely; there is no
legacy fallback that drops handoff options. No wire compatibility with unreleased
handoff prototypes is promised.

With the same agent, `--brief` preserves native resume and adds the brief-first prompt.
Without `--brief`, UI and CLI switches retain their usual automatic behavior. There is no
automatic discovery of recovery summaries. A brief can require a known worktree for
subsequent actions: the startup CWD remains the captured source-process directory, not
a guessed directory from historical tool calls. Override it explicitly with
`--dir /absolute/proven/worktree` when the source process stayed in a main tree. Both
options can be combined, and `--dir` also works without a brief. The selected existing
directory must be searchable before termination; imkr creates no directories. A startup
race refuses the target instead of falling back to the shell directory. Source and target
CWDs remain distinct in the package metadata; Codex also receives `--cd` so native resume
uses the selected workspace. A real recovery must select its checked summary explicitly
and retain its restrictions on production changes.

The confirmation is short: *Handoff saved, starting codex …*. Scripts can use
`imkr account switch codex:work --pane 3 --json` to receive the durable `handoff` path
(`null` for native resume without a selected brief); `brief` is the saved brief path or `null`. This is a partial local extraction, not a promise of identical
model context. Only Claude and Codex transcript formats are supported; Ollama or OpenRouter
remain backends of their configured agent, and do not determine its type.

When an agent says its account is used up ("5-hour limit reached ∙ resets 7pm", "You've hit your
weekly limit ∙ resets Nov 5, 4am", Codex: "You've hit your usage limit"), imkr notes that account as used up until then and, as *Account used up*
in the settings says, tells you which account to go on in (`ask`, the default), moves the agent
there by itself (`auto`), or does nothing (`off`). `Ctrl+B s U` steps those three without the
settings menu. Accounts and keys live in `~/.local/state/imkr/accounts/` (0600).

Which account that is, it measures: of those logged in and not used up, the one with most of
its **week** left. The week is the scarce window — it comes back in days, the five hours in
hours — so the week decides and the five hours only break a tie. An account that has actually
hit a limit is no candidate at all, it is noted as used up until it resets; so a half-spent
five-hour window says nothing worse than *this one may stop again later today*.

The numbers are the ones below, asked of Anthropic per account and kept for two minutes, so a
decision is quick without being stale. Asking takes a moment, and an agent at its limit has
stopped anyway; after 25 seconds without an answer — a machine offline, say — the next account
in the list takes over, as it always did, and so it does when there are no numbers at all. The
message names both accounts: *account bob (88 % week) used up until today 19:00: restarts
claude in department (12 % week), same conversation*.

A switch is a **restart**: the environment of a running process cannot be changed from outside,
so the agent is ended and started again with the other account's environment, picking its
conversation up again. That is why imkr looks first whether there is a conversation to pick up:
an agent that has not saved one yet — a session that just started — is **left alone** instead,
with a message saying so, because restarting it would end it for nothing. And when picking it
up fails even though one was saved, imkr says that too (*the restart in department found no
conversation — the agent is gone*) instead of leaving a quiet, empty pane behind.

A restart also empties the input line, and that line lives nowhere else — not in the transcript,
not in the mailbox, which imkr took the message out of in order to type it in. So a switch asked
for by hand is refused while something unsent stands there, whether it is a message the agent has
not taken yet or a line somebody began: *a message is typed in pane 0 and not taken yet: a switch
restarts claude and would throw it away*. The automatic fallback waits for it instead, and after a
minute switches anyway and says to send the message again — the agent sits at its limit and will
never take it, and a standstill nobody sees is no better than the loss.

`Ctrl+B s C` does the same on demand: the agent in the focused pane moves to the freest account
right away, in the same conversation, whether or not anything is used up. It is the key the
`ask` message points at — in *that* pane, which the message names in front, since the key goes
by the focus — and the one to press when an account is nearly full and you would rather not
wait for the limit.

The freest account is only a suggestion. The `ask` message says the way to the others in the same
line, *Ctrl+B s c to choose another account* (#9136): that list shows every account with what it
has used, and Enter restarts the focused agent there, in its own conversation. If that cannot be
done (nothing saved yet, an unsent line), the list says why instead of doing nothing.

#### Before the limit, not at it

Waiting for the limit message means the agent has already stopped mid-work. So imkr also looks
ahead, from a **threshold**: `account_switch_at = 95` in `~/.config/imkr/config.toml`, in the
settings (`Ctrl+B ,`) *Account nearly used up: switch before, from*, 95 % unless set, 0 switches
it off. `imkr account ls` names the value and what it does on this machine in its last line.
When the account of a **resting** agent (idle or done) has used that much of its week or of its
five hours, the agent moves to the
freest account that is below that in every window. The numbers are measured every five minutes
while an agent of Claude or Codex rests, for all sessions of the machine together, and only the
limits are asked (not the tokens). It goes the same way as the switch at the limit, a restart in
the same conversation, with the same checks: an agent that is working or asking something is not
moved, one with nothing saved yet is left alone *before* anything is ended, and an unsent line
holds the switch back. *Account used up* decides here too: `auto` moves, `ask` names the account
for `Ctrl+B s C`, `off` does neither. When no other account is below the threshold, the agent
stays where it is and imkr says so once: *claude in bob is at 96 % 5h, and no other account
is below 95 % — it stays there*. The setting steps through 80, 90, 95, 98 % and off
(`account_switch_at = 95` in the config, 0 = off).

New agents start where there is room: `imkr spawn` and `imkr keeper` without `--account` take
the freest logged-in account of the default agent that is **below the threshold in every
window** (by the measured numbers, at most ten minutes old, otherwise measured first), the
default on a tie or without numbers, and say which and why: *claude starts in department (12 %
week): freer than the default bob (88 % week)*. An account freest by its week but at 97 % of
its five hours is passed over — the bee would be moved again after its first turn. Only when
every account has reached the threshold does the bee start in the freest of them anyway, and the
line says so.

Limits belong to the subscription, not to the account's name. `imkr account` shows who each one
is logged in as, and `add` and `login` warn when an account is logged in to a subscription that
has one already; nothing is removed for it. One used up counts for every account of the same
subscription, so falling back never lands in the same limit.

A login Claude Code has emptied, because the server refused its refresh token, shows as
*logged out*. Such an account is no subscription: it is not counted twice and not fallen back
to. A pane whose account is logged out starts in the default when it comes back. `~/.claude`
without a login of its own is not listed.

Logging in changes exactly the account named, never another one. Who logs in is decided by the
browser: Claude Code's `/login` signs in whoever claude.ai is signed in as there. So
`imkr account login` says beforehand who the account was, and afterwards when it is someone
else now, or when another account has the same login (two places with one login can log each
other out).

All agents of one account read the same login file. A `/login` inside one of them changes the
account of all of them, to whoever the browser was signed in as, and Claude Code then stops in
each with *This session belongs to another account*. imkr cannot prevent that, but it notices:
when the login of an account changes to another person, it says so with the panes it hit. To move
one agent to another account, use `Ctrl+B s c` or `imkr account switch`: that restarts only this
agent in the other account. Each account keeps its own list of trusted folders: a switch carries
the trust in exactly the agent's folder over from the account it comes from, when that one trusts
it, so the restarted agent does not stop at Claude Code's trust question. Where it still asks
(a folder the old account did not trust either), imkr says why.

A conversation resumed in another account stopped at Claude Code's „This session belongs to another
account“ (#11110), at every switch and in every bee. Before Claude Code starts in an account, imkr
answers it ahead for all your own Claude accounts — Claude Code's own „Continue, and don't ask again“,
stored in the account's `.claude.json` as `approvedAccountMoves`. Nothing else of the file changes.

A limit reset more than a week ahead is no reset (an old line read after its day), and is not
noted.

A Claude login lasts about 30 days from `/login`; Claude Code renewing its key does not move
that end. So imkr says it ahead: three days before, `imkr account` and the account lists show
*login ends …*, and one imkr on the machine sends a notification once, as it does when a login
is logged out, each with the `imkr account login` that logs it in again.

#### How much each account has used

`Ctrl+B s u` shows every account with its plan and limit windows, a bar each, yellow from 80 %
and red from 95 %, with when each resets; `imkr account usage` prints the same, `--json` too.
Every such overview also keeps its numbers for the account list and for falling back, where
they are what decides which account is freest.

```text
Claude
  alice (standard)  Max 20x   5h          █░░░░░░░░░  14 %  resets today 21:00
                                  week        ████░░░░░░  40 %  resets 22.10. 05:00
  department            Max 20x   5h          ░░░░░░░░░░   0 %  resets today 21:59
Codex
  alice (standard)            week        ░░░░░░░░░░   0 %  resets 21.10. 13:19
Tokens
  Claude   5h    1.8 M   7 days   21.7 M
```

Claude's numbers are those of Claude Code's `/usage`, asked of Anthropic with the account's
login. Its access key lasts some hours and Claude Code renews it with the login (which lasts
weeks) when it runs. For an account not used for a while, the overview has Claude Code renew it:
one word from Haiku, without history, tools or MCP servers, a tiny request. imkr never renews it
itself, as that replaces the login, and does not while a Claude runs in that account. Codex notes its limits in its own logs
with every answer: they are as of its last run. Tokens count per agent, not per account, as all
accounts share the conversations; cache reads are left out. A local Ollama has no limit.

### Agents talking to each other

Agents in imkr can find, read and message each other, on this machine and on the others:

```bash
imkr agents --all                                  # every agent with its address
imkr msg server:api/claude "The API returns 409 on duplicates now, please update the client."
imkr msg --wait api/3 "Which port does the dev server use?"   # waits, prints its answer
imkr msg server:api/claude < handover.md                       # a long text from stdin
```

An address is `machine:session/pane`; in the own session a pane number, name or program is
enough. Each message says who sent it and how to answer. `imkr skill` prints the guide for
agents, `imkr skill --install` puts it into Claude Code's skills, so the agents use it on their
own. `imkr read server:api/3` shows another agent's screen, on any machine.

**`--wait` waits for the answer.** It is over when the agent has ended the turn it worked on the
message in, and jobs it left running in the background are waited for too. stdout is the answer
alone, whole, as it stands in the agent's conversation (Claude Code and Codex); of any other agent
it is what the screen shows. Everything else goes to stderr, so a script can use it:

| Exit code | What happened | stdout |
|---|---|---|
| 0 | the agent is done | its answer |
| 1 | it failed or ended, you stopped it (Esc), the message did not arrive, no agent is there, or 30 minutes passed | nothing |
| 2 | it asks something and waits for you | the question |

On another machine it is the same, over ssh. If that connection breaks while waiting, `imkr msg`
says that the message is there and does not send it again. A message that is still queued goes on
being waited for, also when it is overdue; if `imkr msg` gives up first, it says so: sent again, it
would come twice. A message that went into the outbox, to a contact or onto a keeper's board has no
answer to wait for: exit 1, and the reason on stderr.

### How a message reaches an agent

**Claude Code and Codex with imkr's hooks get it without anything being typed.** The hooks
`imkr hooks --install` puts in fetch the waiting messages: at the end of a turn (`Stop`) they go
to the agent as the reason not to stop yet, so it works on them straight away, in the same turn,
and with every prompt you send (`UserPromptSubmit`) they ride along beside it. Several messages
go together, in the order they were sent. Codex shows it as „Blocked by hook“ with the messages
below; that is the hand-over, not an error. Its input line stays yours — you can
write there in peace while messages come in. Nothing is typed twice: what a hook has fetched is
out of the mailbox.

**Every other agent gets it typed in**, once it is idle, one at a time, and never into a
question it asks, which stays yours. Claude Code without the hooks gets it while it works too:
it shows it as a queued message and reads it at its next step, so a long task does not hold it
back.

**Either way, nothing is typed into a line you began.** While a line stands unsent in a pane,
every message for it waits: typing one in would land in the middle of what you write, and the
Enter after it would send the lot. Your Enter, Esc or Ctrl+C releases them.

**And to Claude Code and Codex nothing is typed unless their input line is in sight.** In a menu, in
the transcript view or in a pane too low to show that line nobody can tell what an Enter does, a
question may stand there. Messages wait (`its input line is not in sight`) until the line is back or
a hook fetches them. Of other agents imkr does not know the input line, so theirs do not wait for it.
They wait as well while you look at one of Claude Code's helpers: what is typed there goes to the
helper.

**And imkr makes sure the Enter arrived.** A program that is still starting up can swallow the
Enter after a paste; the text then stands in its input line and the agent sits idle with work it
never began. If the agent has not said it took the line within two seconds and what was typed is
still on the screen, Enter goes once more. Where imkr sees that line for sure — it stands in the
framed input line the agent draws, not in its transcript, and the agent reports its turns
through its hooks (Claude Code) — Enter goes on, at 2, 6, 14 and 30 seconds after the first,
until the agent takes it: one that is still busy starting under load lost the Enter and the one
retry with it (#1814). Never into a pane you have touched since — there it would send what you
are writing.

**And what a hook already fetched is not lost when its agent is ended.** Fetching takes the
message out of the mailbox — that is what makes delivery exactly once — so for a moment the
agent is the only place it exists. If somebody ends that agent before it has acted on it (an
account switch, a session that ends), the message goes back and is delivered again, in order,
and says so rather than reappearing quietly:

```
10:31  ↻ pane 0 gets it again: its agent was restarted in another account first
```

Once the agent has reported anything at all after the hand-over, it is on its own and nothing
goes back — so a normal restart does not deliver anything twice.

**And nothing goes into a pane whose agent is restarting.** From the moment an agent is ended
to start again in another account until the new one answers, the pane has no agent at all —
the bare shell is in front, and a message typed there is eaten by the shell. Messages wait for
the new agent instead, and say so: `waits: its agent is restarting in another account`.

**And nothing goes into a pane whose program does not read.** A program that is stopped or hung
takes no input; what was typed into its pane waits for it, up to 16 MiB. While anything waits
there, messages for that pane stay in the mailbox (`waits: the pane does not read its input`) and
go in once it reads again, in order. A program that never reads again does not hold up the rest of
the session: every other pane, client and command goes on.

**And nothing is ever typed on top of it.** While a message imkr typed is still standing in an
agent's input line unsent, the next one waits. Otherwise it would be appended to the first and
the Enter would send both as a single prompt, headed by the older message — the agent then reads
that one again and the new one is buried. What counts as sent is the agent's own word (its
`UserPromptSubmit` hook), not what the screen looks like: an agent redraws its input line either
way, and once it has sent the text it stands in the transcript, which looks the same from
outside. A message held this way says so, in `imkr msg`'s answer and in the message pane.

**Typed in is not arrived, and imkr no longer pretends it is.** A message is only confirmed when
the agent itself submits a prompt that *carries* it. That the agent submitted *something* proves
nothing: any other prompt counts too. Claude Code resumes after a restart with "Continue from
where you left off.", which says "a prompt went off" while carrying none of your message — and a
restart is exactly when a message typed into the input line is lost, because the line goes with
the old process. So imkr compares what the agent took against what it typed, and until that
matches, the message counts as typed in and not confirmed:

```
10:14  ← claude@workstation:ai-brain/0 (for pane 0)  Take route (b), not (a). This is binding.
10:14  ⤸ pane 0: typed in, not confirmed yet
10:15  ✓ pane 0 took it, by its own word
```

**And a message that does not arrive says so.** Waiting is fine — an agent's own `Stop` hook may
take minutes to come, and that is normal. Waiting in silence is not. After ten minutes without
arriving, imkr says so: a line in the message pane and in `Ctrl+B O`, and the same notification
a waiting question sends. It is never typed in after all — typing is what loses a message.

```
10:24  ⚠ pane 0 has NOT got it: it was typed in but its agent never took it
```

**The sender is told, wherever they are.** The notice also goes to the session the message
came from — on this machine over its socket, on another over ssh — so it reaches the keeper
who is waiting for an answer and not only the session that did not get it:

```
10:24  ⚠ your message from pane 0 to workstation:bee/0 has NOT arrived: it was typed in
          but its agent never took it
```

It is a notice, never a message: a message would queue behind the very one it is about. And
if the sender cannot be reached, the note on the receiving side still stands — `imkr mail
ADDRESS` and `imkr msg --confirm` read that one.

Scripts can ask for the proof instead of reading for it:

```bash
imkr msg api/claude --confirm "Take route (b)."   # waits for the agent's own word,
                                                  # exits non-zero if it never comes
```

Why this matters: a receipt that promises a delivery which never happened is worse than one that
fails. On 3 November 2026 two decisions of the user's vanished on their way to a bee. One was
typed into its input line and thrown away five seconds later, when an account switch restarted
the agent. The bee waited instead of asking, because nothing told it anything was missing — and
the sender had been told the message was on its way.

That restart was only found *after* this check was built, and it is the argument for asking the
agent rather than reasoning about it: the check does not need to know what can go wrong. A
resume prompt carries none of your message, so nothing is confirmed, so the notice goes out —
the same as for a swallowed Enter, a crash, or whatever comes next. This holds from a fresh
agent's first message on: a long briefing, which Claude Code shows as `[Pasted text #1 +9 lines]`,
is watched as soon as the agent's hooks have reported its start.

**A crash loses no message.** What has not arrived is written down in `mail/<ID>.json` beside the
session's saved layout, readable by you only: what waits, what a hook fetched without its agent
having shown it, what was typed in and not taken, and the bees on a keeper's board. `imkr msg`
gives its receipt after that. When the server is started again after a crash or a `kill -9`,
each of these messages goes to its agent once that is resumed and ready, and the
message pane says that it goes again and why:

```
10:31  ↻ pane 0 gets it again: imkr's server stopped before its agent showed it had it
```

An agent may then read a message twice, when it had it and the server died before hearing so. If
imkr cannot write the file, `imkr msg` says so with the receipt. A power cut can still lose the
latest ones, as the file is not forced to the disk.

**Closing on purpose tells the sender.** When a pane is closed, or its window moves to another
session, with a message still open, the sender is told at once that it has not arrived. The same
goes for a session that is ended; its messages stay with it and go again if it is brought back
(`imkr revive`). `imkr forget` deletes them.

A message says who sent it, and the header comes from imkr: a message from a pane names that pane. From
inside a pane imkr refuses `--from "the user …"`, so an agent does not write to another one as you; other
words that are no address come with the pane's own behind them, `bee api-fix (claude@laptop:api/0)`. A
paired machine speaks only for its agents and the user at that machine, also when it leaves `--from` out
([more](machines.md)). The same goes for what it kept in its outbox for this one: whatever it says, a
user's word in it is that of the user there, under the name you reach the machine by here (`imkr hosts`).
If this machine has that name too, it is not delivered. Nor is it if another machine has or had that name,
unless `~/.ssh/config` says where that host is, or it is still at the address you paired it at: after
installing a machine anew, take the old one out (`imkr hosts rm`) and pair it again. `imkr mail` then shows
the message with the reason, and its sender is told. This is a guard rail, not a wall: every
program of your account can leave the variables of its pane or talk to imkr's socket itself.

### The message pane

`imkr mail` shows what a session's messages did: what came in and went out, what still waits and
why, and what reached its agent — typed into it, or fetched by its own hook.

```bash
imkr mail                        # the messages of this session
imkr mail --follow               # and keep showing them, live
imkr mail --follow 0             # only pane 0
imkr mail --json server:api/3    # for programs, on any machine
```

```
messages of laptop:keeper
17:55  ← laptop:imker/0 (for pane 0)  look at the login bug please
17:55  ⏳ pane 0 waits: you are typing
          ⏳ pane 0 waits (you are typing): look at the login bug please
17:56  ✓ pane 0 got it through its own hook
          nothing waiting
```

A keeper starts one beside its agent (`imkr keeper`), so the agent's input line is yours alone
and the messages have a place of their own.

`you are typing` is said when a key went into the pane and was not followed by Enter. Where imkr
can read the agent's input line (Claude Code, Codex), the screen has the last word: a line seen
empty holds nothing back, whatever key came before, and only text standing there does. An agent
that sits idle fires no hook of its own, so its messages are typed in, the oldest first and the
next only once it took that one, however many wait.


Answers find their way back without every machine reaching every other: a server needs no ssh
to your laptop. A message for a machine out of reach waits in the sender's outbox (`imkr
outbox`), and the machine it is for picks it up when it next asks that one, every 5 seconds
while its imkr runs, so a laptop that was offline gets it later. If it cannot be delivered there, say
because the pane is gone, it comes back: `imkr outbox` shows it with the reason for a week, and the pane
it is from, or else every session of the sender's machine, says so. A sender with an imkr up to 0.21.228
is not told.

### What an agent and its user said

`imkr conversation` reads the conversation from the agent's own transcript (Claude Code and Codex
name it through their hooks) instead of the screen: what was asked and by whom, what the agent said,
each tool it used with its state and result, the files it changed, what it waits for, and its
latest answer, however narrow the pane.

```bash
imkr conversation api/claude             # its latest part, as text
imkr conversation api/claude --follow    # and what comes next
imkr conversation server:api/3 --json    # for programs, on any machine
```

With `--json` the answer is one object:

```
{"pane": 3, "agent": "claude", "state": "working", "source": "transcript",
 "meta": {"model": "claude-opus-5-5", "context": 120000}, "asks": {…},
 "id": "…", "fresh": true, "cursor": "…", "more": false, "older": true,
 "turn": {…}, "answer": {"entry", "turn", "at", "text", "cut", "done"}, "entries": [{…}, …]}
```

- `entries` have an `id`, their place in the conversation (`order`), the time (`at`, milliseconds)
  and a `kind`: `prompt` (`by` the user, an agent, a job, imkr or the harness), `said`, `thought`,
  `call` (a tool: `title`, `input`, `state`, `result`, `files`) and `note` (summed up,
  interrupted, an error).
- `cursor` goes into the next `--since`: the answer then has only the entries that are new or
  changed, by their `id`; one with `"gone": true` was taken back (the user went back in the
  conversation). `"fresh": true` means the cursor is no use any more: what comes replaces what
  you have. `"more": true`: ask again at once.
- `older` says there is more before the first entry: `--before` with its `order` gives it. Long
  texts are cut, a tool's early, words only past 256 KB; `cut` then says how many bytes are left
  out, also of the `answer`. `--entry ORDER` gives one entry with its texts whole.
- `asks` is there while the agent waits and its dialog is on the screen: for a permission, an
  answer to its questions with their options, or a word on its plan. Its `cut` says how many
  characters are missing. `"state": "blocked"` without `asks`: only the screen knows what it asks.
  A dialog on the screen counts also when a later hook said something else, as when one helper agent
  asks and another goes on. It is known by its form, the row with its keys (`esc to cancel`) or the
  chosen option (`❯`) where the input line would be, so a menu such as `/model` counts too, and an
  agent that only writes "Do you want to proceed?" does not.
- What only a newer imkr on another machine knows reads `unknown`: a `kind`, a `state`, a `by`.

An agent without hooks, or one that names no transcript (pi), has `"source": "screen"`, no entries
and in `answer` the last words on its screen. The server only looks twice a second whether a
transcript changed; one thread of its own reads what was added to it.

A keeper's note about a bee that is done and the inbox (`Ctrl+B i`) take a finished agent's
last words from here too.

A blocked agent's question comes from its hook, the same way for both and for `imkr
conversation`: what it wants to use and the command, or the question with its numbered options,
also where the pane is too narrow for it. It is told only when the dialog on the screen proves it:
the command there is this command from end to end, or the question stands above its options. Two
helper agents can ask at once, and Esc takes a dialog away without a hook, so what a hook told last
may not be what a `1` allows. In any other case, as for an edit or a tool of an MCP server, and
without a hook, it is the screen alone.

Characters that would hide something in a command or turn it around are written out, and what else
changes it (`dangerouslyDisableSandbox`) stands before it. Each text is kept up to 2000 characters;
what was longer says how much is missing, and then only the terminal shows all of it. The note to a
keeper is one line, with the command marked off and a line break in it written as `\n`. There and
in the inbox a long command has its beginning and its end, and between them how much is left out.
The inbox shows the end of the screen under a permission, as the answers to choose from stand only
there; what its box has no room for is left out of the middle, with the number of rows.

A transcript holds whatever the agent read, secrets included. Whoever may read a pane may read
its conversation: your own account, your [paired machines](machines.md) and your
[paired phones](phone.md). It goes to them through ssh or the apps' TLS port like the pane does.

### Allowing a command from the inbox

When Claude Code in a pane of this session asks whether it may run a command, `Ctrl+B i` shows the
whole command, and two keys answer it: **Ctrl+Y** allows it once, **Ctrl+N** denies it. The dialog
in the terminal stays as it is, and whoever answers first decides. This needs the hooks of this
version: run `imkr hooks --install` once more, agents started after that use them.

```
╭ ◆ 2 api › claude ─────────────────────────────────╮
│ may it use Bash, this once:                       │
│ │ npm test -- --run                               │
│ ended after 120 s                                 │
│ the agent says: Runs the tests                    │
│ › Ctrl+Y allow once · Ctrl+N deny · Enter go there│
╰───────────────────────────────────────────────────╯
```

imkr never decides by itself, and a key answers only the one request that stands there:

- The command is there from end to end. Each line of it begins with `│`, and a row that goes on with
  the one above with `↪`. Characters that would hide or turn something around are written out, also
  a blank that is no space to the shell. What the agent says it is for is marked as its own words.
- What else the dialog says stands below it, such as a warning of Claude Code's that an invisible
  space can hide what the command does.
- If the box has no room for all of this, if the dialog is taller than its pane, so that a part of it
  is off the screen, or if the command was too long to keep, there are no keys: answer it in the
  terminal. Nor if the command draws lines like the dialog's own, or if the dialog shows more than
  the first line of what it is for: then imkr cannot tell the agent's words from the dialog's.
- The dialog on the pane's screen is for exactly this command, checked again when the key is
  pressed. Of two requests for the same command neither can be answered here.
- It has stood in the inbox of the terminal the key is pressed in for a second, counted from when
  that terminal confirmed it: a key meant for what was there before does nothing, nor one held down.
  A terminal that cannot confirm it has no keys: with an older imkr, or where a program reads what
  imkr writes and passes it on, as in an ssh login, in a pane of imkr and in the whole session on a
  phone. `imkr --host` does confirm it.
- Nothing went into the pane since it asked, by hand, by `imkr send` or from a phone. Then it is
  being answered there.

After the key imkr says *sent*. That the agent took the answer is known once its transcript notes
it, as the terminal may have been faster. `imkr mail` keeps both, with the terminal the answer came
from, the request and the command:

```
14:02  ⚿ pane 2: allow once sent, request 67ec221bd0ac9c6f, by the user at laptop: may it use Bash: `npm test -- --run` (Runs the tests)
14:02  ⚿ pane 2: allowed, request 67ec221bd0ac9c6f, by the user at laptop: may it use Bash: `npm test -- --run` (Runs the tests)
```

Everything else is answered in the terminal as before: changed files, pages to fetch, tools of MCP
servers, "don't ask again", what a subagent asks, Codex, and agents of other sessions and machines.
There is no command, MCP tool or request on the socket to allow something: an agent could use it to
allow itself what it asks for. That is a control, not a wall: a program that runs as you can open a
terminal with imkr in it and press keys there, as it can change Claude Code's settings.

A request waits at most ten minutes, then only its dialog is left. So it is after `imkr update`.
`claude -p`, which has no dialog, does not wait for imkr at all. What imkr cannot tell: that its
terminal is tmux, or another program that passes it on, shown elsewhere over a slow line.
Checked with Claude Code 2.1.357.

### Who works for whom

When an agent hands work to others with `imkr msg`, `Ctrl+B O` shows it: each pane that sent
messages leads as an orchestrator, its workers below, on any machine, with their state, the last
message each way and how long ago. The box below shows the selected worker's screen and the
latest messages; Enter goes there. A pane that only got messages shows who it works for.

imkr learns this from the messages themselves: the session that delivers one notes the sender,
and `imkr msg` tells its own session where it sent one. The newest 400 are kept, also across
`imkr update`; `imkr mail` shows the same log as lines. Sessions started with `--by` show there as well, under the pane they work for,
even before a single message has gone out.

### A keeper and its bees

A long session that has been compressed three times works worse than a fresh one with a good
briefing. So one session only steers — the **keeper** — and every task gets a session of its
own — a **bee** — that starts with a fresh context and its briefing.

```bash
imkr keeper                      # session `keeper` (`keeper-2` … when taken), goes there
imkr keeper --host server        # the same on another machine
imkr keeper --account work       # its agent in account `work` (or claude:work)
```

Without `--account`, the keeper starts in the freest account (see *Before the limit, not at it*).
A bee runs the **agent of whoever starts it** (#9514): `imkr spawn` from a codex keeper starts
codex, from a claude keeper claude, whatever `default_agent` says; typed in a plain shell it is the
default agent. It runs in **its caller's account** too, as long as no window of that account is
measured at 90 % or more; then it starts in the freest one. An account without numbers is
inherited: nothing says it is full. `--account codex` chooses the agent alone (its freest account), `--account
codex:NAME` the account too. spawn says where it comes from (*codex, as the agent that starts it*,
`agent_from` in `--json`: `inherited`, `given`, `role` or `default`). The agent a bee's role
suggests comes before the caller's (see *Roles*). It never falls back to another agent:
one that is not logged in comes up at its own login.

Bees of other agents work the same way (#9293): `--account pi` or `--account opencode` starts that
agent, and a pi keeper's bees are pi. An agent of your own is an entry in `[agent_commands]`, so a
bee on a local model through Ollama is

```toml
[agent_commands]
ollama = "codex --oss --local-provider ollama -m gpt-oss:20b"
```

and `imkr spawn NAME --account ollama`. It runs as codex: codex's skill, hooks and screens count,
and `imkr msg` reaches it like any codex pane. The model must be pulled (`ollama pull`) and good at
tool calls; a small chat model answers but does not work.

Without a terminal at hand: start a new session (`n` in `Ctrl+B S`), and after its name the list
of what it starts with offers **⚑ keeper** below `empty` and your templates. Then comes the
directory, as for every new session, and — on this machine, with more than one account logged
in — the account, as for `Ctrl+B k`. imkr waits in the background until the agent is ready and
then takes you there. The entry is there where the `keeper` skill is; without it and without
templates, a new session still asks for its directory right away.

Beside the agent, `imkr keeper` opens a narrow second pane with `imkr mail --follow`: what comes
in for the agent, what waits and what reached it. That way the agent's input line belongs to you
alone — you write there, and read the mail next to it. The keeper's questions to you do not take a
pane: they are `?N` at the session in the sidebar and open with Ctrl+B K (see [the question
board](#the-question-board)).

The keeper's agent (`default_agent`) starts with the skill `keeper` and its folder,
`~/.local/state/imkr/keeper/NAME/` with `briefings/`, `befehle/` and `keeper-stand.md` for its notes.
`befehle/` is for what passes between bees and the keeper only — a command a bee may not run
itself, and its result. The shared folder (`imkr share`) is for what a person looks at. What a
keeper does is the skill's business, not imkr's. imkr brings a plain one —
`imkr skill keeper --install` (and `imkr skill --install` adds it where none is yet) — and AI
Brain has a fuller one (`ai-brain-harness select --add skill/keeper`, then
`ai-brain-harness sync --apply`). Without either, `imkr keeper` says so instead of starting a
keeper that does not know its job.

With a harness connected (`ai-brain-harness connect`), the keeper's folder is mirrored into AI
Brain: looked at once a minute, sent when something changed — text as text, proofs such as
screenshots as files, up to 10 MB each — and what is deleted here goes there too. AI Brain shows
it on its page *Imker*: each person their own keepers, admins everybody's, with the bees, their
briefings and tasks, the reports and the proofs. It never writes back. A keeper started where
its folder is missing — a new machine, one after a crash — gets it back from there first; a
folder that is here always wins. Unmarking a keeper leaves it there as an archive.

A keeper's session is marked ⚑ (in the keeper's colour, the bright yellow Claude Code writes *Update available* in) wherever sessions and agents are listed —
the sidebar, `Ctrl+B S`, `Ctrl+B A`, `imkr ls`, `imkr agents`, the phone page — and comes first on
its machine; its own bar and terminal title carry the mark too, so you know which window you talk
to. A keeper is always at the root of its machine's tree, also one another keeper started.
The mark is kept with the session, through restarts, `imkr update` and `imkr revive`.
A session that starts a bee with `imkr spawn` is a keeper's from then on, also one not begun
with `imkr keeper`. A bee — a session started for another — that starts bees of its own stays a
bee: it sits under its keeper, its bees nested one step further in (marked by hand, it heads
its own tree instead). With `--host` the mark goes to the session that ran the command, on its
own machine.
`imkr keeper --mark [SESSION]` marks one afterwards (this one without a name), `--unmark` takes
it off; in `Ctrl+B S`, `f` does both for the selected session, on other machines too; on a [paired](machines.md) one only if the
session was started for a pane of this machine, else mark it there. Taken off
by hand, the mark stays off when that session starts its next bee, until it is marked again.
Bees need no mark of their own: they sit under their keeper, as every session started for
another does.

From the keeper, one command starts a bee:

```bash
imkr spawn api-fix --brief briefings/api-fix.md --dir ~/src/api --worktree --task 9133
imkr spawn api-fix --brief briefings/api-fix.md --host server --dir ~/src/api
```

It starts session `api-fix` with the default agent (with `--worktree` in a new git worktree
`api-fix` of the repository, as `imkr worktree` makes them), waits until the agent is ready and
sends it the briefing as its first message, from the pane it was called in, so answers come
back with `imkr msg`. Ready is something the agent shows, not a quiet screen: its input line drawn
empty, or idle said through its hook or extension (Claude Code's `SessionStart`, pi's
extension; Codex says nothing before its first prompt, so for it it is the input line). An agent that is slow to come up — an
update check, a version manager asking whether to trust a file — writes nothing for seconds, and
a briefing typed in then stood unsent in Claude Code's input line once it ran (or answered the
version manager's question). If it shows nothing within two minutes, nothing is typed in: spawn
says where the bee waits and what to send, as for a question (below). Typed in is not begun
either: spawn prints the bee's address only once its agent took the briefing — its prompt
carried it, or it says it works (an agent without hooks: its input line emptied). A briefing
that stays in the input line for 40 seconds, Enter sent again included, ends spawn with exit 1
and `has not begun`, where to look and the Enter to send; the session runs on (#1814). If imkr
held the briefing back instead, because no input line was in sight for example, spawn says that
nothing was typed in, and it goes in by itself later. `--account NAME` starts the bee in that account — a used-up default
account does not stop the keeper from starting the next bee.

A script that starts bees gives each call an ID of its own: `--request-id nightly-42`. When the
answer got lost, on a broken ssh connection for example, the same call made again prints the bee
that ID started instead of starting a second one or failing on the name. Two such calls at once
start one bee, too. An ID is remembered for a week, and stands for one name.

Keeper and bee are pane 0 of window 1: the agent is typed into the session's first shell, which
waits under it. So its address is `machine:NAME/0`, and it can move to another account like any
agent started by hand (`Ctrl+B s c`, or when its account is used up). The same holds for
`imkr new --start --window 0 -- PROGRAM`. A session of that name that stopped (crash, reboot)
or was closed never comes back on its own (#10630): `--new` starts it empty (the old one goes
into the archive, a running one of the name gives the new one a number), `--resume` brings the
old one back with its windows; without either, `imkr new` asks at a terminal and stops with that
hint in a script. On another machine the briefing travels along on stdin and is kept there,
readable only by you. It prints the bee's address (`--json` for scripts) and notes the bee in
the keeper's `bees.json`: `Ctrl+B O` shows each bee's task, and its briefing above its screen.

### Roles

A briefing says **what** a bee does this time; a role says **who** it is: its limits, the form
of its evidence, the skills it loads. `--role` puts the role's text in front of the briefing:

```bash
imkr spawn api-fix --role builder --brief briefings/api-fix.md --dir ~/src/api --worktree
imkr spawn app-audit --role pentester+android --brief briefings/app-audit.md --dir ~/src/app
imkr roles                    # every role, and where it comes from
imkr roles show builder+android   # the text a bee gets in front of its briefing
```

`reviewer` is the checking role: with `--brief` alone it is that text in front of your briefing
(check a branch, a release); with `--commits A..B` imkr writes the rest of the briefing itself
(see *Review bees*).

A role is a Markdown file, `NAME.md`, and nothing else — no agent's own format, so it works with
every agent: it reaches the bee as text in its briefing, its first message. Skills stay skills
(`SKILL.md`), a project's rules stay in its `AGENTS.md`; a role only names the skills to load.
Roles come from three layers, the later winning:

| Layer | Where |
|---|---|
| built-in | `builder`, `reviewer`, `pentester`, `writer`, brought by imkr |
| user | `roles/` beside the config (`~/.config/imkr/roles/`) |
| project | `.imkr/roles/` in the repository of `--dir` (or of the folder spawn is called in) |

A file of the same name in a later layer replaces the earlier one; `imkr roles` (`--json` for
scripts, `--dir` for another project) lists each role with its layer, its file and the layers it
hides. A new role is a new file. `a+b` combines roles: their texts in that order, each once. A file
may begin with a small head between `---` lines; without one it is only text:

```markdown
---
description: the Android app
inherits: builder
skills: android-app-setup, android-security, rust-mobile-core
agent: codex
---
Run android/build.sh before you report; a warning fails it.
```

- `inherits` puts those roles in front (`pentester+android` with an android role that inherits
  `builder` gives builder, android, pentester). A role that inherits its own name extends the same
  role a layer further down rather than replacing it: a project's `builder.md` with
  `inherits: builder` adds the project's lines to the built-in builder. A circle is refused.
- `skills` become one line after the roles' texts, each named once: *Skills to load: …*. An agent
  without skills of its own reads each one's `SKILL.md` as text.
- `agent` is a suggestion: a bee without `--account` starts in it (the last role that suggests
  one wins), and spawn says so (*codex, as its role suggests*, `agent_from: role`). `--account`
  always wins — it is said for this bee; the role's suggestion comes before the agent of whoever
  calls spawn, which is a habit of the caller, not a fact about the work.
- `description` is what `imkr roles` shows.

Any other key is refused with the file named, as is an unknown role (spawn lists the roles there
are and starts nothing) or a name that is no file name (letters, digits, `-` and `_`). The
briefing with the roles in front is kept as the bee's briefing file
(`~/.local/state/imkr/bees/NAME.md`, readable only by you). With `--host` the roles are read on
this machine, from the project the command is called in, and the finished text goes along.

### Review bees

A bee that checks what another built gets its briefing from imkr itself:

```bash
imkr spawn check-login --role reviewer --commits a1b2c3..HEAD --dir ~/src/api --task 9133
imkr spawn check-fix --role pruefer --commits 4d5e6f --level kurz --print
```

imkr fixes the range to commit ids at once (other bees commit on; the range does not move with
them; one commit alone is just that one), makes a review tree — a detached git worktree
`.worktrees/<repo>/review-NAME` on the range's last commit, with `[worktree]` copy, symlink and
`post_create` as the reviewed commit's `.imkr.toml` has them — and starts the bee there, so open changes of other bees in the shared tree are
not what it checks. What the briefing says about the project is read from that commit too (the
review tree, or with `--print` the commit itself), never from the shared checkout. It names:

- the range, with `git log` and `git diff --stat`;
- the project's rules: `AGENTS.md` and `CLAUDE.md` with their sections and lines, to be read,
  not copied;
- the skills those name, and where each is — the repository (`.claude/skills`; one only in
  `.agents/skills` is not loaded by Claude Code and is named with its path), the account the bee
  starts in, or a plugin installed there. A named skill found nowhere is said in the briefing and
  on stderr: skills of an account are not there under another account or on another machine,
  which is why a project's rules belong in its repository. Checking skills found anywhere
  (testing, review, e2e, and for a web app browser and DevStack) come with them;
- the commands that check the project, each with where it came from. `[review] commands` in
  `.imkr.toml` is all there is when given; else the command sections of `AGENTS.md`/`CLAUDE.md`
  (code in them that starts with a known tool), then the manifests (`Cargo.toml`, `deny.toml`,
  `package.json` scripts, `composer.json`) for what the docs leave out.
  What would change things is put in the form that only checks (`cargo fmt --check`,
  `pint --test`, `ruff format --check`, prettier with `--check`, `php-cs-fixer` and `rector`
  with `--dry-run`). Then the table of fixed forms below decides, and what is not one of them is
  left out — one check too few costs less than a `deploy` run by a review. A form is a fixed
  start, such as `cargo test`, `go test ./...`, `npm test`, `npm run NAME`, `vitest run`,
  `jest --ci`, `tsc --noEmit`, `php artisan test`, `composer test`, `pint --test`, `pytest` or
  one of the audits, which only read the advisory database; after it come at most the switches
  without a value from that form's own list, in any order, each once, and `cargo clippy` may end
  in `-- -D warnings`. Nothing else: no value (`--filter=X`, `--memory-limit=2G`,
  `-p tsconfig.json`), no path or test name, no bundled short options (`-tu`), no words handed
  on to a script after `--`, no pipe, no `&` into the background (the gate and the verdict
  could come before the check ends). `NAME` is a script the project has, named like a check
  (`test`, `lint:js`, `types:check`, `format:check`; never `deploy`, `release`, `ci`, `fix`,
  `watch`), and what it runs, with npm's `pre…`/`post…` scripts and the scripts it calls, must
  be fixed forms too: a `lint` that runs `eslint --fix` is no check, and a missing script is
  none either (`pnpm tsc` without a script `tsc` runs the program). A form may start with a few
  fixed variables (`CI=1`, `APP_ENV=testing`, `NODE_ENV`, `RUST_BACKTRACE`, `XDEBUG_MODE`,
  colours), `npx --no`, `pnpm exec` or `vendor/bin/…`; `npx` without `--no` and `bunx` would
  fetch a missing package from the network. Shell syntax is out (groups, `!`, `$`, backticks,
  output into a file; only `2>&1` and `/dev/null` pass), and a line of several commands (`&&`,
  `||`, `;`) counts only when each is a fixed form as written.
  What a line forbids is left out as well. A project whose checks are no fixed form (a filter,
  its own script, a `cd` into a subfolder, a config) names them in `.imkr.toml`; those are taken
  as written, and they are all there is, for example `[review]` with
  `commands = ["php artisan test --compact --filter=Orders", "cd web && npm test"]`.
  Because no such table is complete, the bee runs `git status --short` after every command: a
  command that changed the tree fails its gate. Warnings count as findings too;
- the steps of the level, `voll` (suite, gates, coverage per endpoint, code review, browser) or
  `kurz` (suite, gates, the fix), the browser part only for a web app (`[review] web` decides
  where imkr guesses wrong), with the warning that a DevStack serves the shared tree, not the
  review tree;
- the limits: tests only, on a branch `review/NAME` of the review tree, committed with
  `git commit --only`; no product code, no push, no release.

```toml
# .imkr.toml
[review]
commands = ["cargo test --workspace", "cargo clippy --workspace --all-targets", "npm run check"]
web = true
notes = "Log in as admin@example.test in the DevStack."
```

A Rust repository builds in `.worktrees/<repo>/.review-target` (`CARGO_TARGET_DIR` in the bee's
session), shared by its review bees — not the main checkout's `target`, where a build of another
commit would replace the binary a running server uses (a `CARGO_TARGET_DIR` of the caller's is
kept, unless it is that `target` or relative). On btrfs or xfs the first one is filled from the main `target`
without taking room (`cp --reflink`), else it starts cold; two builds at once wait for each other
on cargo's lock. The folder grows with every review and is never cleared by imkr — keeping it
warm is its point: remove it (`rm -rf .worktrees/<repo>/.review-target`) while no review runs,
and the next build is cold. `--brief` adds the keeper's own notes, `--print` only
shows the briefing. In front of it stands the text of the role `reviewer` (and of any role
combined with it, `--role reviewer+android`); the rest is filled in from the template
`reviewer.briefing.md`, taken from the latest layer of roles that has one (`roles/` beside the
config, `.imkr/roles/` in the project), else the built-in one (`{{range}}`, `{{rules}}`,
`{{skills}}`, `{{commands}}` and the others; one it lacks is added at its end). On another
machine the review briefing is made there; the roles go along with `--brief`'s notes. Afterwards `imkr worktree merge review/NAME` takes the bee's tests over and removes the
tree with them; without tests `imkr worktree rm review-NAME --force` removes it.

#### The fixed check forms

Every command imkr takes from a project's files is one of these, generated from `FORMS` in
`src/reviewer.rs`. `NAME` is a checking script the project has. Left out on purpose:
`cargo +toolchain` (rustup takes a path there), `go build` (on a main package it writes the
binary; `go vet` checks the same code), `ruff check` without `--no-fix` or `--diff` (`fix = true`
in `pyproject.toml` would make it fix), bare `vitest` (with `watch: true` in its config it keeps
watching, with `CI=1` too), `jest` without `--ci` (it writes new snapshots), and `make`/`just`
(imkr does not read what a target runs). Not every form is harmless with every config: `vitest
run` without `CI` writes new snapshots, and with `update: true` in its config even with `CI` —
which is why the bee's gate after every command is `git status --short`. So every command taken
from the project's files is given to the bee with `CI=1` in front (each command of a line, unless
it sets `CI` itself): `vitest run` and `jest` then write no new snapshots, and tools leave watch
modes and prompts. `[review] commands` from `.imkr.toml` are the project's own choice and are
given as written.

<!-- forms -->
| Form | Switches (no value, any order, each once) |
|---|---|
| `cargo test` | `--workspace` `--all` `--all-targets` `--all-features` `--locked` `--frozen` `--offline` `--release` `-q` |
| `cargo check` | `--workspace` `--all` `--all-targets` `--all-features` `--locked` `--frozen` `--offline` `--release` `-q` |
| `cargo build` | `--workspace` `--all` `--all-targets` `--all-features` `--locked` `--frozen` `--offline` `--release` `-q` |
| `cargo doc` | `--workspace` `--all` `--all-targets` `--all-features` `--locked` `--frozen` `--offline` `--release` `-q` |
| `cargo clippy` | `--workspace` `--all` `--all-targets` `--all-features` `--locked` `--frozen` `--offline` `--release` `-q`; may end in `-- -D warnings` |
| `cargo fmt --check` | `--all` |
| `cargo nextest run` | `--workspace` `--all` `--all-targets` `--all-features` `--locked` `--frozen` `--offline` `--release` `-q` |
| `cargo deny check` | — |
| `cargo audit` | — |
| `cargo machete` | — |
| `go test ./...` | `-race` `-short` `-v` |
| `go vet ./...` | — |
| `npm test` | — |
| `npm run NAME` | — |
| `npm run-script NAME` | — |
| `pnpm test` | — |
| `pnpm run NAME` | — |
| `pnpm NAME` | — |
| `yarn test` | — |
| `yarn run NAME` | — |
| `yarn NAME` | — |
| `bun run NAME` | — |
| `npm audit` | — |
| `pnpm audit` | — |
| `yarn audit` | — |
| `vitest run` | `--coverage` `--passWithNoTests` `--silent` `--changed` `--typecheck` |
| `vitest --run` | `--coverage` `--passWithNoTests` `--silent` `--changed` `--typecheck` |
| `jest --ci` | `--coverage` `--passWithNoTests` `--silent` `--runInBand` |
| `tsc --noEmit` | `--pretty` `--strict` `--skipLibCheck` |
| `vue-tsc --noEmit` | `--pretty` `--strict` `--skipLibCheck` |
| `eslint` | `.` `--quiet` |
| `oxlint` | `.` |
| `prettier --check` | `.` `-u` `--ignore-unknown` |
| `biome check` | `.` |
| `biome lint` | `.` |
| `biome ci` | `.` |
| `svelte-check` | — |
| `astro check` | — |
| `nuxi typecheck` | — |
| `nuxt typecheck` | — |
| `next lint` | — |
| `vite build` | `--ssr` |
| `next build` | — |
| `nuxt build` | — |
| `nuxi build` | — |
| `astro build` | — |
| `playwright test` | — |
| `node --test` | — |
| `php artisan test` | `--compact` `--parallel` `--stop-on-failure` `--coverage` |
| `pest` | `--compact` `--parallel` `--stop-on-failure` |
| `phpunit` | `--compact` `--parallel` `--stop-on-failure` |
| `paratest` | `--compact` `--parallel` `--stop-on-failure` |
| `pint --test` | `-v` |
| `phpstan analyse` | `--no-progress` |
| `phpstan analyze` | `--no-progress` |
| `larastan analyse` | `--no-progress` |
| `php-cs-fixer fix --dry-run` | `--diff` |
| `php-cs-fixer --dry-run` | `--diff` |
| `php-cs-fixer check` | `--diff` |
| `php-cs-fixer list-files` | — |
| `rector process --dry-run` | — |
| `rector --dry-run` | — |
| `rector list` | — |
| `phpcs` | — |
| `psalm` | — |
| `composer run NAME` | — |
| `composer run-script NAME` | — |
| `composer NAME` | — |
| `composer audit` | — |
| `composer validate` | `--strict` |
| `pytest` | `-q` `-x` `--lf` |
| `python -m pytest` | `-q` `-x` `--lf` |
| `python3 -m pytest` | `-q` `-x` `--lf` |
| `mypy .` | `--strict` |
| `python -m mypy .` | `--strict` |
| `python3 -m mypy .` | `--strict` |
| `ruff check --no-fix` | `.` |
| `ruff check --diff` | `.` |
| `ruff format --check` | `.` |
| `black --check .` | — |
| `deno test` | — |
| `deno lint` | — |
| `deno check` | — |
| `deno fmt --check` | — |
| `git diff --exit-code` | — |
| `git diff --check` | — |
| `git status --short` | — |
<!-- /forms -->

When a bee stops, its keeper hears it without asking: a session started for somebody
(`imkr spawn`, `imkr new --by ADDRESS`) sends them a message when its agent is done, blocked or
failed and has stayed so for ten seconds:

```
[imkr] bee api-fix (claude@server:api-fix/0) is done: FERTIG. Commit 40ece9c7, 12 tests green.
[imkr] bee api-fix (claude@server:api-fix/0) is blocked and asks: Push to main?
[imkr] bee api-fix (claude@server:api-fix/0) failed: rate limit
[imkr] bee api-fix (claude@server:api-fix/0) is done; it wrote to you this turn
[imkr] bee api-fix (claude@server:api-fix/0) is not done yet, it waits for its background jobs: 1 shell
```

A bee that has had no turn is never told as done, nor shown as `✦ done`: nothing has reached
its agent yet (no prompt it took, no Enter of yours while it was in front), it has just started
and taken no prompt since, or what imkr typed in still stands unsent in its input line. Its
start alone — the shell, an update notice, its first screen — looked like work and then like a
stop, and a bee whose briefing never went off was reported done. If its briefing stays unsent,
the keeper hears that after ten minutes, as for any message that does not arrive.

Once per stop: the same state is told again only after the bee took a new prompt (or worked for
half a minute on end, for an agent that does not report its prompts), so a flicker between idle
and working says nothing. What it said last comes from above its input line, not Claude Code's
footer, and not its status row (`✻ Crunched for 1m 32s · done …`), however narrow the pane
wraps it. A bee that stopped with background jobs still running (a shell, a monitor) is not
done: it goes on by itself when they end, so its keeper hears that it waits, and *done* comes
when it really stops. While its spinner shows it at work, it is not told stopped at all. A bee that already wrote to its keeper in that turn gets the short last line, so the
keeper does not read its words twice; blocked and failed always come whole. It travels like
`imkr msg`, to keepers on other machines too. The setting *Tell the keeper when a bee stops*
turns it off.

*Done* and *waiting* do not go into the keeper's conversation: there they pushed the questions
you still had to answer up and out of sight. They stand in its message pane (`● bee api-fix …
is done: …`), and the keeper gets one line for all bees that stopped — names and states, not
what they said:

```
[imkr] bees that stopped and have not written to you: api-fix done, docs done (what they said: imkr mail)
```

It rides along with your next prompt to the keeper, unseen in the conversation, or, when the
keeper rests, comes by itself after ten minutes (`keeper_digest_after`, in seconds), once. A bee
that wrote to its keeper in that turn is not in it: the keeper has its word. Nor is a bee whose
turn is over while a job of its own still runs in the background (*waiting*): it has not stopped,
it takes the job up by itself when it ends, and is told as done when it really stops. Its
waiting stands in the message pane all the same. A job can hang, though: when a bee has waited
half an hour (`keeper_waiting_after`, in seconds; 0 for never) with nothing changing on its
screen, its keeper is told in its conversation, once — `[imkr] bee docs (…) is waiting on its own
run for 31 min, nothing changed on its screen: 1 shell`. *Blocked* and
*failed* come in whole as before — the keeper has to act on them. This happens at the keeper's
end, so bees with an older imkr and on other machines are covered too. The setting *Bee
done/waiting into the keeper's chat* (`keeper_pings_in_chat`) brings back the old way.

What a bee writes to its keeper itself goes in whole while it is short. A longer one, over 400
characters, is a report: its full text, line breaks and all, is kept in the keeper's folder
under `berichte/` for two weeks, and the conversation gets its beginning, its length and the
file, with the word to read it whole before acting on it. Nothing is cut away, it only no
longer fills the keeper's window. What the user writes from a terminal always goes in whole.
The setting *Bee reports in full into the keeper's chat* (`keeper_reports_in_chat`) brings
back the old way.

What reaches the conversation and how differs by agent: Claude Code and Codex (with its hooks
trusted) get blocked, failed and the line through their hooks, nothing typed; an agent without
hooks (pi, one started on Ollama without them) gets them typed in when it rests.

### The question board

What a keeper still has to ask you gets a number and a place of its own, so it does not go
under in the conversation:

```bash
imkr question add --from "bee api-fix" --recommend "keep it" "Delete the old branch?"   # F1
imkr question add --ref F1 --stdin < question.txt                                       # F2
imkr question answer F1 "Keep it, delete after the release."     # your answer, word for word
imkr question drop F2 --by F1                                     # taken over, or not needed
imkr question show F2             # whole; on a terminal a dialog to answer it in
imkr question ls [--all] [--json]
imkr question ls --answers [--last 10] [--json]   # the answered ones, the latest first
imkr question dialog [SESSION]    # questions and answers to read and answer, Esc closes
imkr question pane                # the board as panes too, see below
```

The board belongs to the session, one per session, never to a window or a pane: a pane is a
running program, the board is data. The sidebar shows a button **` ?2 `** before every session
with two open questions — in practice mostly keepers — in honey behind it, so it reads as
something to click (with `nerd_font` the app's speech bubble with a question mark, ` 󰠗 2 `).
Under your own session a line names the key: *Ctrl+B K answers*. A session without open
questions shows neither. The bee at the right of a keeper's row is not a button: a click
there goes to the keeper like the rest of its row; its bees' questions are their own buttons. A click on the button, or **Ctrl+B K** for this session, opens the questions in a dialog
over the window — another session's on this
machine too, without going there; the rest of its row still goes there. For a session on
another machine the click goes there, and Ctrl+B K opens them. The dialog shows the open ones, each on one row —
number, time, where it comes from and the question cut to the width. **Tab** goes on to your
answers (the latest ten first, `a` all of them), then to the keeper's answers (below), and back;
**Esc** or `q` closes it. `imkr question dialog SESSION` opens a session's questions in a
terminal. A new question also says so in the session and as
a notification, the way `notifications` says (*imker asks F3: …*), and goes to a paired phone as
before. After a restart of imkr the mark and everything on the board are there again: the board
is a file, not a pane's screen. Answered and dropped questions leave the list (`ls --all` keeps
them, with the answer and its time).

`imkr keeper` opens no question panes any more. `imkr question pane` still puts the board above
the message pane, and the **answers** pane under it, for whoever asks for it; panes like that in
a session from before stay and, like the message pane, run again after a restart and show the
board — until 0.21.165 they came back as empty shells under their old names.

↑↓ (`j`/`k`, PgUp/PgDn, `g`/`G`) move the selection in the dialog and the panes, shown inverted. **Enter** (or
`o`, for *open*) opens the selected entry whole in a popup over the window: the question with
where it comes from, the recommendation, the questions it refers to and, once given, your answer.
↑↓ and PgUp/PgDn scroll it, **Esc** closes it. An open question has an answer field under it:
type your answer, **Alt+Enter** (or Ctrl+J) starts a new line, **Ctrl+R** takes the
recommendation into the field, **Enter** sends it — word for word, the same as `imkr question
answer F3 "…"`. If the question was answered meanwhile elsewhere (on the phone, by command), the
dialog says so and keeps your text instead of overwriting that answer. Esc with an answer typed
asks a second Esc before it throws it away. Closing it shows the list again it was opened from.
The board keeps when and where each answer was given (`answered_by`: *terminal on laptop*, or
the paired phone's name; the keeper's own `imkr question answer` leaves it empty), and the
dialog and the phone show it. Once the answer is on the board, the keeper's agent
gets one message saying where it came from and the answer word for word: *F3 answered (dialog in
the terminal on laptop): …* or *(paired device Pixel)*, with a pointer to `imkr question ls
--answers`, so a keeper can check a passed-on message against the board. An answer that was
refused tells it nothing. `imkr question show F3` without a terminal prints the
entry whole. A keeper window from before gets the current answers pane with `imkr
question pane` (or `imkr -s SESSION question pane` from elsewhere): it adds what is missing and
opens the answers pane anew — it only shows, nothing is lost — and changes nothing else. Nothing is ever deleted from the board. Numbers count on per session and are
never given twice. The sidebar shows the button ` ?2 ` before a session with two open questions, `imkr ls
--json` as `questions`. `frage` works as well as `question`, `-s` names another session.

The board is a file per session, `~/.local/state/imkr/questions/SESSION.json`, written under a
lock: it does not care which agent the keeper runs — Claude, Codex or one on Ollama write it with
the same command.

### The keeper's answers

The other way round: you ask the keeper something in the conversation — *can Volker export
now?*, *how far are we?* — and its answer scrolls away there. So the keeper puts the gist on a
board of its own as well, A1, A2 … per session:

```bash
imkr answer add --q "Can Volker export now?" "Yes, on staging since v0.21.120; live after your go."
imkr answer add --stdin <<'EOF'
how far are we with "connect"?
Three of five bees done, F4 still open.
EOF                                  # first line the question, the rest the answer
imkr answer drop A2                  # mistyped or no longer true; kept for ls --all
imkr answer ls [--all] [--json]
```

The questions dialog (Tab, twice) shows them, as does the *answers* pane of `imkr question
pane`: the latest first, one row
each: number, time, your question and the answer, cut to the pane. Enter (or `o`) opens the
selected one whole in a popup, as on the board; `imkr answer show A2` and `imkr answer ls` print
it whole. `a` shows all of them and back. **Tab** switches the same pane to
*your* answers to the keeper's questions, as described above, and back; the top row says which
one shows (`[keeper's] yours · Tab`). `imkr question ls --answers` keeps listing yours. The
answers are a file of their own, `~/.local/state/imkr/answers/SESSION.json`, under a lock like
the board. `antwort` works as well as `answer`, `-s` names another session.

**By itself.** With a Claude Code keeper imkr puts its answers there without being told: at the
end of each of the keeper's turns it reads the conversation and keeps what the keeper said to
*you*, with what you had asked, word for word. Bees' messages, reports of background jobs and
what the keeper says to those are left out. It needs imkr's hooks (`imkr hooks --install`) and a
session marked as a keeper (`imkr keeper`, `imkr keeper --mark`). Not kept by itself: a Codex
keeper's answers, and an answer the keeper only gives after a bee reported back — `imkr answer
add` is there for those.

**Reply to one.** `imkr answer reply A7 "Take the second one"` (or `--stdin`) sends the keeper
your words together with the answer they are about: *About your answer A7 ("Which map tool?"):
Take the second one*. The phone apps do the same under each answer, see
[phone](phone.md).

An agent that asks something before it starts — Claude Code's "trust this folder?" in a new
worktree, a version manager's question in front of it — is left asking: nothing is answered for
you, and nothing is typed in. `imkr spawn` says where it waits and what to send once you
answered, and ends with an error. The same for an agent that has not shown it is ready after two
minutes.

The agent's command line goes into the session's first shell only once that shell is at its
prompt — its line editor switched on (zsh, bash 5.1 and later, and fish turn on bracketed paste
for it), or its imkr shell integration marked the prompt. Until then it waits: typed in at once,
a question the shell's rc file asks first (oh-my-zsh's "Would you like to update? [Y/n]",
compinit's insecure directories) took its first character as the answer, the shell said
`command not found: d`, and the bee never started (#1857). A shell that has not come to its
prompt after 15 seconds is told as asking something: `imkr spawn` ends with an error, says where
to look and what to send; answer the question there and the agent starts by itself. A shell
whose line editor does not use bracketed paste is seen by its terminal mode (keys one by one,
not echoed). A shell without a line editor (dash, `bash --noediting`) never shows its prompt: its
terminal reads lines, as while any shell starts, so the line goes in once it has waited 10
seconds and the shell has been quiet for 2. Never into a question for one key or a password: that
waits for its answer. A session brought back after its server stopped types its agents' resume
commands the same way, each once its new shell is at its prompt.

### Other people's imkrs

Colleagues with their own imkr (their machine, their Claude account) can message your agents,
and you theirs, without ssh to each other's machines. Both sides turn on `imkr remote`
(`remote = true`) and pair once:

```bash
imkr connect invite                            # you: prints an address and a code, good for 10 minutes
imkr connect join https://100.64.1.2:4658      # they: the address; it asks for the code
imkr msg bob:api/claude "Can you look at the login bug?"
```

Messages go over TLS 1.3 to the port of the apps (4658), and each side talks only to the certificate
the code has proven to be the other's ([the pairing protocol](pairing-protocol.md)): someone in
between gets neither text nor token. By default that port listens on the VPN address (NetBird,
Tailscale). In a local network without one, set `remote_tls_listen` to this machine's address
there ([phone](phone.md#for-the-apps-tls-with-the-machines-own-certificate)).

**Contacts from 0.21.227 and before** were made and reached over plain HTTP. Nothing goes to them or
comes from them any more until the two of you renew the contact once; a switch by itself would have
to believe what an unprotected connection says. Name, trust and age stay:

```bash
imkr connect invite --renew bob                                # you: bob is what you call them
imkr connect join https://100.64.1.2:4658 --renew alice        # they: what they call you
```

`imkr connect` marks the contacts that need it. After `imkr remote rotate-cert` the contacts refuse
this machine as they should, and are renewed the same way. Contacts through AI Brain are not
affected.

Without a common network, AI Brain carries the messages: it knows the people and who may write
to whom, imkr goes through `ai-brain-harness` (connected with `ai-brain-harness connect`) and signs in
nowhere itself.

```bash
imkr connect brain bob                           # both sides, each with the other's name
imkr msg bob:api/claude "Can you look at the login bug?"
```

Every imkr with such a contact asks AI Brain every 30 seconds while it runs (`imkr connect fetch`
does it now).

A contact's name is the machine part of an address, so nobody becomes a contact under the name of one
of your machines: they get a number (`desktop-2`) or the name you give with `--name`. If a contact and
a machine have the same name all the same, `imkr msg` refuses it until one of them has another. Their messages wait until you accept them:
`imkr connect inbox`, `accept ID`, `decline ID`, or `Ctrl+B i`. `imkr connect trust NAME` types
them in right away like your own, `untrust` asks again, `rm NAME` ends it. A contact can only
send messages: no screens, no keys, no shell. Answers go back the same way, the message says
how.

### MCP

`imkr mcp` serves the same as tools over MCP on stdin/stdout: `imkr_agents`, `imkr_panes`,
`imkr_read`, `imkr_send`, `imkr_message`, `imkr_run`, `imkr_wait` and `imkr_new_pane`. Each runs
imkr's own command, so addresses on other machines work as on the command line, and text never
goes through a shell. For Claude Code:

```bash
claude mcp add imkr -- imkr mcp
```

Started in an imkr pane, the server knows its session and pane by itself.

### tmux for agent teams

Programs that drive tmux, like Claude Code's agent teams, can open imkr panes instead. Turn on
*tmux for agent teams* in the settings: panes started after that find imkr as `tmux` on their
PATH, with `$TMUX` and `$TMUX_PANE` set, and `split-window`, `new-window`, `send-keys`,
`capture-pane`, `kill-pane`, `display-message`, `list-panes`, `list-windows`, `select-pane`
and `rename-window` work on imkr panes (`%3` is pane 3); layout and option commands are
accepted and do nothing, `kill-session` and `kill-server` are refused. It is off by default,
since programs that see `$TMUX` act as if inside tmux. Tested with scripts that use these
commands, not yet with every program that drives tmux.

### Running commands in a pane

With shell integration (OSC 133), imkr knows where a command's output starts and ends and how it
ended. Many prompts send it already; otherwise add one line to the shell's rc file:

```bash
eval "$(imkr shell-integration zsh)"   # or bash; does nothing outside imkr
```

Then a script or an agent can use a shell in another pane like its own:

```bash
imkr run --pane 3 -- cargo test   # types it in, waits, prints the output, exits with its code
imkr wait --pane 3                # waits for the command running there (--timeout S)
```

One word after `--` is typed as the command line it is (`imkr run --pane 3 -- 'make && make
test'`); several are the words of one command and each is quoted, as a program would get them:
`-- echo "a b;c"` prints `a b;c`.

### Showing a pane to a program

`imkr tap` shows a pane to a program instead of a terminal, for example to bring it into a web
page (AI Brain's harness uses it). It takes an address as `imkr read` does and speaks JSON lines,
bytes as base64:

```bash
imkr tap api/claude
# out: {"screen": "…", "rows": 40, "cols": 120}   what draws the pane now, first
#      {"out": "…"}                               what it printed within 150 ms (--every MS)
#      {"gap": 412000}                            more than 64 KB came at once (--max BYTES):
#                                                 left out, a fresh "screen" follows
#      {"exit": true}                             the pane ended
# in:  {"text": "ls\r"} or {"input": "G1tB"}      typed into the pane
#      {"screen": true}                           a fresh "screen", e.g. after a page reload
```

What comes in on `input` is typed as it is, rights questions included: `tap` is a terminal
for a person, the web page's. An agent that wants to type somewhere uses `send`.

It only watches: the pane keeps its size. When that changes, a fresh `screen` comes with the new
size. A `screen` stays within `--max` too, by leaving out the oldest history; only a screen
without history that is still larger goes on as `out`.

### Where the user sits

An agent on another machine sometimes wants to show you something on your own screen, a browser
for example. `imkr operator` says which machine you sit at: where you last typed, clicked or
pasted into an imkr terminal.

```bash
imkr operator          # laptop
imkr operator --json   # {"machine": "laptop", "via": "workstation", "here": false, "idle": 4, "unanswered": []}
```

It asks every session on this machine and, only then, each machine imkr knows, with one ssh call
each and at most four seconds in all: your terminal may show a session elsewhere while the agent
runs here. The answer with the most recent input wins. A terminal that just attached or changed
its size does not count as you — every terminal does that when it reconnects, also on a machine
nobody sits at. `idle` is how many seconds ago you typed (`null`: in no terminal yet).

`via` is the name your machine reaches this one by, e.g. for a tunnel back; it is left out when
the answer came from another machine. Machines that did not answer are named in `unanswered` and
on stderr, never left out silently. `--here` asks only the sessions on this machine. With nobody
attached anywhere it fails. AI Brain's `agent-tunnel` uses it to open its browser where you are;
when you tell an agent where you sit, that comes first.

### Copying files

`imkr cp` copies like scp, and also to and from the directory a pane works in, here or in
another session or on another machine:

```bash
imkr cp notes.md @3                     # into pane 3's directory
imkr cp report.pdf @server:api/claude   # into the directory of claude in session api on server
imkr cp @api/claude::target/out.log .   # a file below that pane's directory, here
```

### Events

`imkr subscribe` prints what changes in the sessions on this machine, one JSON object per line,
for scripts, status bars and agents that wait for each other (`-s NAME` watches one session,
`--snapshot` lists every pane first):

```json
{"event":"state","session":"api","pane":1,"program":"claude","window":2,"from":"working","state":"blocked","time":1791843836}
```

Events are `state` (an agent's state changed, `null` without one), `pane-opened`, `pane-closed`
and `pane-moved` (to another window, with `from_window`).

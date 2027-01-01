# imkr and AI Brain

[AI Brain](https://brain.example.com) keeps tasks, knowledge and people.
The AI Brain harness (command `ai-brain-harness`, called `ai-brain-cli` until October 2026;
the old name still works) is its program on each machine. imkr works with it in four ways, and needs it for none
of its own features:

- **`brain`, a conversation**: like Hermes, with Claude or Codex, the project's knowledge and AI
  Brain's tools, in an imkr window.
- **CLI mode**: an agent for an AI Brain task, in an imkr window, with AI Brain's context.
- **Messages to people**: colleagues' agents reach yours through AI Brain, without a shared
  network.
- **Events in the shared inbox**: what your agents do lands in AI Brain's inbox, and ticking a
  line off there clears its ✦ here.

Both need `ai-brain-harness` installed and connected:

```bash
curl -fsSL https://brain.example.com/install.sh | sh
ai-brain-harness connect
```

## Usage per account, bee and keeper

For every agent session in a pane, imkr writes `agent-sessions/<id>.json` in its state folder
(`~/.local/state/imkr`): the imkr session it runs in, who started that (`by`), whether it is a
keeper, and under which account it ran from when, also across a switch of the account in the same
conversation (`Ctrl+B s c`). `ai-brain-harness verbrauch` reads it when it reports the session's
usage and sends AI Brain the agent, the one who started it, the keeper mark and the tokens split
per account (#9352). A transcript names no account, every account's folder links the same one.

## The Wabe: which pane, for whom

The Wabe is the machine's own record of agent sessions, their time and their tokens (a service of
its own, `wabe`). It sees each agent's process and transcript itself; what it cannot see is the
pane an agent runs in and who started that imkr session. The imkr server tells it, over the
Wabe's socket `$XDG_RUNTIME_DIR/wabe/wabe.sock` (`session.report`, protocol 2 of Wabe 0.8):

- **start**: when an agent (Claude, Codex) appears in a pane, with its process and start time,
  the pane's address (`claude@machine:session/3`), who started the session (`by`, e.g. its
  keeper), its folder and imkr's name of its account (none for `standard`); again once the agent's
  hook names its session id, also after `/clear` or a resume in the same pane;
- **end**: when an agent that said its session ended (its `SessionEnd` hook) has left the pane or
  its pane closed, and for the old session after `/clear` or `/resume`. An agent killed or crashed
  says nothing, and imkr says nothing either: an end from imkr counts as a clean one, and the Wabe
  sees the process gone itself.

imkr never waits for the Wabe, except that a server that ends gives it up to 1.5 s for the last
reports. Reports go through a queue to a thread of their own, each with
200 ms (an end 1 s) for connecting, handshake, sending and the answer together; without a Wabe they go nowhere,
without a word. A start the Wabe did not take (not running, imkr not trusted yet, or the server
still below the agent that called `imkr spawn`) is sent again after 1 s, then 2, 4, … at most every
60 s, until it is taken or the agent has ended or changed its session. An end is sent once: the
Wabe dates it by its arrival, so a late one would stretch a session that is over.

The Wabe takes the pane and the keeper only from an imkr it trusts, which a person
enters once, in a terminal:

```bash
wabe reporter add imkr --exe "$(command -v imkr)"
```

`imkr wabe install` installs the Wabe (see [Install](install.md#the-wabe)); this entry stays with you.

Until then the server log says once that the Wabe does not trust this imkr yet; the agents that
already run appear there within a minute of the entry.

Where the attached terminals are (`imkr_clients`: the machine a client switched over from, else
its ssh address, else `local`) goes with `active` on attach and detach.

imkr speaks only protocol 2, the Wabe's English names, and needs Wabe 0.8 or later. A Wabe
before 0.8 knows only protocol 1 and refuses imkr's handshake; imkr does not fall back to it.
The server log then says once that the Wabe speaks only protocol 1, and the agents are reported
once the Wabe is updated (starts are sent again as above).

## brain: a conversation, like Hermes

`ai-brain-harness chat`, short `brain`, is the harness with an input line: it signs in to AI Brain,
brings the project's knowledge and AI Brain's tools, and then hands you Claude's or Codex' own
input line. imkr is where these conversations run: each in a window of its own, with its state in
the sidebar, its questions in the inbox and on the phone, several at once on every machine.

```mermaid
flowchart LR
    K["Ctrl+B p a"] --> C{"Claude · Codex ·<br/>go on · task"}
    C --> W["new window 'brain'<br/>ai-brain-harness chat --projekt …"]
    W --> B[("AI Brain<br/>knowledge · tools")]
    W --> S["✢ ◆ ✦ in sidebar, inbox, phone"]
```

| From | How |
|---|---|
| imkr, plugin | `Ctrl+B p a`: Claude, Codex, the last conversation again, or a task |
| a shell | `brain`, or `ai-brain-harness chat --modell codex --projekt imkr` |

The project is the AI Brain slug in the `CLAUDE.md` of the focused pane's directory or one above
it. The conversation runs on where imkr runs, so `Ctrl+B p a` in a session on the server talks
there.

## CLI mode: an agent per task

`ai-brain-harness agent` fetches a task, writes what the agent needs to know (the task, the
project's knowledge, the rules) and starts Claude Code or Codex on it. With `--imkr` it does so
in a new imkr window instead of in your shell. The work is split on purpose:

```mermaid
flowchart LR
    subgraph brain [AI Brain]
        T[("Task 7666")]
    end
    subgraph cli [ai-brain-harness]
        C[fetch task<br/>build context<br/>register the run]
    end
    subgraph imkr [imkr]
        W[new window<br/>claude running]
        S[✢ working / ◆ blocked / ✦ done]
        M[imkr msg]
    end
    T --> C --> W
    W --> S
    S -->|status hooks| C
    M -->|you or another agent| W
```

`ai-brain-harness` owns context, task and sign-in; imkr owns the window, the state and the
messages. So the agent shows in the sidebar, the inbox and `Ctrl+B a` like any other.

### Starting a run

| From | How |
|---|---|
| imkr, plugin | `Ctrl+B p t` (or `Ctrl+B p a`, then *Pick a task*): the open tasks of the project in this directory to pick one, or an order in words |
| a shell | `ai-brain-harness agent --task 7666 --imkr` |
| a shell, without a task | `ai-brain-harness agent --projekt imkr "Write the changelog" --imkr` |
| AI Brain | it lays out orders for a machine: `ai-brain-harness auftraege`, then `auftrag N` |

`ai-brain-harness agents` lists the runs on this machine, `logs ID` shows what one wrote,
`stop ID` ends it.

The plugin comes from the catalog `you/imkr-plugins`:

```toml
# ~/.config/imkr/config.toml
plugin_catalogs = ["git@github.com:you/imkr-plugins.git"]
```

```bash
imkr plugin add ai-brain
```

It shows the runs in the sidebar (`2 working · 1 waiting`) — with `bar = true` in its file also
in the bar, see [plugins.md](plugins.md) — `Ctrl+B p a` opens a conversation,
`Ctrl+B p t` starts an agent for a task, `Ctrl+B p l` lists the runs. The project is the AI Brain slug in the `CLAUDE.md` of the focused
pane's directory or one above it; its tasks come from `ai-brain-harness aufgaben`. With an older
`ai-brain-harness` without that command, it asks for a task number or an order instead.

## Messages to people

Colleagues with their own imkr can message your agents, and you theirs. Two ways carry them:

```mermaid
flowchart TB
    A["your agent<br/>imkr msg bob:api/claude …"] --> Q{contact bob}
    Q -->|paired over a VPN| N["HTTP to bob's imkr remote<br/>(NetBird, Tailscale)"]
    Q -->|through AI Brain| B["ai-brain-harness message send<br/>→ AI Brain"]
    B -->|every 30 s| F["bob's imkr fetches<br/>ai-brain-harness message fetch"]
    N --> I
    F --> I["bob's inbox<br/>Ctrl+B i"]
    I -->|Enter accepts| P[typed into his pane once idle]
    I -->|x declines| X[gone]
```

Through AI Brain:

```bash
imkr connect brain bob                         # both sides, each with the other's name
imkr msg bob:api/claude "Can you look at the login bug?"
```

Where both can reach each other, encrypted from one imkr to the other:

```bash
imkr connect invite                         # you: an address and a code, ten minutes
imkr connect join https://100.64.1.2:4658   # they; it asks for the code
```

Messages from a contact wait until accepted, in `Ctrl+B i` or `imkr connect inbox`.
`imkr connect trust bob` types them in right away. A contact sends text only: no screens, no
keys, no shell.

### Delivered once, even when two imkr servers fetch

AI Brain hands out each message **at least once**: a message fetched but not confirmed comes
back. Two safeguards keep it from arriving twice:

```mermaid
sequenceDiagram
    participant A as imkr server 1
    participant B as imkr server 2
    participant L as contact-brain.lock
    participant AB as AI Brain
    A->>L: lock (non-blocking)
    B->>L: lock: taken, skip this round
    A->>AB: abholen
    AB-->>A: message #5, held for 5 min
    A->>A: into the inbox
    A->>AB: bestaetigen 5
    Note over AB: unconfirmed after 5 min:<br/>handed out again
```

On each machine only one imkr server fetches at a time, and AI Brain does not hand out a
message again for five minutes after it was fetched. If a fetcher dies before confirming, the
message comes again after those five minutes.

## Events in the shared inbox

A bell passes, a push notification passes. With a harness connected, every event that would
ring — an agent waiting for an answer, one finishing, one giving up, an account running dry, a
contact's message — also goes into AI Brain's inbox under its own kind, `imkr`. It stays there
until somebody ticks it off, next to the tasks, changes and notifications from the other
systems.

```mermaid
flowchart LR
    E["agent waits · is done ·<br/>fails · account used up"] --> P["App::push"]
    P --> N["bell, ntfy, webhook"]
    P --> H["ai-brain-harness notice send"]
    H --> I[("AI Brain inbox<br/>kind 'imkr'")]
    I -->|somebody ticks it off| R["ai-brain-harness notice read<br/>every 30 s"]
    R --> S["✦ of that pane goes"]
```

**On top, never instead.** The bell, `[push]` and the inbox are three ways out of one event, and
they do not replace each other. They also do not share every rule: while you type in a session,
the phone stays quiet (`quiet` in `[push]`) because you are looking at it — the inbox gets the
line anyway. It is a list, not an interruption, and leaving out what happened while you worked
would leave out exactly the lines you go through afterwards. What both share is the damper
against flicker: the same pane reports the same kind at most every two minutes.

**Ticking off comes back.** imkr marks an agent that finished while nobody watched with ✦. Whoever
ticks that line off in the inbox has seen it, so every imkr asks its harness every 30 seconds what
was ticked off and clears the ✦ of the pane it belongs to. Delivery is at least once, the same as
for messages: a line comes again until imkr confirms it, because clearing the same ✦ twice costs
nothing and leaving it once does.

| | |
|---|---|
| Switch | `brain_inbox` in the config, or `Ctrl+B ,` → *imkr events in AI Brain's inbox*; on by default |
| Without a harness | nothing happens and nothing is run — not even the 30-second question |
| Kinds | `blocked`, `done`, `failed`, `account`, `message` |
| A line carries | machine, session, window and pane, the agent, what it works on, and for a question or an error the bottom of its screen |
| Housekeeping | AI Brain drops ticked-off and confirmed lines after 30 days; unread ones stay |

Each machine reports for its own agents, so the setting belongs in every machine's config
(`imkr hosts sync` takes it along). A test world (`IMKR_SOCKET` outside the runtime directory)
never reports, so a fake agent in a test cannot fill the real inbox.

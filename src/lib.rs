mod account;
mod agent;
mod app;
mod bindings;
mod board;
mod boot;
mod brain;
mod builds;
mod channel;
mod checkpoint;
mod cli;
mod client;
mod clipboard;
mod codex_turn;
mod completions;
mod config;
mod contacts;
mod conversation;
mod curl;
mod desktop;
mod dialog;
mod fdpass;
mod feed;
mod filetree;
mod graphics;
mod handoff;
mod heard;
mod keeper;
mod keys;
mod layout;
mod links;
mod live;
mod locks;
mod login;
mod machines;
mod mailstore;
mod mcp;
mod menu;
mod migrate;
mod mouse;
mod moved;
mod pairing;
mod pane;
mod persist;
mod plain;
mod platform;
mod plugin;
mod protocol;
mod push;
mod question;
mod reconnect;
mod release;
mod remote;
mod remote_tls;
mod render;
mod reply;
mod review;
mod reviewer;
mod roles;
mod screen;
mod seen;
mod server;
mod settings;
mod shapes;
mod share;
mod sidebar;
mod sittings;
mod spawn_request;
mod styled;
mod surface;
mod template;
mod term;
#[cfg(test)]
mod testdir;
mod theme;
mod tmux;
mod transcribe;
mod upgrade;
mod usage;
mod wabe;
mod webpush;
mod workspace;
mod worktree;

/// Counts what the calling thread allocates, for tests that hold a hot
/// path to a budget (`allocated`).
#[cfg(test)]
mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static BYTES: Cell<usize> = const { Cell::new(0) };
    }

    pub struct Counting;

    // SAFETY: every call is passed on to `System` unchanged; only a
    // thread-local counter is added, which allocates nothing itself.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            BYTES.with(|b| b.set(b.get() + layout.size()));
            // SAFETY: the caller's contract for `alloc`, passed on.
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            // SAFETY: `ptr` came from `System` with this layout.
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            BYTES.with(|b| b.set(b.get() + new_size));
            // SAFETY: the caller's contract for `realloc`, passed on.
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    /// The bytes `f` allocates on this thread.
    pub fn allocated<T>(f: impl FnOnce() -> T) -> usize {
        let before = BYTES.with(Cell::get);
        drop(f());
        BYTES.with(Cell::get) - before
    }
}

use anyhow::{Result, bail};

use crate::client::Wanted;

/// For programs that show imkr in a window of their own: they bring a
/// `Surface` and `attach` runs imkr's client on it. What the client writes
/// there is read with `grid`, the terminal imkr has for its panes.
pub mod embed {
    pub use crate::client::{Ended, Remote, Wanted, attach};
    pub use crate::protocol::{set_own_exe, test_socket, valid_host_name, valid_session_name};
    pub use crate::surface::Surface;
    /// The events a `Surface` hands on, in the version imkr sends them in.
    pub use crossterm::event;

    /// The screen: the cells `grid::Parser` makes of what was written, and
    /// the colours of the terminal around them.
    pub mod grid {
        pub use crate::term::{Cell, Color, Parser};
        pub use crate::theme::{FollowedColours, Rgb, TerminalColours};
    }

    /// Copies among what was written, `Osc52Scanner` finds them and
    /// `copied` reads one.
    pub mod clipboard {
        pub use crate::clipboard::{Osc52Scanner, copied};
    }

    /// Pictures among what was written: `Scanner` finds the commands of
    /// kitty's graphics protocol. Show only what `Command::sends_data`.
    pub mod graphics {
        pub use crate::graphics::{Chunk, Command, Scanner};
    }

    /// Text from elsewhere made safe to show: an error, a title.
    pub mod plain {
        pub use crate::plain::line;
    }

    /// Where imkr's config is: a program built on imkr keeps its own file
    /// beside it.
    pub use crate::config::path as config_path;
}

const USAGE: &str = "\
Usage: imkr [-s NAME] [command]

-s NAME picks a session, e.g. `imkr -s work`. Without it imkr goes to the
session used last, else to one that runs there, else asks for a name.

Commands:
  (none)        attach to the session, or start it
  attach [-d]   attach to the session (`attach -t NAME` works too), -d detaches
                other terminals attached to it
  --host HOST   with or without attach: the session on HOST, through ssh. imkr
                runs there, this terminal stays the client (keys, clipboard,
                images). E.g. `imkr --host server -s work`
  proxy [--start]
                connect stdin/stdout to the session, used by --host
  ls [--json]   list the running sessions, with who each was started for
  dirs [DIR]    the directories in DIR (or the one on stdin) as JSON, for
                completing a session's directory from another machine
  hive ls       list the hives: saved groups of sessions
  hive save [NAME]
                save every running session as a hive (default `last`)
  hive restore [NAME] [--from HOST] [--take MACHINE]
                bring a hive back on every machine in it: missing sessions
                start, machines that are off show as offline. --from fetches
                it first (a new machine), --take restores that machine's
                sessions here (one that replaces it)
  hive switch NAME [--yes]
                only that hive: bring it back, end every other running
                session on its machines (into `last`), after asking
  hive rm NAME  delete a hive, running sessions keep running
  hive rename OLD NEW
                rename a hive
  save, restore short for `hive save` and `hive restore`
  plugins       list the plugins (~/.config/imkr/plugins/*.toml) and broken files
  plugin add SOURCE|NAME [--yes] | update [NAME] | rm NAME
                plugins from a git repository (URL or GitHub owner/repo[/dir]),
                a directory, or by name from a catalog; shown before they are added
  plugin search [WORD] | market
                what the plugin catalogs offer (`plugin_catalogs`)
  account [ls [--json]] | add claude|codex NAME [--url URL --model M --token-stdin]
          | login NAME | rm NAME | sync | env NAME | run NAME -- CMD
          | use NAME (new shells here) | switch NAME [--pane N] [--json] [--brief FILE] [--dir DIR] [--source-session UUID] (agent now)
          | default [NAME] (new shells everywhere here start in it)
          | usage [--json] (each account's limits and the tokens used)
                several Claude Code and Codex accounts on this machine,
                subscriptions or providers (OpenRouter, Ollama)
  revive NAME|ID
                bring back a session that stopped (reboot, crash) or was
                closed, without attaching; `ls` lists them with ◌; an ID from
                `imkr archive` picks one archived session, also one of several
                of a name (it comes back with a number when its name is taken)
  forget NAME|ID
                forget such a session: its saved layout is deleted
  boot [status] whether the sessions come back at boot without a client
                (setting revive_at_boot: a systemd user unit), what is missing
  boot run      what that unit runs: the sessions that stopped with the
                machine back, layout and shells
  template ls   list the session templates (~/.config/imkr/templates/*.toml)
  template save NAME
                save this session's windows, splits and agents as template NAME
  template start NAME [SESSION]
                start session SESSION (default: the template's name) from it
  hosts [add NAME [ADDRESS] [--user USER] | rm NAME|ID]
                the other machines shown, from the settings, remembered and
                from the register the machines share; ADDRESS for one ssh
                does not know by its name; rm takes it out on all of them
  hosts pair [--listen ADDR[:PORT]]
                let a new machine in: shows a code for 10 minutes and waits
                on the VPN address (or 127.0.0.1) for `hosts join`; ADDR may
                be this machine's in the local network
  hosts join ADDRESS
                on the new machine: pair, encrypted, with the one showing a
                code; it asks for the code, or reads it from stdin; both
                let each other in with their own key ~/.ssh/imkr-ID (made
                if missing), and the key travels with the register to all
                your machines; `hosts rm` takes it out everywhere again
  hosts key     make this machine's own key and send it with the register,
                for machines set up by hand before pairing existed
  hosts sync [--wabe]
                the latest release on every one of them: installed where
                imkr is missing, upgraded with its sessions elsewhere, and
                how the Wabe there stands; --wabe then also runs `imkr wabe
                install` on each, over your own ssh login
  hosts vpn     the machines of your Tailscale network, and which imkr
                uses (also `hosts tailnet`); NetBird peers are not listed
  settings sync [--yes] [HOST…]
                settings with the other machines: config (without name,
                hosts, remote), templates, layouts, own plugins; what one
                side changed since the last sync wins, backed up first
  settings check
                which lines of the config do not apply as written (a value
                imkr cannot use, an unknown key, a line that is not TOML),
                with file:line and what applies instead; every other
                setting applies. Every command says this once per state of
                the file on stderr
  remote [--listen ADDR[:PORT]]
                this machine's sessions and agents on a phone, in the app
                or a browser, on the VPN address (Tailscale, NetBird) or
                127.0.0.1
  remote pair | devices | forget NAME|all
                pair a phone (a code for ten minutes), list or remove them
  remote rotate-cert
                a new certificate for the apps' TLS port: every app
                paired before has to pair again
  remote page | state | send
                the page, what it shows (JSON), type into a pane (JSON on
                stdin): for ai-brain-harness, which shows it in AI Brain
  rename-session NAME
                rename the session (`-s OLD rename-session NEW` for another)
  set-parent MACHINE:SESSION/PANE | --none
                the pane the session was started for, the one it hangs
                under in every list (`-s NAME set-parent …` for another)
  kill-server   shut down the session's server and every pane in it
  update        move every running session (or the one of -s) to this
                binary, e.g. after `cargo install`; panes, programs and
                screens stay
  keys          list the key bindings
  upgrade       download the latest release, replace this binary and
                move every running session (or the one of -s) to it; then
                says how the Wabe stands, as `imkr wabe` does
  wabe          whether this machine's Wabe is there and new enough for
                imkr (0.8.0 or later, protocol 2); installs nothing, exits
                1 if imkr's agents do not reach it
  wabe install  install or upgrade the Wabe (Linux on x86_64 with systemd):
                downloads the version this imkr was built for, checks it
                and runs the Wabe's own install.sh, which goes back by
                itself if the new one does not answer
  version       print the version

For scripts and agents:
  list [--json]                         list the panes with program and agent state
  status <working|blocked|idle|clear>   report this pane's agent state (for hooks)
  send --pane N [--no-enter] [--stdin] [--append | --clear] [--from ADDRESS] [--] <text>
                type text into a pane; refuses if something unsent stands in
                its input line or imkr cannot see that line, --append types
                anyway, --clear throws away a line imkr typed in itself
                first (alone: only that, nothing sent); `imkr mail` shows
                who typed. A word like --this that is no option is refused,
                not typed: text that begins with -- goes after a lone --.
                `send --help` prints the usage, and so do msg, read, spawn
                and keeper. --pane is needed, also for the own pane: up to
                0.21.114 a missing one meant this pane. Refuses always,
                also with --append, while the pane asks for rights (trust
                a folder, a permission): those are the user's to answer
  send --pane N --key NAME[,NAME...]
                named keys for a menu or dialog: up down left right enter
                esc tab shift-tab space home end pageup pagedown 0-9; none
                while the pane asks for rights
  checkpoints [ls]
                the checkpoints of the repository here: its state after
                each agent turn, with the setting on, numbered per agent
  checkpoints diff N [-- PATH...]
                what changed in the files since checkpoint N, new ones
                too; NAME:N when several agents have some
  checkpoints restore N [--yes] [-- PATH...]
                bring the files back as they were at checkpoint N, after a
                question or with --yes. Keeps the state before and says
                how to undo it. Refuses while an agent works here or a
                merge is open, and never overwrites an ignored file;
                branch, index and commits stay as they are
  run [--pane N] [--timeout S] -- command
                type command into the pane's shell, wait until it ends,
                print its output and exit with its code
  wait [--pane N] [--timeout S]
                without --until: wait for the command running in the
                pane's shell, print its output and exit with its code
  shell-integration zsh|bash
                what to eval in ~/.zshrc or ~/.bashrc for run and wait
  completions zsh|bash
                Tab completion for imkr: commands, options and the names of
                sessions, hosts, hives, accounts …; eval in ~/.zshrc or ~/.bashrc
  mcp           serve imkr's commands as MCP tools on stdin/stdout, for
                agents: claude mcp add imkr -- imkr mcp
  layout ls | save NAME | NAME
                the layouts (presets as in tmux, and saved ones), or save
                the active window's, or give it one; its programs run on
  conversation ADDRESS [--json] [--follow] [--last N]
                what an agent and its user said, what it did and what it
                waits for, from the agent's own transcript (Claude Code,
                Codex; else the last words on its screen); --follow goes
                on with what comes. For programs --json, then --since the
                `cursor` of the answer before: only what changed;
                --before or --entry with an entry's `order`: what came
                before it, or it alone with its texts uncut
  explain [--pane N] [--json]
                why a pane counts as the agent it is, in its state
  operator [--json] [--here]
                the machine the user sits at: where they last typed, asked
                of the sessions here and of the other machines (`--here`:
                only here); with `via`, the name it reaches this one by
  builds [--status | --json | --follow]
                what the build tool runs on which machine, what waits for a
                slot, for how long still, and how the last runs ended, from
                what it wrote here and on the other machines; --status one
                line for a plugin, --follow stays and draws anew
  screen status [--json]
                whether an agent may see and drive this machine's screen:
                the backend, the screens with their logical size, the
                tools, whether the session is locked, the setting
                (`computer_use`) and the permission in force
  screen shot [--monitor M] [--width W] [--out PATH] [--json]
                a PNG of the screen, scaled down, with how its pixels map
                onto the coordinates `click` takes
  screen move X Y | click [X Y] [--button left|right|middle]
                | type TEXT | key KEYS…
                drive the screen, in logical coordinates per screen
  screen log [--lines N] | allow | refuse
                every action taken on this screen; the user's own answer
                when `computer_use` is `ask`
  share [--json] | setup [--yes] | set PATH | unset
        | elsewhere HOST PATH | elsewhere HOST --rm
                the folder where imkr puts files for you to look at, e.g.
                `screen shot --save`: an SMB or NFS mount, Syncthing,
                Nextcloud or a plain folder. `setup` offers the ones this
                machine has. It lives in ~/.config/share-dir.toml (`dir`,
                and `[elsewhere]` for the same folder on your other
                machines), which other programs read and write too
  --host H screen …
                the screen of machine H, through the same ssh way
  archive [ls | export | drop NAME SAVED_AT]
                ended sessions older than the ten in `last`, and those set
                aside for a new session of their name, by hive, on every
                machine, each with its id
  cp SOURCE… DEST
                copy files like scp: machine:path, or @pane (@3, @api/claude,
                @server:api/claude) for that pane's directory, @pane::sub/path
                below it
  keeper [NAME] [--host H] [--dir DIR] [--account A]
                a keeper session (`keeper`, else `keeper-2` …): its agent
                only steers, starting with the `keeper` skill (`imkr skill
                keeper --install`, or AI Brain's) and its folder <state>/keeper/NAME (briefings/,
                befehle/, keeper-stand.md); goes there when typed in a terminal.
                --account starts the agent in that account (NAME or
                TOOL:NAME, logged in). Keepers' sessions are marked ⚑ and
                listed first everywhere; in Ctrl+B S, f marks one
  keeper --mark [SESSION] | --unmark [SESSION]
                mark a session (this one without a name) as a keeper's
                afterwards, or take the mark off
  spawn NAME --brief FILE|- [--role ROLE[+ROLE…]] [--host H] [--dir REPO]
        [--worktree] [--task N] [--keeper K] [--account A]
        [--request-id ID] [--json]
                a bee: session NAME with the default agent (in a new git
                worktree NAME with --worktree), which gets the briefing as
                its first message from this pane once it is ready, the
                text of its roles in front (see roles); noted
                in the keeper's bees.json (this session's, or K's) and
                shown in Ctrl+B O. --account as for keeper, or just the
                agent (--account codex, pi, or one of [agent_commands]);
                without it the agent its roles suggest, else the agent that
                calls spawn (a codex keeper's bees are codex), in its account
                while that is below 90 %, else the freest. Prints
                its address once its agent took the briefing. An agent
                that asks something first (trust the folder?) or does not
                show it is ready (its input line drawn, or idle said by
                its hook) within 2 minutes is left as it is, nothing
                typed: exit 1. One whose briefing stays unsent in its
                input line for 40 s (Enter sent again included) has not
                begun: exit 1, and what to send. A --dir that is not
                there (~ is the target machine's home) starts nothing.
                --request-id: called again with the same ID (letters,
                digits, - and _), as its answer was lost, it prints the
                bee that ID started and starts none; kept for a week
  spawn NAME --role reviewer[+ROLE…] --commits A..B [--level kurz|voll]
        [--print] [--dir REPO] [--brief FILE|-] [same options]
                a review bee (alias pruefer): imkr fixes the range to its
                commit ids, makes a detached review tree
                .worktrees/<repo>/review-NAME on its last commit and writes
                the briefing itself: range, the project's rules and skills
                (named, not copied; missing ones said), its check commands
                ([review] commands in .imkr.toml, else AGENTS.md/CLAUDE.md,
                else the manifests), the steps of the level (voll by
                default) and the limits. Rust builds in a review target
                shared beside the worktrees. --brief adds to it, --print
                only shows it. Template: reviewer.briefing.md in a layer of
                roles
  roles [--dir DIR] [--json] | roles show ROLE[+ROLE…] [--dir DIR]
                the roles for spawn --role and the layer each comes from:
                built in (builder, pentester, reviewer, writer), roles/
                beside the config, .imkr/roles/ in the project (of DIR or
                here); the later wins. A role is NAME.md, plain text with
                an optional head between --- lines: description, inherits
                (roles first put in front; its own name is the same role a
                layer further down), skills (to load) and agent (a
                suggestion; --account wins). show prints the text a bee
                gets in front of its briefing
  fleet NAME [-n N] [--agent A] PROMPT
                N agents (3, claude) on the same prompt, each in a worktree
                window NAME-1 …; `fleet NAME --diff` compares what they did
  worktree NAME [-- command]
                a new window in git worktree .worktrees/<repo>/NAME on
                branch NAME (a new one from upstream, fetched first),
                beside the repository here (or [worktree] dir), running
                command or a shell;
                [worktree] in the config and .imkr.toml copy files over
  worktree ls [--json] | merge NAME | rm NAME [--force]
                the worktrees with what is not merged; merge into the
                branch checked out here, then remove; remove worktree,
                window and branch (refused with work not merged)
  subscribe [--snapshot]
                what changes, as JSON lines: agent states, panes opened,
                closed and moved, in every session here (-s: only that one)
  agents [--all] [--json] [--by A]      every agent in every session here, with
                                        --all also on the other machines, and
                                        its address for msg; --by only those in
                                        sessions started for that pane
  push test                             send a test push the way [push] in the
                                        config says (ntfy, webhook) and to the
                                        paired phones that take notifications:
                                        agents that need you, fail or run out
                                        reach the phone
  mail [--follow] [--json] [ADDRESS]    the messages of a session: what came in,
                                        what still waits and why, and what
                                        reached its agent (typed in, or fetched
                                        by its own hook). --follow keeps showing
                                        it; ADDRESS narrows it to one pane, on
                                        another machine too
  answer add|drop|reply|ls              the keeper's answers to your questions,
                                        A1, A2 … per session (alias antwort):
                                        add --q QUESTION ANSWER, or add --stdin
                                        (first line the question), drop A3,
                                        reply A3 TEXT (tells the keeper), ls
                                        [--all] [--json] [--follow]; the
                                        keeper's dialog (Ctrl+B K) shows them
                                        after your answers, Tab there
  question add|answer|drop|ls|dialog|pane
                                        the questions a keeper still has to ask
                                        the user, F1, F2 … per session (alias
                                        frage): add [--from WHERE] [--recommend
                                        TEXT] [--ref F3] TEXT, answer F3 ANSWER
                                        (word for word), drop F3 [--by F5], ls
                                        [--all] [--json] [--follow]; ?N at the
                                        session in the sidebar, dialog [SESSION]
                                        (Ctrl+B K) to read and answer them;
                                        pane puts them above the keeper's
                                        message pane
  msg [--wait] [--confirm] <to> <text>  message an agent: <to> is a pane number,
                                        name or program, `session/<to>` or
                                        `machine:session/<to>`. Typed in once it
                                        is idle, never into a question and never
                                        into a line you began; Claude Code with
                                        imkr's hooks gets it without anything
                                        being typed at all. Typed in is not
                                        arrived: --confirm waits for the agent's
                                        own word and fails if it never comes,
                                        and you are told if a message has not
                                        arrived in ten minutes; --wait waits
                                        until its agent is done and prints the
                                        answer alone: exit 0 answered, 1 failed
                                        or not arrived, 2 it asks something, the
                                        question on stdout; the rest on stderr
  skill [keeper] [--install]            the guide for agents driving imkr (or
                                        the keeper's), or install them as Claude
                                        Code skills (an existing keeper skill stays)
  notify [--title T] [--pane N] <text>  show a notification (desktop, terminal or
                                        off, as set in the settings)
  new [--float] [--window N] [--dir D] [--focus] [--name NAME] [--start]
      [--new | --resume] [--by ADDRESS] [-- command args...]
                                        start a command in a new pane (window 0:
                                        a new window); --focus goes there,
                                        --name names a new window; --start
                                        starts the session first if it does not
                                        run, and with window 0 the command then
                                        takes the place of the empty shell it
                                        starts with, in window 1 (typed into
                                        it); without --window it gets a pane
                                        beside that shell. --by ADDRESS
                                        marks the session as started for that
                                        pane (`machine:session/pane`): the
                                        lists show it under its orchestrator.
                                        From a pane, --start sets it by itself.
                                        A session of the name that stopped or
                                        was closed never comes back by itself:
                                        --new starts empty (the old one goes
                                        into the archive, one running gets a
                                        number), --resume brings it back;
                                        without either it asks, or in a script
                                        stops with that hint
  --host H new [--dir D] [-- command]   a window here whose program runs on H
  start [NAME] --dir DIR [--shell] [--message -] [--json]
                                        a session in DIR (its name without NAME)
                                        with the default agent, or a shell; the
                                        message on stdin is typed in once the
                                        agent is ready, never into a question
  split [--pane N] [--below | --window] a shell in a new pane beside or below
                                        pane N, or in a new window, in its folder
  close --pane N | --window N           close a pane, or a window with its panes;
                                        not the last (that is kill-server)
  note [--pane N] [<text> | ls]          put a thought on a pane's notepad
                                        (Ctrl+B t), or list it; its agent
                                        is not told
  notepad [--pane N] [--json] [add | send I | rm I]
                                        a pane's notepad, numbered: add a note
                                        (text on stdin), hand note I to its
                                        agent once it is idle, or remove it
  later [--clear] [--by NAME]           mark this session ◷ later at the
                                        computer in every list, or take the
                                        mark off
  rename [--pane N | --window N] [--clear | <name>]
                                        name a pane or a window
  move-window [--window N] <session>    move a window with its running panes to
                                        another session, started if needed
  popup [--name N] [--title T] [-- command args...]
                                        show or hide a popup running the command,
                                        started the first time; Ctrl+B Space too
  connect [invite [--renew NAME] | join URL [--renew NAME] | brain PERSON
          | fetch | inbox | accept ID | decline ID | trust NAME | untrust NAME
          | rm NAME]
                other people's imkrs: pair once with a code, encrypted (`remote`
                must be on; `join` asks for the code; `--renew` for a contact
                from before 0.21.228), or through AI Brain (`brain`, needs
                ai-brain-harness), then `msg NAME:session/pane` both ways;
                their messages wait for you
  outbox        messages waiting here for machines out of reach (they
                pick them up when they next ask this machine), and those
                that came back because they could not be delivered there
  read [ADDRESS|--pane N] [--lines N]   print a pane's screen (here, another session or machine)
  scroll [--pane N] LINES               turn the wheel over a pane for its program
                                        (up, negative down): how a phone scrolls an agent
  tap ADDRESS [--every MS] [--max BYTES]
                                        show a pane to a program: JSON lines out
                                        (screen, out, gap, exit), input as JSON lines in
  wait [--pane N] --until <state> [--timeout S]
                                        wait for an agent: working, blocked, idle,
                                        done, or ready (idle or done)
  hooks [--install]                     print the Claude Code hooks for status, or
                                        install them into ~/.claude
  help          show this help

Inside imkr, Ctrl+B then q opens the quit menu: detach, close the pane or end the
session. Ctrl+B then d detaches right away, the shells keep running.";

/// Where a command runs, as given on its line.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Placed {
    /// `--host HOST` / `-H HOST`: the session on that machine, through ssh.
    pub(crate) host: Option<String>,
    /// `-s NAME` / `--session NAME` anywhere, or `attach -t NAME` as in tmux.
    pub(crate) session: Option<String>,
}

/// Takes host and session out of `args`, wherever they stand: what is
/// left is the command. `main` runs by it, and the ssh gate
/// (`pairing::allowed`) judges a command by what it leaves, so both read
/// one line the same way.
pub(crate) fn take_placed(args: &mut Vec<String>) -> Result<Placed> {
    let host = match args.iter().position(|a| a == "--host" || a == "-H") {
        Some(i) => {
            let Some(host) = args.get(i + 1).cloned() else {
                bail!("{} needs a host", args[i]);
            };
            if !protocol::valid_host_name(&host) {
                bail!("{host:?} is no host name");
            }
            args.drain(i..=i + 1);
            Some(host)
        }
        None => None,
    };
    let mut session = None;
    if let Some(i) = args.iter().position(|a| {
        a == "-s"
            || a == "--session"
            || (a == "-t" && args.first().is_some_and(|c| c == "attach" || c == "a"))
    }) {
        let Some(name) = args.get(i + 1).cloned() else {
            bail!("{} needs a session name", args[i]);
        };
        if !protocol::valid_session_name(&name) {
            bail!("{name:?} is no session name: letters, digits, - and _ only");
        }
        args.drain(i..=i + 1);
        session = Some(name);
    }
    Ok(Placed { host, session })
}

/// The `imkr` program: runs the command on this process's command line.
pub fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // It may quote another machine or a program.
        Err(e) => {
            eprintln!("Error: {}", plain::output(&format!("{e:?}")));
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    // Before anything can replace the binary: macOS has no other way to
    // tell later that it was (`Terminal::follow_update`).
    platform::remember_exe();
    // Codex's command runner sets NO_COLOR for captured command output.
    // A server started from it is an interactive terminal for the user,
    // not captured output: inheriting it hides both imkr's menu highlights
    // and its programs' colours. Do this before any threads or colour caches
    // are created, including on live update of an affected server. An
    // ordinary user's NO_COLOR (without Codex's runner marker) still applies.
    if std::env::args().skip(1).eq(["server"]) && std::env::var("CODEX_CI").as_deref() == Ok("1") {
        // SAFETY: main has not started any threads yet.
        unsafe { std::env::remove_var("NO_COLOR") };
    }
    // A pane here is no other machine, whoever started its session: an imkr
    // up to 0.21.228 left it the variable.
    if std::env::var_os("IMKR_PANE").is_some() {
        pairing::leave_gate();
    }
    // A client that started itself again after an update goes back to where
    // it was.
    if std::env::var_os("IMKR_REEXEC").is_some() {
        let remote = client::reexec_target();
        return client::run(Wanted {
            remote,
            start: true,
            ..Wanted::default()
        });
    }
    // Run as `tmux` by programs in panes, with the tmux shim on.
    if std::env::args()
        .next()
        .is_some_and(|argv0| argv0.rsplit('/').next() == Some("tmux"))
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let whole = [&["tmux".to_owned()], args.as_slice()].concat();
        // SAFETY: nothing else runs yet, no thread can read the environment
        // while it changes.
        unsafe { cli::follow_codex(&whole)? };
        std::process::exit(tmux::run(&args));
    }
    // Settings and files of `imkr remote` from before it had that name.
    if let Err(e) = migrate::run() {
        eprintln!("imkr: renaming the `web` settings to `remote`: {e:#}");
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let Placed { host, session } = take_placed(&mut args)?;
    // SAFETY: nothing else runs yet, no thread can read the environment
    // while it changes.
    unsafe { cli::follow_codex(&args)? };
    // The session asked from, before `-s` changes it: a hosted window
    // shows up there, and `imkr new` marks the session it starts as that
    // pane's.
    let here = protocol::socket_path().ok();
    // SAFETY: nothing else runs yet, no thread can read the environment
    // while it changes.
    unsafe { protocol::follow_renamed_session() };
    protocol::remember_caller();
    if let Some(name) = &session {
        // SAFETY: nothing else runs yet, no thread can read the
        // environment while it changes.
        unsafe {
            std::env::set_var("IMKR_SESSION", name);
            std::env::remove_var("IMKR_SOCKET");
        }
    }
    // Plain `imkr` goes where it was last; a session or host given wins.
    let last = session.is_none() && host.is_none() && std::env::var_os("IMKR_SOCKET").is_none();
    let chosen = session.clone();
    let remote = host.map(|host| client::Remote { host, session });
    // Rust ignores SIGPIPE, so `imkr account | head` died with a panic when
    // head closed the pipe. Commands that print end quietly instead, like
    // other tools, but only when their own output closes, not a pipe to ssh
    // that exits before it read the message. The ones that live on
    // connections (client, proxy, server, remote, hosted windows) keep
    // handling a closed one themselves.
    // `imkr remote page|state|send` only print, for ai-brain-harness.
    let prints = matches!(
        args.get(1).map(String::as_str),
        Some("page" | "state" | "send")
    );
    let lives_on_connections = match args.first().map(String::as_str) {
        Some("remote") => !prints,
        first => matches!(
            first,
            None | Some("attach" | "a" | "proxy" | "server" | "hosted" | "attach-pane" | "tap")
        ),
    };
    if !lives_on_connections {
        platform::end_when_stdout_closes();
    }
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => client::run(Wanted {
            remote,
            start: true,
            last,
            ..Wanted::default()
        }),
        ["attach" | "a"] => client::run(Wanted {
            remote,
            ..Wanted::default()
        }),
        ["attach" | "a", "-d"] => client::run(Wanted {
            remote,
            alone: true,
            ..Wanted::default()
        }),
        ["proxy"] => client::proxy(false),
        ["proxy", "--start"] => client::proxy(true),
        // A keeper or a bee on another machine: started there through ssh.
        ["keeper", ..] => keeper::keeper(&args[1..], remote.map(|r| r.host)),
        ["spawn", ..] => keeper::spawn(&args[1..], remote.map(|r| r.host)),
        ["roles", ..] => roles::command(&args[1..]),
        ["new", ..] if remote.is_some() => match (&here, &remote) {
            (Some(here), Some(remote)) => cli::new_hosted(here, remote, &args[1..]),
            _ => bail!("no session here to show the window in"),
        },
        // The screen of another machine: the command runs there, a
        // screenshot comes back as bytes.
        ["screen", ..] if remote.is_some() => {
            cli::screen(&args[1..], remote.as_ref().map(|r| r.host.as_str()))
        }
        _ if remote.is_some() => {
            bail!(
                "--host works with attach, new, screen, keeper and spawn only, run other commands there"
            )
        }
        ["kill-server"] => client::kill_server(),
        ["ls", ..] => cli::ls(&args[1..]),
        ["dirs"] => cli::dirs(None),
        ["dirs", parent] => cli::dirs(Some(parent)),
        ["keys"] => {
            print!("{}", bindings::reference());
            Ok(())
        }
        ["server"] => server::run(),
        ["status", ..] => cli::status(&args[1..]),
        ["list", ..] => cli::list(&args[1..]),
        ["send", ..] => cli::send(&args[1..]),
        ["msg", ..] => cli::msg(&args[1..]),
        ["mail", ..] => cli::mail(&args[1..]),
        ["conversation", ..] => cli::conversation(&args[1..]),
        ["question" | "frage", ..] => question::cli(&args[1..]),
        ["answer" | "antwort", ..] => reply::cli(&args[1..]),
        ["builds", ..] => builds::cli(&args[1..]),
        ["overdue", ..] => cli::overdue(&args[1..]),
        ["note", ..] => cli::note(&args[1..]),
        ["notepad", ..] => cli::notepad(&args[1..]),
        ["later", ..] => cli::later(&args[1..]),
        ["connect", ..] => cli::connect(&args[1..]),
        ["agents", ..] => cli::agents(&args[1..]),
        ["push", ..] => cli::push(&args[1..]),
        ["subscribe", ..] => cli::subscribe(&args[1..], chosen),
        ["worktree", ..] => cli::worktree(&args[1..]),
        ["fleet", ..] => cli::fleet(&args[1..]),
        ["cp", ..] => cli::cp(&args[1..]),
        ["explain", ..] => cli::explain(&args[1..]),
        ["operator", ..] => cli::operator(&args[1..]),
        ["archive", ..] => cli::archive(&args[1..]),
        ["layout", ..] => cli::layout(&args[1..]),
        ["screen", ..] => cli::screen(&args[1..], None),
        ["share", ..] => share::run(&args[1..]),
        ["mcp"] => mcp::serve(),
        ["run", ..] => cli::run(&args[1..]),
        ["shell-integration", ..] => cli::shell_integration(&args[1..]),
        ["completions", ..] => completions::script(&args[1..]),
        ["complete", ..] => completions::complete(&args[1..]),
        ["checkpoints", ..] => cli::checkpoints(&args[1..]),
        ["skill", ..] => cli::skill(&args[1..]),
        ["--skill"] => cli::skill(&[]),
        ["notify", ..] => cli::notify(&args[1..]),
        ["new", ..] => cli::new(&args[1..]),
        ["hosted", ..] => cli::hosted(&args[1..]),
        ["attach-pane", ..] => cli::attach_pane(&args[1..]),
        ["tap", ..] => cli::tap(&args[1..]),
        ["remote", ..] => remote::main(&args[1..]),
        ["rename", ..] => cli::rename(&args[1..]),
        ["move-window", ..] => cli::move_window(&args[1..]),
        ["popup", ..] => cli::popup(&args[1..]),
        ["hosts", ..] => cli::hosts(&args[1..]),
        ["gate", ..] => pairing::gate(&args[1..]),
        ["settings", ..] => cli::settings(&args[1..]),
        ["plugins" | "plugin"] | ["plugin", "ls"] => cli::plugins(),
        ["plugin", ..] => cli::plugin(&args[1..]),
        ["account" | "accounts", ..] => cli::account(&args[1..]),
        ["outbox", ..] => cli::outbox(&args[1..]),
        ["template", ..] => cli::template(&args[1..]),
        ["revive", name] => cli::revive(name),
        ["boot", ..] => boot::main(&args[1..]),
        ["forget", name] => cli::forget(name),
        ["read", ..] => cli::read(&args[1..]),
        ["scroll", ..] => cli::scroll(&args[1..]),
        ["split", ..] => cli::split(&args[1..]),
        ["close", ..] => cli::close(&args[1..]),
        ["start", ..] => cli::start(&args[1..]),
        ["wait", ..] => cli::wait(&args[1..]),
        ["hooks", ..] => cli::hooks(&args[1..]),
        ["update"] => cli::update(chosen),
        ["upgrade"] => release::upgrade(chosen),
        ["wabe"] => {
            wabe::check();
            Ok(())
        }
        ["wabe", "install"] => {
            wabe::install::run();
            Ok(())
        }
        ["hive", ..] => cli::hive(&args[1..]),
        ["save", ..] => cli::save(&args[1..]),
        ["restore", ..] => cli::restore(&args[1..]),
        ["rename-session", ..] => cli::rename_session(&args[1..]),
        ["set-parent", ..] => cli::set_parent(&args[1..]),
        ["version" | "-V" | "--version"] => {
            println!("imkr {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["help" | "-h" | "--help"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => bail!("unknown arguments: {}\n\n{USAGE}", args.join(" ")),
    }
}

#[cfg(test)]
mod tests {
    /// docs/src/commands.md is `imkr --help` as a page; written anew with
    /// `IMKR_WRITE_DOCS=1 cargo test docs_commands`.
    #[test]
    fn docs_commands_are_current() {
        let want = format!(
            "# Commands\n\nEvery command, as `imkr --help` prints it. Generated from `src/lib.rs`.\n\n```text\n{}\n```\n",
            super::USAGE.trim_end()
        );
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/docs/src/commands.md");
        if std::env::var_os("IMKR_WRITE_DOCS").is_some() {
            std::fs::write(path, &want).unwrap();
        }
        let have = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            have == want,
            "docs/src/commands.md is out of date: IMKR_WRITE_DOCS=1 cargo test docs_commands"
        );
    }
}

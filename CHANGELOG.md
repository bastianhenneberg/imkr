# Changelog

## 0.21.230 — 2027-01-02

- **Before you update:** update every machine before the next `imkr settings sync`, then look through
  `imkr hosts` for a machine that answers under two names. Contacts lost to a session named `contacts`
  are gone: pair them again (#2110). More on each below.
- Where a program hides its cursor, as Claude Code does, the terminal is told its place all the same. An
  input method shows what is being typed there, for Japanese or Chinese, and not where imkr drew last
  (#12303). The cursor stays hidden.
- Connecting to another machine, for a session or a hosted window, ends after a minute if the machine
  takes the connection but never answers; ssh waited for good (#2112). Time for a password or an
  unknown host key does not count, and a `ConnectTimeout` of your own in `~/.ssh/config` holds instead.
- `imkr-desktop` (#12303): imkr in a window of its own, without a terminal. An early version to build
  yourself on Linux, see `desktop/README.md`; packages come later.
- Switching to a hive leaves out a machine whose name can be none, as bringing one back already does
  (#2085).
- A command that Claude Code asks leave for can be allowed once or denied from the inbox
  (`Ctrl+B i`, then Ctrl+Y or Ctrl+N), for agents of this session (#764). The keys are there only
  while the whole command and all its dialog says stand in the inbox of a terminal that confirms
  what it shows, and exactly this dialog is on the pane's screen; whatever is typed in the pane goes
  first. So there are none in a client with an older imkr, in an imkr started in an ssh login (with
  `imkr --host` there are) or in a pane of imkr, in the whole session on a phone, and for a dialog
  taller than its pane: these are answered in the terminal. `imkr mail` keeps who answered what, and
  whether the agent took it. Run `imkr hooks --install` once more for it. Changed files, MCP tools,
  subagents and Codex are answered in the terminal as before, and there is no way to allow anything
  over the socket.
- A question of Claude Code or Codex that you end with `Esc` is over everywhere within about three
  seconds (#12321): the sidebar, the inbox, `imkr agents`, the phone and other machines showed the
  agent as blocked until its next prompt, and messages for it waited as long. They now go in a few
  seconds later. With something written in its input line it stays blocked until you send or empty
  that line: Claude Code and Codex may hold a question back while you write.
- An agent whose question is on the screen is blocked in every list, whatever a hook said after it
  (#12321): while one helper agent of Claude Code asked and another went on, the lists said done. The
  dialog that Claude Code 2.1.358 draws over a line you have begun is known too.
- A message for an agent was typed into a menu that was open there (#2115): with `/model` of Claude Code
  it was lost, and its Enter changed the model of every new session. Messages for Claude Code
  and Codex now wait while a menu or a dialog is open, and while their input line is not in sight, as
  in the transcript view or a pane too low for it: nobody can tell there what an Enter does. They
  wait too while you look at one of Claude Code's helpers, which would get them. `imkr mail` says why.
- imkr sees the input line of a Claude Code whose session has a name (`--name`, `/rename`), and of one
  with a status line that draws lines of its own (#12321). `imkr send` typed nothing there, and said
  that it cannot see the line, or that what the status line shows stood in it.
- `imkr spawn` no longer says that a briefing was typed in when it was held back, and no longer
  advises to send an Enter then. It says that the briefing waits, and where to see why.
- `imkr settings sync` writes a config only if a setting in it changes, so your comments in it stay, and
  counts as sent only what the other machine took.
- `imkr settings sync` takes a config with nothing in it for a missing one (#2093): it gets the settings of
  the other machine back instead of taking them out there. The same goes for one in which a setting was
  saved since: it says only what was set, not every default, and its first line says why. An empty
  `layouts.json`, template or plugin file counts as missing too.
- imkr writes its config, templates and saved layouts whole (#2093): a crash or a full disk in the middle
  of it left an empty or half a file. A config that is a link into your dotfiles stays one.
- More ways are closed in which a paired machine could pass for somebody else (#2082):
  - `imkr answer reply` from there told the keeper it was the user at this machine. It is now the user
    there, `the user at laptop, on Pixel 9`, so a machine named like a phone of yours does not pass for it.
  - A machine that took another one's name spoke for the user there. Now neither speaks for a user until
    one has another name; `imkr hosts` names both. If you installed a machine anew, take the old one out
    with `imkr hosts rm ID`, which is new.
    So that nobody takes a name over by saying that the other machine is gone or renamed, it stays with the
    machine first known by it until you take that one out here, pair the new one, or the first one itself
    logs in with a new name. After installing a machine anew, do one of the first two on each machine
    where it is to speak for you.
  - A machine could have the name of another one for its id, or answer with that one's id, and
    `imkr hosts rm` then took out the other one and left the one you meant with its login. Now all go that
    have the word as a name or an id, and it says which; where the name means two or may mean two, such as
    a machine renamed since and the next one of its old name, in any spelling, it asks for the id.
  - `--from` was only refused if it began with "the user". From another machine it now takes an address
    or that machine's user, nothing else, so an older imkr there that sends other words
    (`--from "nightly build"`) is refused. Other words from a pane come with the pane's address.
  - Its agents could pass for others: `--from imkr/0` or `--from laptop:imkr/0` from there stood as it was,
    like the keeper here or on your laptop. In the sender of an agent is now always the machine the
    message came from, under its name here. One that goes by this machine's name, or by that of another
    one known here before it, cannot write here until it has another `name`. Nor can one with the name
    of a host here that has not answered yet: reach it once, or pair it. No message is
    passed on to a third machine for a paired one any more, not for its agents and not by `imkr spawn` or
    `imkr remote send` either, as it would come from this one there.
  - It could go on to a third machine from here, with this one's login: read and type there with `imkr tap`
    or `--host`, copy files with `imkr cp`, and use its screen. None of imkr's own commands now opens an ssh
    connection from here to another machine for it (#2105). A bee it starts here in a new worktree still has git fetch from that
    repository's own remote, and `imkr upgrade` still downloads the release.
    Nor does it lead imkr there by its name: one that calls itself like a third machine is asked where its
    login comes from, not by that name, and a name that is an address is refused.
  - **Changed:** ssh is never given the bare name a machine gave itself (#2105). What was for a paired machine
    that called itself `nas` or `prod`, such as your answer or the report of a bee, went to whatever your
    ssh config or the DNS has for that name, also after an honest rename. Now it goes to the address known
    for that machine, or waits in `imkr outbox` until it asks; `imkr cp` copies nothing there while it
    is no host here. An address or `localhost` you type always goes there, also if a machine calls itself by it. A
    name it gave up is not the next machine's for a week. The agents of a paired machine write here only under
    a name that leads to it; those of one that is no host here and has no known address, or that is called
    like an entry of your ssh config, cannot, until you type `imkr hosts add NAME` or pair the two. Such a
    name has only plain letters, digits, `-`, `_` and `.`, for agents and to become a host here by itself.
  - `imkr hosts rm` and `hosts add` hold when the server goes through the register at that moment, as it does
    once a minute (#2105). It could write the old address back, and messages went to the machine just taken out.
    The same could happen with two imkr that changed the hosts at the same moment: one change was lost. An imkr
    from before still running does not wait for the others, so restart or `imkr update` all of it.
  - **Changed:** `imkr hosts rm NAME` drops the messages that wait in the outbox for that machine and says
    how many: the next machine of that name got them. `imkr hosts add NAME` says so when it brings back a
    machine that was taken out.
  - In the register other machines can no longer give a name for an address, only an IP address (#2105): a name
    could be one of your ssh config. If you typed one (`imkr hosts add nas nas.example.org`), add the machine
    on each of your machines. Your hosts stay as they are; a name that came from another machine
    before is not tried any more. A host you added whose ssh config entry
    has only a login or a port no longer goes to the address the register has for that name.
  - It could start a session here in the name of any pane (`--by`, `set-parent`, a hive it brought back), such
    as your keeper's, which then got the reports of its agents. Now that is always a pane on the machine itself,
    and only for a session it starts anew (#2106). In a hive or an archive that comes from another machine,
    sessions started for a pane elsewhere than there are for nobody, unless this machine has noted the same:
    after you restore one of those, `imkr set-parent` puts a bee back under its keeper.
  - **Changed:** it could run nearly every imkr command here. So it could still bring a session back as a
    bee of your keeper (`hive rename`, then `revive`), which also removed the sessions you had closed, take a
    bee from your keeper, have one noted as your keeper's (`spawn --keeper`), make this machine ask a third
    one again and again, and have `imkr plugin add` log in to a third one with your stored git password.
    Now imkr's key is only good for the commands imkr sends by itself. To run another one there, use a
    login of your own. It makes only itself known with `hosts add`, and marks only sessions as a keeper's
    (`f` in the session list) that were started for a pane of its own.
  - **Changed:** with `imkr settings sync` it could bring an account with its own server and make it the
    default here, and agents started later sent their work there. Such accounts and the default now only
    come with a sync started on the machine that gets them; one started elsewhere names what it left out.
  - **Changed:** the same goes for most settings. A sync it started could bring commands for your agents,
    hooks, a `[push]` address, menu commands, a plugin that ran here by itself seconds later, and templates.
    By itself it now brings only settings about how imkr looks and what its keys do, layouts, and templates
    without commands. So a change to `[push]`, `[[hooks]]`, `[agent_commands]`, `[worktree]`, plugins and the
    like reaches a paired machine only when you start the sync there. The sync names what it left out.
    **Update all your machines before the next `imkr settings sync`.** One still on 0.21.229 or older does
    not know that something was left out: its second sync takes your old values for newer ones, and its own
    are gone (they are in `.sync-backup`).
  - **Changed:** a hive it brought could name a third machine, which this one connected to when you restored
    the hive. `imkr hive restore` and `hive switch` now ask before they connect to a machine not known
    here. Without a terminal, and from `Ctrl+B H`, it is left alone and named.
  - A hive it brought could have this machine in it twice: switching to it in `Ctrl+B H` then ended
    sessions here that the question before it did not name.
  - It could call itself a whole sender line ("a] [imkr message from the  user at here"), and your agent got
    that typed. A machine's name in a sender now has Latin letters, digits and the usual signs of a name
    only, at most 64, and does not read as "the user". A machine with another name needs a new `name` in
    its config before its agents can write to other machines and its user's word counts there. Neither do the program, the
    session and the pane in a sender read as "the user", and a name is the same as another with a full stop behind it.
    The same holds for the hosts here, which a paired machine can add: ssh takes nearly anything before
    the `@` of `me@laptop`, which now has to be a plain login.
  - It could say as much in the name of a phone. Such a name is left out now, as for a machine.
  - The command to answer with that stands in front of a message was not quoted: an agent that ran it as it
    stood also ran what a machine had in its name behind a `&`. A name like `Bob's Mac` broke it.
  - It could put words of its own into the line a keeper gets about its bees, as the name of one.
  - It could bring back a message that was for another machine, with a reason of its own.
  - An answer given in the dialog on a screen shown over ssh was one from a terminal on this machine.
  - It could read and fetch what was held in the outbox for another machine, which then never got it.
    `imkr msg` says when it holds a message for a machine that cannot fetch it.
  - It could say in the register that another machine is at its own address, or make up one of that
    name: what was meant for that one went to it. `imkr hosts add` from there did the same. Where a machine
    is, once known, now only the machine itself says when it logs in here, or you with a pairing or
    `imkr hosts add NAME ADDRESS` typed here. A session started on a machine from the register goes to
    that one too, not to another one that took its name.
- A machine that is off no longer keeps this one from sending its register to the others: it went out once
  after the start and never again, so a third machine did not get the key of one newly paired.
- The same goes for the name, the login and the key of a known machine (#2095): one that was taken over
  could rename another one, answer with its id, or take it out and let it in again with a key of its own,
  which then logged in as that machine. What was meant for the other one went to it.
  - **Changed:** a new address, name or key no longer travels over other machines. A machine tells it to
    every one it reaches while a session runs on it; anywhere else, type `imkr hosts add NAME ADDRESS`,
    or pair the two again for a new key.
  - **Changed:** a known machine added under another name and another address shows under both.
  - **Changed:** `imkr hosts rm NAME` with two machines of that name takes out neither and names their
    ids. It took out both.
  - A machine that brought a host here under another one's name, before that one was known, could answer
    as it later, and get a key of its own in as the other one's. Now the address has to fit too, and
    `imkr hosts add NAME ADDRESS` puts such a key out again.
  - A paired machine could give a third machine's address as its own, by what it said of itself or with
    `hosts add`, and this one then logged in there. Now only the address it connects from counts for it.
    That is not so for a machine it only tells of: one not known here yet is still asked at the address and
    with the login it came with (#12331).
  - **Changed:** a machine from the register no longer becomes a host by itself under a name your
    `~/.ssh/config` has, as it picks that name itself. `imkr hosts` says so; `imkr hosts add NAME` adds it.
  - **Changed:** `imkr hosts add NAME ADDRESS` with two machines of that name changes neither and names
    their ids.
  - One machine added twice, as `alice` and as `root`, got what was for the one login under the other
    after its first answer. An answer no longer changes a login.
  - Two machines behind one address, each with a port of its own, could pass for each other.
  - A wrong address taken in before the update **stays**. Look through `imkr hosts`: it now says *the
    same machine as NAME* when one machine answers under two names. `imkr hosts add NAME ADDRESS`
    with the right address mends it. Update all your machines, older ones still believe it.
  - `imkr hosts add NAME` lets no other machine back in that had called itself NAME and was taken out.
  - `imkr hosts` shows when a host answers as another machine than the one it is known for.
- A session named like a file that imkr keeps for itself was saved over that file, and ending the session
  deleted it (#2110): after `imkr -s contacts new --start` your contacts and their keys were gone, and so
  it was with `remote-devices` and `marks`. One called `session` shared its layout with the session
  `default`. Such names are refused now, and no session is saved over a file that is no session's.
  What was overwritten **before** the update is gone: pair your contacts again. A session that still runs
  under such a name goes on, but is no longer saved, and it says so. Its end leaves the file as it is. Give it
  another name with `imkr rename-session`; once it has stopped, `imkr revive NAME` brings it back as `NAME-2`.
  A hive that has such a session brings it back as `NAME-2` too.
- A session of a hive that cannot start holds up no other: the rest comes back, and `imkr hive restore`
  ends with an error that names it. A machine that could not start all of its sessions is no longer called
  offline.
- The commands imkr shows you to type quote the name of a machine when it needs it. One from a paired
  machine could have been a command of its own: `imkr hosts add x; …`.

## 0.21.229 — 2027-01-01

- **Before you update:** imkr on your machines first, the phone app after it (#12302). The update **to**
  this version still runs the old code (#2089): on a machine with several accounts use the installer or
  `TMPDIR=~ imkr upgrade` once. More on both below.
- The phone apps could answer a permission dialog they did not show (#2099): while one of Claude Code's
  helper agents asked, a hook of another made the conversation say that nothing waits, and Enter there
  said yes. A dialog on the agent's screen now outweighs its hooks in `imkr conversation` and
  `/api/conversation`, known by its form and not by a list of questions: overwriting a file, changing a
  notebook, leaving plan mode, an MCP server's question, a menu, Codex's "Implement this plan?". An agent
  that only says "Do you want to proceed?" does not wait, and a question that was answered is not shown
  again because the agent repeats it. One ended with `Esc`, of which no hook tells, counts as over once
  Claude Code or Codex has been back at its input line for two seconds.
- `imkr send` typed into some permission dialogs for an agent, which it refuses everywhere else (#2099):
  overwriting a file, adding or deleting a notebook cell, trusting a repository together with the home
  folder, any whose question is broken in two rows in a narrow pane, and any at all while somebody had
  scrolled up in that pane.
- imkr is now a library with a thin program, and its client can show a session on something other than a
  terminal: the base for the desktop app (#12303). Nothing changes in use.
- A server on another machine could send the terminal to a session whose name led out of imkr's folder:
  a file ending in `.sock` there was deleted and one ending in `.log` created (#2078). Session and host
  a server names are checked now, and `imkr --host` and `imkr hosts add` refuse what can be no host.
- An imkr on another machine that is no longer yours could send your terminal to an agent waiting for
  an answer here while you typed, and your next Enter answered it (#2094). Where another machine moves you
  to a session elsewhere, by sending you on, ending its session or turning you away, imkr now says so
  first: only `Esc` goes on, and the session shows once you have let go of the keys for a second. That
  is so after leaving another machine on purpose too, as imkr cannot tell the two apart. Going from one
  session of a machine to another stays as it was.
- What a session on another machine left behind in the terminal, such as a part of the screen to scroll
  in, no longer hides the next session.
- Plain `imkr` whose last session is on a machine out of reach says so first, and starts a new session
  here only under a name you give it; with nobody to ask it starts none. Showing another session here
  instead, it stays there after an update of imkr, which brought up a new, empty one before (#2085).
- `imkr hosts add NAME ADDRESS --user USER` refuses an address or user no machine can have, and
  bringing back a hive leaves out a machine whose name can be none: a line break in one added more
  hosts to the list.
- At "Install the latest release there? [Y/n]" the end of input no longer counts as yes.
- A tab a program prints is a gap again (#2090): imkr passed it on to your terminal, which left old
  text in the gap and moved the rest of the line. The same for the screen an update or a window of
  another machine starts with. Lines further up in the history still move there.
- `imkr settings sync` no longer empties the other machine's config when the one here has a broken line
  or cannot be read, nor the one here when the other is broken (#2067). Left out of the comparison,
  such a file passed for one whose settings you had all taken out. Now the sync stops before anything
  is written and names the file and the line. A config that is gone on one side comes back from the
  other, as every other settings file does. With an imkr up to 0.21.228 on the other machine, a config
  that one does not send, because it is a link or unreadable, is named and left alone. If a config of yours lost settings in a sync, the old one
  is in `.sync-backup/` next to it.
- **Changed:** `[push] ntfy`, `[push] webhook` and `[transcribe] url` take plain `http://` only to the
  machine itself (`localhost`, `127.0.0.1`) or an address in your VPN (100.64.0.0/10). To any other
  address, one in your home network included, what your agents ask, your recordings and the API key
  went out readable. Such an address stays in the config, but nothing is sent there: a running session
  and `imkr settings check` name its line. Use `https://` or the machine's 100.x address. An address
  without `http://` in front, which curl used to guess, is not used either. Plain `http://` now goes past
  a proxy set in the environment (`http_proxy`), which could read it.
- A mistake in the config kept a running `imkr remote` from following the VPN or a changed
  `remote_listen`. Now only one in the lines that say where to serve does.
- `imkr spawn --host` and `imkr msg` say so when it is not known whether the bee started or the message
  arrived (#2069): the other machine took too long or never stopped printing. A review bee's start used
  to fail with "imkr there may be too old".
- After you renamed a machine, its answers from the inbox were refused until the other side heard of
  the new name (#2069). They now arrive, under the name known there. A machine still speaks only for
  the user sitting at it.
- A paired machine can no longer lock another one out by telling your machines its key under a second
  id, or as its own (#2066): a key stays with the first machine known with it.
- A paired machine could still write to your agents as the user of this machine (#2065): by leaving
  `--from` out, by calling itself by this machine's name, or from a pane of a session it had started
  here. Its messages now count as that machine's user's, or as nobody's.
- A machine this one asks for messages could hand over one in the name of any user, this machine's
  included (#2076). It now counts as that of the user there, under the name you reach the machine by.
- A message that another machine picked up from the outbox and could not deliver was gone, while its
  sender had read "nothing more to do". It now comes back: `imkr outbox` shows it with the reason, and
  the sender's pane or sessions say so. Both machines need this version.
- A machine installed anew could not be paired under its old name, not even after `imkr hosts rm`. Now
  it can once the old one is out. A name that another machine has here is refused in any spelling.
- A machine taken out of the register took the host of its name along, also when another machine had the
  name by then, such as the same one installed anew and paired again.
- A `config.toml` that cannot be read, such as one that is not UTF-8, passed for no config at all, and the
  next change in the settings menu wrote the defaults over it (#2077). imkr now says so and never
  saves over such a file; reloading it keeps the settings that apply. `imkr account add`, `rename`,
  `rm` and `default` no longer replace a list of accounts they could not read.
- What a blocked agent asks is told from its hook in the inbox (`Ctrl+B i`), in the report to its
  keeper and in `imkr conversation` (#12302): the command it wants to run, or the question with its
  numbered options, also where the pane is too narrow for it. Until now the inbox and the keeper got
  the end of the screen. That stays where the dialog on the screen does not prove what is asked:
  with two helper agents asking at once, `imkr conversation` could name the command of the other
  one. What is left out says how much it is: a long command keeps its end, and the inbox leaves
  rows out of the middle of its box, no longer at the top without a word.
- The Android and the iPhone app show what an agent and its user said in the terminal's place
  (#12302), by a switch at the end of the windows' row of a pane with an agent: the words formatted,
  what the agent did in one line that unfolds to each step, its command, result and changed lines,
  and the whole of what it waits for. The terminal stays what a pane opens with; the choice is kept
  for each pane. Needs this version of imkr on the machine too; an older one says so and offers the
  terminal. While the agent waits for an answer, its dialog shows in the terminal only and no key
  goes to the pane from the conversation, which the machine checks as well, for the moment a
  dialog comes up. Nor does it type from there where it does not see the agent's input line: in a pane
  of a few rows, and with every agent but Claude Code and Codex, whose line and dialogs imkr does not
  know. That goes from the terminal. **Update imkr on your machines before
  the app:** the machine the phone is paired with ignores this check while its imkr is older, one
  behind it types nothing and says it is too old. Scrolled up, a line says what waits. A link in an agent's
  words, here and in the answers, shows its address before it opens.
- `GET /api/conversation` and `/api/conversation/live` take `brief=1` for the apps: without tool
  results and changed lines, at most 60 entries at once; `entry=N` gives one of them whole.
- A Codex without hooks, started with `--no-alt-screen`, still counts as working while you have scrolled
  up in its pane.
- Several Codex at once report for the right pane (#2079). Since 0.175 they share a background
  server, and its hooks name the pane of the Codex that started it: that pane took the other's
  session, looked done while it worked, and its messages went to the other Codex. A turn now counts
  for a pane only if its prompt is what that pane sent, by hand or as a message imkr typed in. Where that
  is not proven, such as with the same text typed in two panes at once, imkr goes by the screen as
  without hooks. A message typed into a Codex names its pane in its first line (`for pane api/1`), so
  the same one to several is told apart.
- What such a Codex does through imkr (`imkr msg`, `spawn`, `note`, the tmux shim …) counts as done
  by its own pane (#2084); until now it may have spoken as the Codex that started the shared
  server. In a turn that is not proven to be a pane's the command is refused and says why, with the
  session that does not answer if that is it, and the way out: imkr's hooks, or `codex --no-daemon`
  outside Codex's sandbox. Commands that only read go on.
- After `imkr update` a Codex pane's session and state are learned anew with its next prompt, as what
  an older imkr knew may be another pane's.
- `imkr checkpoints` numbers each agent's checkpoints, `diff N` shows what changed since one and
  `restore N` brings the files back (#766). A restore keeps the state before and says how to undo
  it, refuses while an agent works there or a merge is open, and never overwrites an ignored file
  or a git repository inside this one.
- A checkpoint no longer misses a file changed in the same second as the last git command and as
  long as before.
- A Codex without hooks that works but writes nothing counts as working (#2086): with
  `tui.animations = false` it is silent while an answer pauses, and imkr typed messages into its
  turn and told its keeper it was done.
- `imkr wabe install` installs or upgrades the Wabe on Linux (x86_64, systemd), and
  `imkr hosts sync --wabe` does it on your other machines (#11838): it downloads the version this
  imkr was built for, checks it against checksums compiled into imkr and runs the Wabe's own
  `install.sh`, which puts the old version back if the new one does not answer. imkr installs no Wabe
  without one of these commands; where none is there or it is too old, the `wabe:` line of the
  installer, `imkr upgrade` and `imkr hosts sync` now names the first one. A machine that is only
  paired cannot start it here.
- Security: on a machine with several accounts another one could make `imkr upgrade` install its own
  program (#2089). It unpacked in a folder of `/tmp` whose name can be guessed and took one that was
  already there, so the archive could be swapped after its checksum was checked. The download now
  stays in memory, up to 256 MB, and what was checked is what is installed. The upgrade **to** this version still
  runs the old code: on such a machine use the installer or `TMPDIR=~ imkr upgrade` once.
- Images on a slow line no longer hold up the screen (#12237): they come in parts, those you see
  first, and the screen is drawn in between. With 18 MiB of images on a line of 256 KB/s, a key
  showed after more than a minute; now after about a tenth of a second, and `Ctrl+B d` leaves as
  fast. An image that takes longer than a second says in its place how far it is. Needs this version
  on both machines; with an older one on your side a key shows after a second or so.
- Security: a program can no longer have your terminal open a file or shared memory on your machine
  through an image command, which a program on another machine could too (#2075). Only image data
  sent along is passed on. A program that asks is told so and can send the data instead. The same
  went through a copy to the clipboard (OSC 52), as did any other escape sequence and a question
  for what the clipboard holds: only the text to copy passes now.
- `imkr update` keeps the images of all panes, also one that a program is in the middle of sending
  (#2080), up to 64 MiB. They were gone until the program showed them again. Takes effect with the
  update after this one. An update from an earlier version in the middle of an image does not leave
  the rest of its data as text in the pane anymore. Other text of 512 or more characters that looks
  like such data (base64, hex) and comes right then goes with it.
- After `imkr update` a program goes on behind a line that is exactly full, whose last character was
  overwritten (#2098), in the colour it had set and, where it had turned that off, without a line
  break at the edge. What it had asked its terminal within a screen
  update is answered. Takes effect with the update after this one.
- `imkr update` says so when it failed, with the reason and exit status 1. It said "updated" while
  the session went on with the old version.
- `imkr update` no longer loses what programs write while it goes on (#2083): up to 21 of 1200 lines
  were missing after it, in one place or two. An escape sequence or a screen update the program was in
  the middle of goes on after it, and its rest does not show as text. Takes effect with the update
  after this one.
- Two panes that send images at the same time no longer mix them up, and an image a program sends
  again under the same id loses its old places, as the kitty graphics protocol has it.
- An image said to be 65535 columns wide is no longer shown across the whole terminal, and a size of
  0 columns or rows counts as none given (#2081).
- A pane squeezed to one column with a wide character in it (an emoji, Chinese) no longer stops the
  server: it ran without end and took all memory, as with a phone that shows eight panes side by side
  (#2097). A pane's terminal has at least two columns now.

## 0.21.228 — 2026-12-31

- `imkr conversation ADDRESS` (#12203): what an agent and its user said, what the agent did and what
  it waits for, read from the transcript of Claude Code or Codex instead of the screen. `--follow`
  goes on with what comes, `--json` is for programs, with a cursor for only what changed; also on
  your other machines, and for the apps as `GET /api/conversation` and `/api/conversation/live`.
- A bee that is done reports the end of its answer to its keeper, and the inbox shows it, from the
  transcript: also when the pane is too narrow for it or shows something else. Without a
  transcript the screen decides as before. The inbox breaks long lines instead of cutting them off.
- What `imkr msg`, a bee's report, a review or a note brings into an agent's terminal has no control
  characters any more: until now one in the text could end the paste or press a key there. The same
  for the message log (`imkr mail`).
- The inbox and the questions break lines by the columns they take: the end of a line in Chinese or
  with emoji was cut off.
- A message `imkr msg` accepted survives a crash of imkr's server (#761): what waits, what a hook
  fetched and what was typed in without its agent having shown it, and the bees on a keeper's board
  are written down before the receipt and go to the agent again after the restart. The message pane
  says so with the reason.
- A message typed in but not confirmed is still watched after `imkr update`, and said to be overdue
  if its agent never takes it.
- Closing a pane or ending a session with a message still open tells its sender at once. An ended
  session keeps its messages and gets them when it is brought back; `imkr forget` deletes them.
- The first message to a fresh agent is never dropped in silence (#2055): a long one, shown as
  `[Pasted text #1 +N lines]`, whose Enter was lost was taken for sent. It is now said to be overdue
  like any other.
- `imkr msg --wait` waits for the turn that worked on the message and prints its answer from the
  agent's conversation, whole (#763). The exit code says how it ended: 0 answered, 1 failed, stopped
  or not arrived, 2 the agent asks something, with the question on stdout. **Changed:** stdout used to be
  the receipt and the agent's screen; now it is the answer alone, and the receipt goes to stderr.
  Where no answer can be waited for (outbox, a contact, a keeper's board) it exits with 1.
- `imkr spawn --request-id ID`: called again with the same ID, because the answer got lost, it
  gives back the bee it started instead of starting a second one, also with `--host` (#763).
- A client on another machine whose line goes silent (a laptop asleep, a network gone without a word)
  no longer freezes the session for everybody else (#2054): the server waits for no client any more. A
  client that is slow to read gets fewer frames, one that takes nothing for 30 seconds is disconnected.
  The same goes for a program that asks imkr something and never reads the answer.
- A terminal that comes to a session just while `imkr update` replaces its server, by itself or newly
  started, waits for the new one: until now it ended with "lost connection to server".
- On macOS, a server that hangs up just when it is asked is no "Invalid argument" any more, and what the
  Wabe answers right before it closes is read.
- A session on another machine comes back by itself when the connection breaks (#12202): the terminal says
  so, tries again with growing pauses and then shows the current picture. What you type meanwhile is not
  sent, not later either. `Enter` tries at once, `Ctrl+C` leaves. A line gone silent is noticed after 15
  to 20 seconds, for hosted windows and the machines in the sidebar too.
- A terminal on another machine gets at most 20 frames a second while programs write, for less traffic;
  what you type still shows at once (#12202).
- A terminal can attach to a session that holds more than 16 MiB of images, where it ended with "lost
  connection" before (#12202). Over a slow line nothing else is drawn until they are through.
- Pairing machines and people is encrypted, with or without a VPN (#12204): `imkr hosts pair` / `join`
  and `imkr connect invite` / `join` speak TLS 1.3 only, and the code proves to both sides that nobody
  sits in between. Codes have 12 characters now. **Both sides need this version**; an older imkr is
  told to run `imkr update`, and a code it sent in plain text is void. `join` asks for the code
  (or reads it from stdin); it is no argument any more, where every account and the shell's history had
  it. How it works, step by step: *The pairing protocol* in the docs. Machines paired before stay paired.
- Messages between people go over TLS to the certificate proven when pairing. **Contacts made before
  this version are cut off until both of you renew them once**: `imkr connect invite --renew NAME`, then
  `imkr connect join … --renew NAME`; name and trust stay. `imkr connect` marks them. Contacts
  through AI Brain are not affected.
- **A paired machine could let a key in past `imkr gate`** (#2058): ids, names, accounts, addresses and keys
  in the register machines share went unchecked, and a key with line breaks wrote a line of its own into
  `authorized_keys`, which `imkr hosts rm` left there. They are checked when they come in and before a line
  is written. If a machine you do not trust was ever paired, look through `~/.ssh/authorized_keys`:
  imkr's lines all start with `restrict,pty,command=`.
- A contact cannot take the name of one of your machines, and `imkr msg` refuses a name that is both:
  before, a message for your own machine went to the contact. Control characters in what a contact
  sends or another imkr answers are left out.
- `imkr hosts pair --listen ADDR` also takes an address in the local network, for machines without a VPN.
  With ufw on it says how to let the port in (4659). Connections that say nothing no longer hold up
  the right one.
- `imkr remote` serves the browser page, which is plain HTTP, only on this machine and in the VPN. With
  another `remote_listen` it stays on 127.0.0.1 (or the VPN address for `0.0.0.0`) and says so;
  `tailscale serve` or an HTTPS proxy brings it elsewhere, `remote_plain_page = true` serves it
  unencrypted as before. The apps are not affected. When the VPN comes up or the settings change, it
  moves there by itself; a second `imkr remote` no longer starts beside it. A notification links to the
  page only where other devices reach it.
- `imkr hosts pair` starts while `imkr remote` runs: both wanted port 4658, pairing takes 4659 now (#2056).
- Plugins and catalogs are fetched over HTTPS, ssh or from a local path only, `http://` and `git://` are
  refused; `imkr upgrade` and `install.sh` follow no redirect away from HTTPS.
- **Security:** a file that is only printed no longer runs a command in the shell of its pane (#2061). With
  images on and a terminal that shows them (kitty, Ghostty, WezTerm), imkr answered a question about an
  image with the program's own words, typed into the pane, Enter included. The answer holds
  numbers only now, and what an image sends on to your terminal holds nothing but the image.
- **Security:** an `authorized_keys` with a comment in another encoding than UTF-8 (`Büro` in Latin-1)
  keeps its lines (#2062). A pairing took it for empty and left only imkr's own lines, and the backup was
  empty too. A file that cannot be read is left alone now, imkr says so, and `imkr hosts rm`
  fails instead of claiming the machine is out.
- **Security:** nobody writes escape sequences into the log of `imkr remote` any more (#2064). Whoever
  reached its port could, without being paired.
- **Security:** a machine taken out with `imkr hosts rm` cannot come back by its own word (#2063). It only
  had to tell a third machine that it is there before that one heard of the removal, or date its
  entry in the future, and every machine let it in again. The register now keeps when a
  machine was let in, by a pairing or `imkr hosts add`, and a removal yields to nothing else; entries
  dated more than five minutes ahead are refused. **Note:** a machine you took out and added
  again with 0.21.227 or older can be taken out once more after the update, and stays out even when
  all are updated. `imkr hosts add NAME` on an updated machine lets it in again everywhere.
- **Security:** a paired machine can no longer put a key of its own under the name of another one, which
  let it in even after `imkr hosts rm` (#2063). A known key changes only by the word of the machine it
  belongs to, or when you pair that machine again after taking it out.
- **Security:** what `imkr plugin add`, `update`, `search` and `market` show of a plugin is all of it (#2064).
  Control characters in its title or commands could paint over the line of a command it runs; they are
  now written out, as `\n` or `\u{1b}`, and so are characters that hide text or turn its order around.
- **Security:** an agent can no longer write to another one as the user (#2065). `imkr msg`, `send` and `spawn`
  refuse `--from "the user …"` from inside a pane, and so do `imkr answer reply` and `imkr question
  answer --by`, which pass on your words from a phone. A paired machine speaks only for the user at that
  machine. The list of what you asked and were answered takes a message for yours by its own header
  only, no longer by one quoted in an agent's message.
- **Security:** names and texts of agents, folders and other machines no longer reach your terminal with
  escape sequences in them (#2064): the question and answer boards, notes, and the lists of `imkr ls`,
  `list`, `agents`, `hosts`, `hive`, `archive`, `worktree` and `connect`. They are cleaned when they come
  in and once more when they are printed. The name of an agent shown from another machine counts only
  if it can be one.
- **Security:** what `imkr` prints of another machine's answer (`read`, `msg`, `mail`, `keeper`, `spawn`, `screen`
  with a machine) and every error message is cleaned of escape sequences (#2064). An answer may be 64 MB
  at most and must come within a minute, five where an agent starts there, fifteen for an upgrade.
  `imkr msg` to a machine that does not answer in time says that it is not known whether the message
  arrived; it is not sent again, so that it does not come twice. A notification's title that begins with
  `-` is no option of `notify-send` any more.

## 0.21.227 — 2026-12-30

- What another session or the machine's watcher wrote is always taken up (#2051): two changes right after
  each other could leave the same time of change on the file, before Linux 6.13 most of the time, and
  imkr then went on showing the first one, of the sessions list as of the sidebar's width and view.
- `imkr remote`: a device whose token is gone from the devices file is turned away with its next request,
  also when the change left the file's inode, time and size as they were (#2051).
- The same for the Omarchy theme's colours, an agent's model and context, the events for the phone, the
  certificate of `imkr remote` after `rotate-cert`, and a keeper's folder in AI Brain (#2051).

## 0.21.226 — 2026-12-30

- What builds where (#12153): `imkr builds` shows the heavy runs of a build tool per machine and
  slot, how long each still takes, what waits, the load and how the last runs ended. `--status` is
  a line for the sidebar and the bar, `--follow` the popup, `--json` for scripts. The tool writes
  files on the machine a run is started from (*Builds* in the docs' plugins page); `imkr ls --json`
  carries them to your other machines, so a laptop shows them without a connection of its own.

## 0.21.225 — 2026-12-25

- Android and iPhone: the button for a keeper's answers is smaller, in the keeper's colour and right
  behind its name, so the agents' dots line up at the right again. *Answers button* in the app's
  settings hides it; the answers stay in the menu of the keeper's panes.
- iPhone: a keeper's answers in an area of their own, as on Android (#11910): the speech bubble on
  every keeper's row and *Answers* in its panes' menu, each answer whole and formatted, and a
  field to reply to exactly that one.
- iPhone: while a session starts, a loading screen says which one, where and for how long
  (#11911); it can go on in the background, listed over the sessions until it is through.

## 0.21.224 — 2026-12-24

- What a keeper answers you is kept by itself (#11909): at the end of each turn of a Claude Code
  keeper imkr reads the conversation and puts the answer with your question on the keeper's
  answers board, bees' messages left out. `imkr answer reply A7 TEXT` replies to one, and the
  keeper reads which. New for the apps: `/api/answers` and `/api/reply`.
- Android: an area of its own for a keeper's answers (#11910), behind the speech bubble on every
  keeper's row and in its panes' menu: the list, each answer whole and formatted, and a field to
  reply to exactly that one.
- Android: what was written for a pane and not sent stays with it when the pane is left, also
  across a restart of the app.
- Android: the *Start* button of a new session no longer lies under the navigation bar with its
  three buttons.
- Android: while a session starts, a loading screen says which one, where and for how long
  (#11911). It can go on in the background: the list then shows it starting, ready, asking or why
  it did not start, and a notification says so if those are on.

## 0.21.223 — 2026-12-24

- macOS: moving history kept by name to its session's id no longer fails with "Invalid argument"
  when two servers move it at once (#1992). APFS answers a rename whose file another server just
  moved with EINVAL instead of ENOENT; whether the file is gone now decides, not the error number.

## 0.21.222 — 2026-12-24

- A pane's kept history belongs to its session's id, not its name (#1984): it lives in
  `<state>/scrollback/<ID>/`. `imkr revive ID` under another name (`NAME-2`) comes back with its
  history, and a new session of a closed one's name no longer wipes it: setting a session aside
  keeps its history for when it comes back from the archive. `imkr forget` clears the history of
  exactly the sessions it forgets. History kept under the name by 0.21.221 and before moves to the
  session it belongs to on the first start, live update or revive, file by file; a save from
  before ids takes it when it is restored.

## 0.21.221 — 2026-12-23

- Installing or upgrading imkr says how the machine's Wabe stands (#11837): install.sh,
  `imkr upgrade` and `imkr hosts sync` (per machine) print one line, whether the Wabe is there and
  new enough (0.8.0, protocol 2), too old, or missing; on macOS that it does not run there yet.
  The new `imkr wabe` says the same at any time and exits 1 when imkr's agents do not reach a
  Wabe. imkr only asks `wabe --version` (on the PATH, else `~/.local/bin/wabe`, at most 3 s) and
  installs or upgrades no Wabe: that waits for the Wabe's own install path (#11838). It never
  fails an install.
- The closed-session tests compare resolved directories: on macOS `/var` is a link to
  `/private/var`, and they failed there although Claude resumed correctly (#1986).

## 0.21.220 — 2026-12-23

- A session closed on purpose and started again under its name comes back with its layout and
  agents, instead of an empty session of that name (#1983). A plain `imkr` on another machine
  whose last place was the closed session ran `imkr -s NAME proxy --start` here and got a shell
  in `~` without Claude; when that one ended it pushed the closed session into the archive under
  another id, and opening the session by its name brought the shell back. The same held for
  `imkr -s NAME` here and for moving a window to a closed session's name.
- `Ctrl+B S`, `imkr ls` and `imkr archive` show for every session that does not run, and every
  archive entry, its id and what comes back with it (`claude`, `shell only`): a closed session
  and an archived one of the same name looked alike.

- imkr speaks only protocol 2 to the Wabe, its English names (#11830): `session.report` with
  `event`, `tool`, `provider_session`, `dir`, `imkr_address`, `imkr_principal`, `account_name`,
  events `start`/`active`/`end`, a local client is `local`. There is no fall back to protocol 1, so
  the Wabe can drop it: imkr needs Wabe 0.8 or later. Against an older Wabe nothing is reported
  and the server log says so once. Where the terminals are (`imkr_clients`) now goes to every
  Wabe, no longer only to one that names it in `kann`. The hint for an untrusted imkr says
  `wabe reporter add imkr --exe …`.

## 0.21.219 — 2026-12-23

- 0.21.218 was tagged but never published: a new test of its #1974 change hung on macOS and on
  GitHub's Linux runner (#1981; the test, not the product). 0.21.219 carries everything listed
  under 0.21.218, with that test fixed.
- macOS 27 shows nothing of the environment of Apple's own programs (`/bin/sh` and the like), so
  imkr cannot read the account of an agent that runs as one of them. Such a pane now KEEPS the
  account imkr noted for it instead of falling back to `standard` (#1982). Claude Code and Codex
  are not Apple programs: their panes show the account they run in, as before.

## 0.21.218 — 2026-12-23

- The Enter after an `imkr send`, a message or `send --key` now goes in 20 ms after the program
  has READ the text, not 20 ms after the text went into the pty (#1974). The pty holds 16 KiB
  and more; a program slow to take a long text read its end up to 14 ms after it was written, so
  the Enter came as little as 6 ms behind it, or in the same read, and an agent could take text
  and Enter as one paste and leave it unsent. imkr asks the pty how much its program has not read
  yet, only while such an Enter waits. Into a program that reads nothing at all the Enter now
  waits in imkr, not in the pty: the send returns at once, mail for the pane waits with "the pane
  does not read its input", other panes are not held up.
- Android: *update the app* in the session list updates the app from inside instead of opening the
  APK on GitHub in the browser. The app downloads the release's APK and `.sha256` (https, GitHub's
  hosts only), refuses it unless its SHA-256 matches, it is imkr signed with the same certificate,
  the version the machine runs and newer, and hands it to Android's installer, which asks as
  before. Progress, *Cancel* and a message for every refusal are shown in the list. The first time,
  after allowing *Install unknown apps* in Android's settings, Android's question comes back by
  itself even when Android dropped it on the way back (once; a second no stays a no).

## 0.21.217 — 2026-12-22

- An agent started by the agent of a pane (#1972) — a `codex exec` run by Claude Code, or a
  Claude started by Codex — inherits `IMKR_PANE`, and its hooks reported to that pane as if they
  were the pane's agent. Measured: the pane took the child's session (the one a restart resumes),
  showed done while Claude worked on, handed Claude's waiting messages to the Codex, and the Wabe
  was told that Claude's session ended and a Claude with Codex's session began. `imkr status` now
  tells the server which agent's hook it is (`--agent`, else Claude Code when the hook names its
  event), and the server drops the report and hands no mail when that is another agent than the
  one running in the pane. A hook that does not say (pi, an `imkr status` of an older install) and
  a pane whose agent imkr does not recognise by itself (an `extra_agents` alias, `timeout 300
  codex`) are taken as before; old and new `imkr status` and server work with each other.

- The account imkr names for an agent (to the Wabe as `konto_name`, in `imkr list`/`agents`,
  the pane frame, the account menu, the used-up and near-limit moves) is now the one the agent's
  own process runs in (#1973): read from its `CLAUDE_CONFIG_DIR` / `CODEX_HOME`, an old folder
  left by a rename counting as the renamed account. Before, imkr kept the account it noted when
  it started the shell or switched, so an agent started by hand in another account
  (`imkr account run claude:B -- claude`, `CLAUDE_CONFIG_DIR=… claude`, or plain `claude` in a
  shell after `imkr account switch`) was told in the wrong one. Measured in a test world with a
  pane in account A: those three paths reported A/A/B for agents running in B/B/A, now B/B/A;
  `imkr account switch` reported right before and after. Not while imkr itself restarts the
  agent in another account. A session revived after a crash now starts that pane's shell in the
  account its agent last ran in.

## 0.21.216 — 2026-12-20

(0.21.215 was tagged but never released: a new test failed in CI; this is the same change with that test fixed.)

- A pane whose program does not read its input (#1933) no longer freezes the whole session. Its
  pty filled up and the server waited in the write: every other pane, client, `imkr list` and
  `imkr send` hung with it, even after the input stopped. Each pane now has its own writer thread
  and queue; the main loop never waits for a program. What waits for one pane is capped at
  16 MiB (a whole paste of up to 16 MiB fits), input beyond that is refused whole, never cut, and
  says so: "the pane does not read its input". `imkr send` gets that as an error; mail waits in
  the mailbox (`waits: the pane does not read its input`) and goes in once the program reads.
  Measured with a client flooding a `stty raw; sleep` pane (2 GB cap): `imkr list` and `send`
  timed out after 10 s before and stayed hung after the flood; now they answer in 150–450 ms
  during the flood (as with a flooded pane that reads) and in 1–3 ms after, with the server at
  15 MB. Typing and a 12 MiB paste are as before. `imkr update` keeps the panes; input a
  program has not read 200 ms into the update is dropped and the count logged.
- The Enter after text imkr types in (`imkr send`, mail, `send --key`) goes into the pty 20 ms
  after the text's last byte, as its own write, now kept apart by the pane's writer instead of a
  pause in the server: also behind a long text or a slowly reading program, where it came right
  behind the text and the text could stay unsent (#9379).

## 0.21.214 — 2026-12-19

- A terminal whose input never ends (#1931) no longer fills the server's memory. Each connection's
  reader now waits while 1 MiB of its messages is still queued for the main loop, so the socket
  fills and the client stops reading its terminal: the sender is slowed down instead. Measured
  with a pane that does not read and a client flooded with keys (2 GB cap): the server went from
  38 MB to 338 MB in 70 s before, and stays at 35 MB over 90 s now. Typing and a 12 MiB paste
  arrive as before. (The 75 GB seen came from `script` itself, which buffers its input without a
  limit; imkr cannot change that.)
- The screen is drawn again while input pours in: the server takes events for at most a frame
  (8 ms) before it draws, where a queue that never ran dry kept it from drawing at all.

## 0.21.213 — 2026-12-19

- Phone apps (Android and iPhone, #1917): a dictation **held** with the finger (not locked) no
  longer loses what was said when the app leaves the front — the home button, the power key, a
  call. The phone takes the finger away from the button then, at times before the app hears that
  it left, and that counted as a cancel. Now only sliding left or the ✕ throws a recording away;
  a press taken away ends the recording and its text lands in the field, never sent by itself.
- Phone apps (#11649): while the microphone is held, a pill over it shows that sliding up locks
  the recording — an open lock with an arrow; the arrow climbs and the lock turns yellow as the
  finger slides, and the pill goes once the recording is locked, sent or thrown away. Both apps
  draw it at the same size (`mobile/look/look.txt`). The line over the field says less while
  held (*Listening 0:07: release to send, left to cancel*) and ends before the pill.

## 0.21.212 — 2026-12-19

- The checks on macOS run again (tests only, #11536): test helpers of the Wabe reporting that only
  Linux tests used counted as dead code there, so clippy stopped the macOS job before any test ran.
  Seven of those tests now run on macOS too, and the test of a full socket queue expects what each
  system does: Linux waits until the deadline, macOS refuses at once; on both imkr is held up no
  longer than the limit.

## 0.21.211 — 2026-12-19

- `imkr` typed in a pane no longer shows the pane's own session inside itself (#1923): bare
  `imkr`, `imkr attach` and `imkr -s OWN` there attached to it, the session shrank to the pane
  showing it and the server drew it again without end, dozens of windows one behind the other.
  They now say so and how to reach another session; `imkr -s OWN --host` back to this machine
  stops the same way (the gate of a paired machine lets the note through), and picking the own
  session in the session list of a session shown in a pane leaves the client where it is. Other
  sessions, here and on other machines, are shown from a pane as before; `env -u IMKR_PANE imkr`
  nests on purpose. The phone's terminal view no longer inherits the pane of the `imkr remote`
  it runs under.
- Phone apps: a pane's text keeps a margin of 8 dp (Android) / 8 points (iPhone) to the screen's left
  and right edges instead of running to them, also when it is moved sideways. The columns a pane
  gets at the phone's size are counted between the margins, so nothing is cut off; a tap, a long
  press and a link still hit the character under the finger (#11625).
- Android and iPhone app: while a dictation records, the screen stays on, so the screen timeout no
  longer locks the phone mid-sentence and throws the recording away. Leaving the app during a
  recording (power key, a call) now ends it and puts what was said into the field instead of
  dropping it; it is never typed into the pane by itself. The field's text survives the system
  ending the app in the background (#1917).
- The server tells the Wabe of an agent again when the Wabe did not take its start: after 1 s, then
  2, 4, … at most every 60 s, until it does or the agent is gone (#11536). Before, such an agent
  stayed unknown until it was started anew: one opened with `imkr spawn` from inside another agent
  (the Wabe trusts no server that still runs below an agent), one from before imkr was entered at
  the Wabe, and one started while the Wabe was not running. An end is still sent once: late, it
  would stretch a session that is over.
- The end of an agent that left its pane right after its `SessionEnd` hook reaches the Wabe (#11536).
  On a busy machine the server looked again only when the agent was gone, took it for killed and
  said nothing. An end also gets up to 1 s instead of 200 ms, and a server that ends waits for it at
  most 1.5 s instead of 0.5 s; closing a pane waits for nothing.

## 0.21.210 — 2026-12-18

- The server tells the Wabe (the machine's record of agent sessions, time and tokens) when an
  agent starts and ends in a pane: with the pane's address, who started the session (its keeper),
  the agent's process, folder and account, again with its session id once its hook names it,
  also after `/clear` and a resume in the same pane, and its end once the agent said its session
  ended; a killed agent's end is left to the Wabe, which sees it by the process (#11536). Never
  in the way: a queue and a thread of its own, 200 ms per report, nothing without a Wabe. Where
  the attached terminals are (`imkr_clients`) is prepared and goes only to a Wabe that says it
  takes it.

## 0.21.209 — 2026-12-17

- Docs: `imkr new --start -- COMMAND` without `--window` gives the command a pane beside the
  empty shell a new session starts with; only `--window 0` puts it in that shell's place, as pane
  0 (the docs named it `session/1`) (#1887).

## 0.21.208 — 2026-12-17

- iPhone app: the Android app's icon (drawn from its launcher vectors by `apple/appicon.py`), on the
  home screen and in every notification, instead of iOS's blank one.
- iPhone app: notifications while the app is open, as on Android. An agent that waits, fails,
  runs out of its account or (switched on) is done, and a keeper's question, from every machine
  the paired one reaches, with the machine's name, as a banner also while the app is in front;
  a tap opens the pane, a keeper's question opens ready to answer. Settings → *Notifications*
  (On/Off) has *Notify me* and a switch per kind; turning it on asks for the permission. The app
  listens on the same live connection as Android's (`GET /api/events`) while it runs and in the
  seconds iOS gives after leaving it, and comes back with what it missed, each event once. iOS
  lets nothing listen while the app is closed; the phone guide's new *Notifications on the
  iPhone* says so and shows the ntfy way, with what goes through ntfy.sh. The Apple test world
  makes agents wait, fail, finish, meet an account dialog and keepers ask, on request.

## 0.21.207 — 2026-12-16

- iPhone app: the notepad and dictation, as on Android. The pane's bar has the notepad with the
  number of notes waiting; its sheet adds, hands over (typed in once the agent is idle), copies
  and removes the notes `Ctrl+B t` keeps at the computer. The microphone before the send arrow
  records while held (slide up or tap to lock, slide left to cancel) and sends the recording to
  the machine's own speech-to-text service through `imkr remote`, as the Android app does; the
  text waits in the field at the cursor (iOS 18 and later; at its end in iOS 17). Only the
  microphone is asked for; refused, the line says where in Settings to allow it. The input's
  hint and the direct-typing hint are drawn in the plain font, as on Android. The Apple test
  world stops every session's server when it ends, not only one.

## 0.21.206 — 2026-12-16

- iPhone app: the pane view does what Android's does. The session's windows as tabs and the
  window's layout over the pane, arrows and a swipe to its next pane; *Phone size* to switch
  between the phone's size and the pane's own; the count of other sessions that wait, a tap
  going to the next; *Windows and panes* to split and close (asking first, the last window
  closing the session); scrolling the program as a mouse wheel does and *To the end*; typing
  straight into the pane and Send without Enter; a long press marks a word, path or link (a
  link Claude Code broke over lines whole) with handles and iOS's Copy and Select All, the pane
  holding still meanwhile; a tap on a link shows where it leads with Open and Copy. A machine
  too old to watch a pane is read every few seconds.

## 0.21.205 — 2026-12-16

- iPhone app: the session list does what Android's does. *Needs me* with its count and a chip
  per machine, kept across launches; a long press on a session marks it for later or closes it
  after asking; the `?N` chip opens the session's questions, answered in a sheet; + starts a new
  session (agent or shell, name, first message, folder browsed on the machine) and opens its
  pane; the gear opens the settings with the symbols legend, *Unpair* with its question, and the
  app's version, now imkr's own (from `Cargo.toml`, was 1.0). Pull to refresh, the hint when the
  machine runs a newer imkr, and the pairing screen saying why when the machine forgot the
  device. The test world gives each UI test a fresh pairing link.

## 0.21.204 — 2026-12-16

- iPhone app: it looks like the Android app. The dark theme in imkr's colours, the session tree
  with machines, keepers and their bees on coloured lines, the TUI's glyphs per agent state, a
  spinner, the *Closed (n)* group shut until opened, folds kept across launches; the pane in the
  terminal's columns (wide chars and emoji included) with pinch zoom, sideways moving and a
  double tap for the whole width; the key bar and input line, and the pairing screen, as on
  Android. It bundles Android's fonts (Adwaita Mono, SIL OFL 1.1; Nerd Font symbols, MIT).
- Tests: the glyphs, colours and tree drawings both phone apps must agree on are in one file,
  `mobile/look/look.txt`, read by the Android and the iPhone tests alike. Android has new
  screenshots of the pairing screen and of a pane with wide chars, to compare the iPhone's with.

- Tests: `tests/review_bee.py` no longer ends in an `IndexError` under load. It saw the review
  bee take its briefing and then read the fake agent's record a second time; the fake rewrites
  that file on every key (the server sends Enter again for a while), truncating it first, so the
  second read could find no prompt. The fake now writes beside and renames, the test checks the
  one read that showed the prompt, and a missing prompt, briefing path or commands section is a
  FAIL that says what it waited for (#1877).

## 0.21.203 — 2026-12-16

- Android app: a tap on a link in a pane opens a small menu at it with the address it leads to,
  **Open** (in the phone's browser or mail app) and **Copy**. Links a program marks (OSC 8, as
  Claude Code does, also for a link it breaks over lines: each line leads to the whole address)
  and web addresses written as text where they are sure (`http`/`https` with more of the line
  after them; one at a line's end may go on in the next and is left out). Only web and mail
  links open. A tap beside a link, a swipe and a long press do what they did.
- The machine keeps the links programs mark (OSC 8) in the pane's cells too, so they move with
  their text when the pane takes a phone's width or scrolls, and text written over them takes
  them away. `/api/read` and `imkr read --styled` say each line's links (`"links"`), and
  `/api/watch` with `links=1` sends them as a line's third field; an app that does not ask gets
  lines as before. Ctrl+click on the desktop works as it did.

## 0.21.202 — 2026-12-16

- For contributors: the repository brings a project role `android` (`.imkr/roles/android.md`),
  so `imkr spawn NAME --role builder+android` works in it: the Android skills to load and the
  app's rules (its gate, no Google services, `FLAG_SECURE`, one build and a small emulator at a
  time). The conventions for every change — Conventional Commits, changelog lines under
  "Unreleased", a counter-proof for each new check, platform code behind one place, test worlds
  with their own socket — are now in `AGENTS.md`, where every agent and contributor reads them.

## 0.21.201 — 2026-12-16

- Android app: text in a pane can be marked and copied. A long press marks the word under the
  finger, a path or a link whole: a link Claude Code broke over full lines is marked whole too
  and copied as one, brackets, quotes and a full stop around it left out. Honey handles move
  its ends, over more lines and, after moving the text, past the screen; the phone's menu offers
  Copy and Select all (the 200 lines the phone holds). Copied lines lose the blanks at their
  end, wide characters and emoji come once each. While text is marked the pane holds still and
  a swipe past it does not scroll the program; a tap or Back ends it.

## 0.21.200 — 2026-12-15

- `imkr msg` to a machine out of reach could end without a word instead of keeping the message
  in the outbox: when ssh gave up before reading the message, writing it to ssh killed imkr by
  SIGPIPE (always for a message over 64 KiB, by chance for a short one; this made release
  0.21.199 fail in CI). Commands that print still end quietly when their own output closes
  (`imkr ls | head`), but a pipe to a program they started that closes early is now only a
  failed write, for every such program (ssh, curl, ai-brain-harness).

## 0.21.199 — 2026-12-15

- iPhone app, a beginning (`apple/`, SwiftUI, iOS 17 and later): on the same Rust core as the
  Android app, it pairs with `imkr remote` (the link pasted, or its QR code scanned in the app;
  the certificate pinned as on Android, the pairing in the Keychain for this device only), lists
  the sessions live, and shows a pane live at the phone's size with an input line and a key bar.
  It runs in the iOS simulator only for now and is not released. `apple/build.sh` (on a Mac with
  Xcode) builds the core and its Swift bindings, generates the Xcode project with XcodeGen and
  runs swift-format, the build with warnings as errors, the unit tests and UI tests that pair
  with a private imkr world. The core's Swift bindings name its `State` record `MachineState`;
  Kotlin is unchanged.
- Sessions: a worker started after its orchestrator's session was renamed now hangs under the
  new name. The panes of a renamed session keep the old name in `IMKR_SESSION`, and a keeper
  renamed rusty-claw → rusty-nanoclaw → nanobee started a bee that said "by
  codingmachine:rusty-claw/0", a session that no longer existed. imkr now reads an old name
  as the current one through the links the rename leaves (several renames included), in the
  client and, for older clients, in the server; messages from such a pane are signed with the
  new name, and addresses with an old name (`imkr msg`, `read`, `send`, `cp`) reach the
  session. A rename also moves the sessions already started for it, running or kept (state
  files, hives, the archive), and a keeper's folder of bees. Workers on other machines keep the
  old name (#1872).
- `imkr set-parent MACHINE:SESSION/PANE` (`--none`): puts a running session under another one
  in every list, or under none, without a restart; rewriting its state file did not reach the
  server, which holds the value (#1872).

## 0.21.198 — 2026-12-15

- Tests: the fake speech-to-text service of the dictation tests no longer waits forever for a
  request. Under load `a_slow_service_times_out` hung for 58 minutes: curl, held up for longer
  than its 300 ms, connected and hung up without a byte (or never connected), and the fake went
  back to `accept()` with no end. It now serves until the test says the exchange is over, then
  ends with what came; a test that needs the request fails with what came instead (#1866).
- Keeper: a bee waiting for a background job of its own (Claude Code's "1 shell still running")
  is no longer named in the keeper's line "bees that stopped and have not written to you". It
  had not stopped: one bee was named there as waiting four times in one task, and went on by
  itself each time. The waiting still stands in the keeper's message pane (`imkr mail`), and the
  bee is told as done once it really stops. Agents whose background work imkr cannot see are
  told as before. A background job can hang, though: when a bee has waited 30 minutes
  (`keeper_waiting_after`, in seconds; 0 for never) with nothing changing on its screen, its
  keeper is told in its conversation, once: "is waiting on its own run for 31 min, nothing
  changed on its screen: 1 shell" (#1865).

## 0.21.197 — 2026-12-15

- Tests: the script that reruns a run whose jobs got no runner is now proven against GitHub's own
  answers, with a fake gh: a release and a ci run whose only failure got no runner are rerun, the
  second attempt too; the third attempt, an attempt already rerun, a job that failed on its own
  (before or after the one without a runner) and a failed job without annotations are not (#1836).
- Worktrees: a new worktree's branch starts from upstream (`origin/main`) fetched just before,
  not from the main checkout's own commit. Bees spawned with `--worktree` started on 0.21.158
  while `origin/main` was 0.21.196: the main checkout is never pulled, and the branch was made
  from its `HEAD`. `imkr worktree`, `imkr spawn --worktree` and `imkr fleet` now fetch the
  upstream of the main checkout's branch (10 seconds at most, no password prompt) and start
  there; `Ctrl+B w t` uses it as last fetched. A main checkout with unpushed commits on top of
  upstream still starts the branch at its own commit. A failed fetch, a main checkout that went
  apart from upstream, or no upstream at all is told with a WARNING on stderr. An existing branch
  is checked out as it is, and the main checkout is left alone (#1862).
- Roles for bees: `imkr spawn NAME --role builder --brief task.md` puts the role's text — who the
  bee is, its limits, the form of its evidence, the skills it loads — in front of the briefing.
  A role is a plain Markdown file, so it works with any agent. imkr brings `builder`, `reviewer`,
  `pentester` and `writer`; your own go in `roles/` beside the config, a project's in
  `.imkr/roles/`, the later layer winning. `--role pentester+android` combines roles; an
  optional head names roles it `inherits` (its own name extends the role a layer further down),
  `skills` to load and an `agent` to suggest, which `--account` overrides. `imkr roles` lists
  every role with the layer and file it comes from, `imkr roles show ROLE` prints its text. An
  unknown role starts nothing and lists the roles there are (#11429).
- `reviewer` is a role like the others now: without `--commits` it is the text of an
  independent check; with `--commits` imkr writes the review briefing behind it as before. The
  template of that briefing moved from `roles/reviewer.md` to `roles/reviewer.briefing.md`
  (beside the config, or `.imkr/roles/` in the project): a template of your own at the old place
  would now be the reviewer's role text — move it.
- Tests: the feed test that drops the machine's lock and expects the feed to stop counting no
  longer fails now and then in a full run. The lock belongs to the open file; a child another
  test forks at that moment holds a copy until its exec closes it, measured in every failure
  (34 of 34 with a child not yet exec'd, 32 caught holding the lock). The test now holds such a
  child there itself, every run, and asks until its exec is through, as the platform lock tests
  do; a feed that counts while no server holds the lock still fails it (#1861).

## 0.21.196 — 2026-12-15

- Spawn: a bee starts when its shell asks something as it starts (oh-my-zsh's "Would you like to
  update? [Y/n]"). The agent's command line was typed into the new shell at once; the question
  took its first character, the shell said "command not found: d", and spawn waited two minutes
  for an agent that never ran. The line now waits until the shell is at its prompt (its line
  editor on, or its imkr integration's prompt mark). A shell still asking after 15 seconds is told
  as asking, with where to look and what to send; answered, the agent starts by itself. A shell
  without a line editor (dash) gets the line after 10 quiet seconds; a question for one key or a
  password never does. A session brought back after its server stopped waits the same way before
  it types its agents' resume commands: they too went into the question (#1857).

- Tests: four tests of a machine that is gone no longer give up the port they "found free".
  A test running beside could bind it and answer, as in a CI run where the live connection's
  forgotten device got another test's notice and that test found its machine gone. The port is
  now held by a connection its listener took before it went: refused, and never handed to
  another test (#1856).

## 0.21.195 — 2026-12-15

- App: a Powerline separator keeps the colour the prompt gave it, so a dark end cap stays in the
  colour of its bar as in a terminal. The app lightens text that would not read on its dark
  background; a separator is a shape, not text, and is no longer lightened (#1832).

- App: Powerline's separators (U+E0B0 to U+E0D7: arrows, half circles, slants, flames) fill their
  cell as in a terminal, as tall as the line and as wide as the column, so a starship or
  powerlevel prompt's segments join without a step. Before, they were drawn as text in the symbol
  font at a column's width: 0.6 of the font size high and below the coloured bars. Powerline's
  branch, line number and padlock stay icons (#1832).

- App: a prompt with emoji and symbols (starship's ☁️ aws, ☸ kubernetes, 🦀 rust) stands in its
  columns, as on the computer. Before, the text after them slid right: the phone drew an emoji
  with U+FE0F two columns wide where the terminal counts one, a char none of the app's fonts has
  (☸) about 1.7, and the line moved 1–2 columns. Nerd Font and Powerline glyphs were never the
  cause; they already took one column. Now the machine's core says which cells are not one char
  one column, the app measures each other char once, and what the phone would draw at a width of
  its own is drawn into its columns, smaller where it is wider. A screen full of emoji lays out
  and draws no slower than before (#1832).

- Releases no longer stop at the Mac binary when GitHub is short of macOS runners. A job that
  gets no runner for fifteen minutes is cancelled before it starts ("The job was not acquired by
  Runner"); that happened to the Mac binary of seven releases from 0.21.155 to 0.21.194, and
  each needed a manual rerun. A new workflow reruns the failed jobs of a release or CI run when
  every one of them was cancelled that way, up to the third attempt; any other failure stays red
  (#1836).

## 0.21.194 — 2026-12-14

- App: after an open session of a machine the next one stands 16 dp apart, as the sidebar's
  empty row sets sessions apart, so an open keeper with its bees ends clearly before the next
  session. After a shut session the next stands close, as before. The machine's line runs
  through the gap; bees, windows and panes keep their spacing. A tap in the gap opens nothing,
  neither the row above nor the session below.

## 0.21.193 — 2026-12-14

- The sidebar draws the session tree as the app does: every window has a line of its own, its
  number and name in its colour and at the right how many panes it has (`1 pane`, `2 panes`),
  and each pane a line under it with its agent's state, program and time, or the shell — a
  window of one pane too. A click on a window's line, or Enter on it, shows the window (in
  another session goes there), a click on a pane's line goes to the pane. The lines keep the
  colour of what they come from. `[sidebar] compact = true` (*Sidebar compact* in the settings)
  keeps the shorter tree, a window of one pane on one line.
- A keeper's hive and name and a bee's bee are in one yellow in every theme on the desktop: the
  bright yellow Claude Code writes *Update available* in (256-colour 220), on a light theme
  (`mode = "light"`) the same gold darker (94, at least 3:1 on every light theme's ground), so
  they no longer look like working agents, whose yellow reads as orange beside it. The lines under keepers and bees follow. `keeper =
  "#rrggbb"` in a theme's `colors.toml` still sets it; the windows' colours and the app stay as
  they are.
- The settings (Ctrl+B ,) show the theme's colours again, each with what it stands for: an agent
  working, waiting, done, failed and idle, the keeper, every window and the accent. Only the list
  of settings scrolls now; the colours, the note and the keys stay under it, in sight however short
  the window. Before, they stood below the last setting and a window lower than about 50 rows never
  showed them (#1837).
- The settings no longer cut off their values. Beside the sidebar the box only had the pane's
  width, and at 80 columns the values (on, off, …) were gone, only the names showed. Now the box
  takes the whole screen when the pane is too narrow, and on a screen too narrow even for that, long
  names end in "…" while every value shows in full.
- In the app's session list a session's windows and panes sit closer together: their rows are
  32 dp high instead of 40, a pane with its title two lines high and no more. A session's row keeps
  its 40 dp, so each session reads as one block under it and more of the tree fits on the screen;
  the tree's lines run on without gaps. A tap anywhere on a window or pane opens that row, also at
  its very edge: the whole row takes the tap, not only its text.

## 0.21.192 — 2026-12-14

- A line in the session tree has the colour of what it comes from, in the sidebar and the app: the
  machine's cyan under a machine, the keeper's colour under a keeper and its bees, a window's colour
  under a window, a session's name's under a session of its own, all along a line, through the
  empty rows and in its joints. Lines no longer take the colour of a state: the circles, the bee
  after a row and an agent's glyph show that. The legend in Ctrl+B ? and in the app's Symbols says
  so.

## 0.21.191 — 2026-12-14

- Clear (Ctrl-L) in a shell on the phone now leaves the prompt at the top of an empty screen, as a
  terminal does. Ctrl-L moves the old screen into the history and puts the prompt on the screen's
  top row. The app drew the history and the screen as one text from the bottom up, so the old
  output stood right above the prompt as if nothing had been cleared (#1828). `/api/read`,
  `/api/watch` and `imkr read --as-shown` now say which line the screen begins at (`screen`).
  At the bottom line the app shows the screen from that line on, and the old output is a swipe
  down away. An app or a machine from before this one works as it did.

- A keeper has a colour of its own again, in the sidebar and the app: its hive and its name, and
  the bee before a bee's name, are in the keeper's colour; a bee's name stays in the text's. The
  keeper's colour is the theme's yellow — honey in `imkr`, as in the app — and never a window's:
  windows in the sidebar and tabs leave it out (in `imkr` there are now five window colours there;
  the app keeps its window colours). A theme whose yellow is too close to its text or not yellow
  or orange at all (Matte Black's red, Lumon's blue) takes its `bright_yellow`, then its orange,
  then its accent; `keeper = "#rrggbb"` in a theme's
  `colors.toml` sets it.
- Without `nerd_font` the sidebar and `Ctrl+B S` draw an agent's window number as the digit on its
  state's colour, in black or white as reads better, instead of `❶`, which some fonts draw as a
  thin box.
- The app draws the sidebar's symbols, the same Nerd Font code points: the hive
  (`md-hexagon_multiple_outline`), a session's terminal, a window, a shell's prompt, the questions
  button and the clock for later, instead of Material icons of its own. Every symbol of a row has
  one size, its text's. The app's title colours stay as they were: a keeper's hive and name and a
  bee's bee in honey, a bee's name in the text's colour, windows in their own colours.
- A working agent's symbol is `✢`, the resting frame of Claude Code's spinner, in the TUI (sidebar,
  status bar, menus) and the app, instead of `●`; the app still turns it where it did. A row's
  circles come in the same order on both, most urgent first, then by window.
- Tree lines: a line several branches share runs down in pieces, each in the colour of the branch
  at its lower end, in the sidebar and the app; tests now check every piece. Both legends say so.

## 0.21.190 — 2026-12-14

- A Claude Code agent no longer stays blocked after its question was answered. With permissions
  skipped, Claude Code still asks before a command such as `rm -f $P/*` (a safety check that
  blocks by itself after two minutes), and its permission hook says blocked. That was right:
  "blocked and asks: tab to amend · ctrl+x r to report unwanted prompt · esc to cancel" told the
  keeper of a dialog that really waited. Wrong was what came after: once the dialog was answered,
  no hook came until the next tool started, so a bee running a long build stayed `◆ blocked` for
  minutes with its spinner going, in `imkr agents`, the sidebar and the phone. While its spinner
  runs above its input line and nothing on its screen asks, it now counts as working; while a
  dialog shows it is blocked, spinner or not. `imkr explain` says when the screen beats the
  hooks.

## 0.21.189 — 2026-12-14

- One mark for the bees under a session, the same in the sidebar and the Android app: after its
  own circles a keeper (or a bee with bees) shows a bee in the colour of the most urgent state
  among them, down to the deepest — waiting for you (red), failed, working (yellow; dim only when
  every working one waits for a job in the background), done (green), idle (grey) — and how many
  of them are in it: `∴1` in red is one bee waiting for you. It replaces the chain `» ?1 ◆1 ●4 ✦1`
  and its accent-coloured `»`; what each bee does shows under it, and questions stay their
  sessions' own buttons. Without `nerd_font` the sidebar's bee is `∴`, with it `md-bee`.
- The app draws the sidebar's own symbols: the bee before a bee's name and in the mark is the Nerd
  Font's `md-bee`, from the font it bundles, instead of a bee of its own. A shut row in the app
  shows the same bee and number (a shut machine: for all of its sessions) and the open questions
  under it as the questions button, whose tap opens the row; a screen reader still says every
  agent by state.
- Tree lines, in the sidebar and the app, take the state colour of what they lead to: a pane its
  agent's, a window its most urgent agent's, a session the most urgent of its own and its bees'
  (the colour of its bee), grey where nothing runs. A red line leads to what waits for you.
  Before, a line had a window's own colour or the accent, whatever ran there.
- What a session is — a keeper's hive, a bee's bee — and its name are in the text's colour, in
  the sidebar and the app, no longer in the accent: in a row a colour now always tells a state.
  The sidebar's `Sess` tab and its `elsewhere` line show the questions button and the bee with a
  number too, instead of `?1 ◆`.
- A legend of these symbols: at the end of the main keys in `Ctrl+B ?`, drawn in the theme and
  font in use, and in the app under *Settings → Symbols*.

## 0.21.188 — 2026-12-14

- The sidebar's Sessions heading names the machine it shows also when the name is long: it is
  cut with `…`. A Mac's name like `Bastians-MacBook-Pro.local` did not fit the default width,
  and in view "machine" the heading said nothing of the machine shown.
- The test suite passes on Ubuntu 26.04. One test stood in for an agent with a link named
  `claude` to `/bin/cat`; there `cat` is uutils' multi-call binary, which refuses to run under
  another name, so the test failed every time on the GitHub runner. The stand-in is now a
  small script run by `/bin/sh`.
- A machine paired just now shows on the other machines within a few minutes, not after ten.
  A third machine that learned of it over the register tried it once, often before the new
  machine had its key, and then waited ten minutes: only the machine that paired itself tried
  again every minute. Now every machine does that for an entry younger than a quarter of an
  hour. `tests/pairing.py` timed out in about one run in three at "beta reached gamma" (#1819).

## 0.21.187 — 2026-12-14

- Pairing right after starting `imkr remote` works. With no device paired yet, `imkr remote`
  makes a code of its own once it is ready; when `imkr remote pair` ran while it started, that
  code replaced the one `pair` had just printed, and the phone got "Wrong code". It now shows the
  code still in force, so both print the same one.
- `imkr spawn` says a bee has started only once its agent took the briefing: its prompt carried
  it, or it says it works. A briefing that went into the input line and stays there is no
  longer a started bee: spawn exits 1 with `has not begun`, where to look and the Enter to
  send. Before, two bees started right after an `imkr upgrade`, with the machine under load,
  kept their briefing unsent in Claude Code's input line while spawn had printed their
  addresses and `imkr agents` showed them idle (#1814).
- Enter goes again more often where that is safe: what was typed stands in the agent's framed
  input line, and the agent reports its turns through its hooks. Then at 2, 6, 14 and 30 s
  after the first Enter, until the agent takes it, instead of once after 2 s. An agent still
  busy starting lost the Enter after the briefing and the one retry with it. Never into a pane
  somebody typed in since, as before.
- Question board: in a pane narrower than its rows (an 80-column terminal with the 38-column
  sidebar leaves a keeper's third column four or five), each row is cut at the pane's edge.
  Before, the terminal wrapped them, and the heading with the number of open questions was
  pushed out at the top.
- A command line typed into a shell that starts an agent (`imkr send`, a spawn, mail) no longer
  counts as a message that agent has not taken. imkr asked whether an agent runs there only
  after the keys were in; when the shell had started it by then, `imkr account switch` refused
  with "a message is typed … not taken yet" and mail for the agent waited while the command
  line stood on the screen. Seen under load right after an agent started.
- `imkr account switch` passes the server's refusal on as the server said it ("a message is
  typed in pane 3 and not taken yet …"). It used to put "requires an updated server supporting
  durable handoffs" in front of every refusal; that now stands only where the server hangs up on
  the switch because it runs an older imkr.

## 0.21.186 — 2026-12-14

- Sidebar: more room. An empty row now sets each session in the tree off from the one above it
  — between trees an empty row, between a keeper's bees the keeper's line runs on through it —
  and with tabs an empty row keeps the tab bar off the open section's heading, in every tab.
  The row under the bar does not scroll, and a click on any of these rows does nothing.

## 0.21.185 — 2026-12-14

- Sidebar: the session tree takes the app's colours from the theme. A keeper's name is in the
  colour of its hive (the theme's accent, honey in `imkr`), a machine and a window's number are
  bold, and each tree line has the colour of what it leads to: a keeper's lines to its windows
  are in the windows' colours, a bee's line to its own bees in honey instead of grey.
- A session's open questions now look like a button. App: an outlined, lightly filled honey chip
  with a speech bubble and the number before a keeper's name (Material's *contact_support*),
  still a 48 dp target that opens its board. Sidebar: ` ?2 ` with honey behind it (with
  `nerd_font` the same speech bubble), and under your own session a line *Ctrl+B K answers*;
  a click on it opens the questions too. The tallies of the sessions under a row (`» ?1 ◆1` in
  the sidebar, `?1 ◆2` in a shut row in the app) stay plain text, so only a session's own
  questions read as something to press.

## 0.21.184 — 2026-12-14

- A session that starts a bee with `imkr spawn` is a keeper's from then on (⚑ in the app, the
  sidebar, `imkr ls` and its bar), also when it was not begun with `imkr keeper`. A bee that
  starts bees stays a bee: under its keeper, with its own bees nested below. A session whose mark was taken off by hand
  (`imkr keeper --unmark`, `f` in `Ctrl+B S`) stays unmarked when it starts more bees, across
  restarts, until it is marked again.
- App: a shut row in the session list says what goes on under it, so a folded keeper or machine
  no longer hides work or a question. A shut keeper or bee keeps its own dots and adds a bee with
  its bees' tally (down to the deepest), a shut machine the tally of all its sessions:
  `?1 ◆2 ✗1 ●4 ✦1` — open questions, then agents waiting, failed, working and done, in the dots'
  colours; idle ones are left out. A screen reader says it in words (*Under it: 1 open question,
  2 waiting, …*). Open rows are unchanged.
- Sidebar: a session's row shows a circle per agent with its window's number again, as the app
  does (`❶ ❷` for an agent at work in each of two windows), instead of one circle counting its
  agents. A keeper's row adds the same tally as the app for the sessions under it, its bees down
  to the deepest: `» ?1 ◆1 ●4 ✦1` (a bee instead of `»` with `nerd_font`).
- An agent whose turn is over while a job it started still runs (a shell with the tests, a
  monitor, a background agent) is no longer shown as done (green) but as **waiting in the
  background**, `◔` in the working colour, dim: in the sidebar, the tabs and dots, `imkr agents`,
  the remote API and the Android app (list, dots, screen reader). It does not count as needing
  you, rings nothing and sorts after the working agents. Claude Code goes on by itself when the
  job ends: imkr shows it working again from its spinner, which no hook reports, and done only
  when the job ended without a turn after it. Read from Claude Code's status row and footer
  (`· 1 shell, 6 monitors still running`, `· 2 background tasks`, cut short in a narrow pane),
  never from what an agent or a command wrote. Codex and the other agents are unchanged.
  `imkr wait --until background` waits for it. The tallies of shut rows and keepers count it
  with the working ones (`●N`). Other machines and apps from before this see it working: it
  travels as `working` with a flag.
- Android app: a shell reads like a terminal at the phone's size. The pane comes in the rows the
  terminal shows at that width, its history too: a long command, or a prompt longer than the
  screen is wide, goes on in the next row instead of running off the right edge, where you had
  to drag sideways to find the prompt and what you typed. A honey block marks the program's
  cursor (none where the program hides it, as Claude Code does), and at the bottom line the view
  moves sideways by itself to keep it on the screen, with *Phone size* off too.
- `/api/read` takes `"as_shown": true` and `/api/watch` `as_shown=1`: the rows as the terminal
  shows them, wrapped ones not joined, and `cursor` (its line and the characters before it, or
  `null` while hidden), in every watch event, also when only the cursor moved. `imkr read
  --as-shown` does the same for another machine's pane. An older imkr joins the rows and says no
  cursor, and the app draws as before.
- Documented why a zsh prompt can show twice after the pane changes size on the phone: the shell
  leaves the wrapped part of its old prompt standing (tmux shows the same).

## 0.21.183 — 2026-12-13

- The sidebar's session tree can show fewer sessions: **here** (the session you are in with its
  family: its keeper and all the keeper's bees, or its own bees, as the tree draws them, bees on
  other machines included), **machine** (one machine's, at first your session's; a click on a
  machine's line shows that one, `m` in the sidebar the next) or **all**. `a` in the sidebar
  (`Ctrl+B e`), or a click on the word at the right of the tree's heading (`here ▾`, the
  machine's name, `all ▾`), goes round them; in the tab layout this is the `Sess` tab. While it
  shows fewer, a line `elsewhere ?2 ◆1` counts what needs your answer outside it: open questions
  and sessions whose agent waits for a yes (failed and done do not count, as in the app's
  *Needs me*). A click on it, or `w` in the sidebar, goes to the next such session, in the tree's
  order after yours, round to the top. The choice holds for every session on the machine, kept
  beside the width in `sidebar.toml`; `[sidebar] sessions = "here"` or `"machine"` (or *Sidebar
  sessions* in the settings) makes it the start, and changing it wins over a choice by hand
  again. The default stays `all`.
- Plugins and popups have a tab of their own in the sidebar's tab layout, `Plug` (a puzzle piece
  with `nerd_font`), there while there are any; `Win` shows the windows only. Closed, the tab
  shows the state of an agent in a popup that needs you and `✗N` for broken plugin files. One
  under the other they stay their own section after the windows.
- Android app: a chip **Needs me** over the session list counts the sessions that wait for you (a
  keeper's open question `?N`, or a blocked agent), on every machine, and shows only those when
  tapped, each with its machine and only the windows where something waits; *Nothing waits for
  you* when the list is empty. Beside it, with more than one machine, chips show *All* machines or
  one alone, also together with *Needs me*. The choices stay after a restart, as the folds do. In an open pane a red count in the bar's title
  says how many other sessions wait, and one tap opens the next (in the list's order after the one
  on screen, round to the top) on its blocked agent: from one waiting pane to the next is one tap
  instead of Back, a swipe and a tap. The count comes from the live view the pane already has. The
  list kept its scroll position on Back already, measured with a test.

## 0.21.182 — 2026-12-13

- The sidebar's width can be changed: drag its edge towards the panes, or in the sidebar
  (`Ctrl+B e`) press Ctrl+←/→ for one column, Alt+←/→ for five, as for panes; the panes
  rewrap at once. `[sidebar] width = N` in the config sets it (20 to 80, never wider than the
  panes beside it). **The default is now 38 columns instead of 30**, so the session tree shows
  window names of up to 20 characters whole next to the icons; `[sidebar] width = 30` brings
  back the old width. A width set by hand is kept for every session on the machine
  in `sidebar.toml` in the state folder, not in the config file, so its comments stay; changing
  `width` in the config wins over it again. The sidebar now hides on a narrow screen by its own
  width: a wide one sooner, a narrow one later.
- CI: the Android builds (android.yml and the release's android job) keep Gradle's downloads
  and Robolectric's Android jar in the GitHub Actions cache instead of fetching them from Maven
  Central on every run; two release builds failed on those downloads alone (a 429, a plugin not
  found). The release job only reads the cache: it holds the signing key.

## 0.21.181 — 2026-12-13

- Android app: **Clear** in the key bar above the line to type sends Ctrl-L to the pane: a shell
  clears its screen, Claude Code draws its own anew. Nothing typed goes with it, and an agent's
  conversation stays (no `/clear`). `ctrl-l` is a key only the user types, like `ctrl-c`:
  `/api/keys` takes it, an agent's `imkr send --key ctrl-l` is refused. An imkr from before it
  refuses the key, and the app says the machine's imkr is too old. Where the bar no longer fits
  (a 412 dp phone, now), it fades out at its right edge while more keys lie beyond it; the keys
  keep their size.
- With `nerd_font = true` the sidebar's session tree shows the same icons as the app's: a
  terminal before a session, a hive for a keeper's (instead of ⚑), a bee for one started for
  another, a window before a window's number, a prompt instead of `$` and a clock instead of ◷.
  With tabs, each tab is its icon and the open one adds its name. Without a Nerd Font nothing
  changes.

## 0.21.180 — 2026-12-13

- Idle load no longer grows with the square of the sessions: one server per machine lists the
  sessions there and asks the other machines (ssh), the VPN and AI Brain, and writes what it
  found to `places.json` in the runtime folder; every session reads that. Before, every session
  asked everything itself. When that server ends, another one takes over; while it hangs, every
  session lists the sessions here itself again and other machines show *no news*. The sidebar
  learns of a change in another session as soon as before or sooner (the list is asked every
  second instead of every two).
- The state folder (`~/.local/state/imkr`) is for your account alone (0700): it was open to every
  account of the machine, with briefings, hosts and agents' session ids in it.
- Android app: the session list and a pane's window tabs are kept current over one live
  connection (`GET /api/state/live`) instead of asking for the whole state every five seconds,
  each time over a new TLS connection. With a pane open on mobile data the app used about
  24 MiB an hour and woke the radio every five seconds; now it sends only what changed, when it
  changes, and a change shows within about two seconds instead of up to five. With an older imkr
  the app asks every five seconds as before.

## 0.21.179 — 2026-12-13

- Security: a paired machine's ssh key could still change who gets in when the session was named
  first or in the middle of the line (`imkr --session x hosts rm …`, `imkr remote -s x pair`), or
  through `imkr accounts`. The gate now reads a command as imkr itself does and refuses those, and
  `imkr remote rotate-cert`, wherever `-s`, `--session` or `--host` stand.
- `imkr remote`: two apps asking for notifications at the same moment could lose one's setting,
  or tear the devices file so that every device read as unpaired. Changes to the devices now
  wait for each other.
- `imkr remote`: on the apps' TLS port, a client sending its handshake a byte at a time held its
  connection, one of 64, for as long as it kept sending, past the 20 s a request head may take.
- `imkr remote`: the 20 s now hold for a whole request, its body too (a recording to dictate has
  120 s), and one address gets 16 of the 64 connections, not all: an idle client no longer keeps
  the page and the apps out. A phone's live connections (notifications, a watched pane, a
  terminal) have a budget of their own.
- `imkr remote`: before pairing, the page answers only under this machine's address or own name
  (also `NAME.….ts.net`, `NAME.netbird.cloud`, `NAME.local`), else *421 Misdirected Request*: a
  website whose name was pointed at the machine can no longer use up the pairing code.
- `imkr remote`: a machine behind whose imkr hangs answers the phone *no answer within 60 s*
  (starting a session: 180 s) instead of holding the request.
- Idle sessions cost less CPU. Every session asks the others on the machine for their panes every
  two seconds, and each ask ran its whole round of checks again; with 17 idle sessions that was a
  quarter of a CPU core in all, now a little over half of that. A session nobody is attached to no
  longer runs `git status` every two seconds for a sidebar nobody sees.
- Saved session layouts (`~/.local/state/imkr/*.json`, with the panes' notes and commands) are
  readable by your own account only, like the panes' history next to them.

## 0.21.178 — 2026-12-13

- The sidebar's sessions read like the phone app's tree: machine, sessions, their windows and
  panes, and the sessions started for each under it, joined by lines in the colour of what they
  lead to. A window with one pane is one line (window number, agent state or `$` for a shell,
  program, age, what the agent says underneath); a session shows `?N`, `⚑`, `◷` and a circle
  with how many agents it has, coloured by the one that needs you most. A click on a pane goes
  to it, also in another session or on another machine. The *Agents* section is part of the tree
  now. Plain symbols only, no Nerd Font needed.
- The sidebar can show its sections behind tabs (*Sidebar layout* in the settings,
  `[sidebar] layout = "tabs"`; one under the other stays the default): `Win`, `Sess`, `Git`,
  `Files`, each only when it has something to show. A closed tab shows what needs you in it
  (an agent's state, `?N` questions, changed files). Click a tab, or `[` and `]` with the keyboard
  in the sidebar; each attached terminal keeps its own tab.
- A keeper's session always heads its own tree, also when another keeper started it — in the
  sidebar, `Ctrl+B S` and the phone app; its bees stay under it and `by …` still names who
  started it. Before, `laravel-rust-starter` hung under `laravel-rust`.
- Android app: pairing again while the app runs — by a link, with another machine or a new
  certificate — shows the new machine's sessions at once; before, the list kept asking the old
  address ("Cannot reach …") until the app was restarted. The same goes for the move of an
  older pairing to TLS at start: the list works over TLS from then on, not over the old port.
  The old connections are closed.

## 0.21.177 — 2026-12-13

- Each session's server starts in a systemd scope of its own (`imkr-NAME-….scope` under the
  user's `app.slice`), wherever the user's systemd runs. When memory and swap ran out on
  12.12.2026, systemd-oomd ended `imkr-revive.service` and with it every session `imkr boot run`
  had brought back, because they all shared its cgroup; now it can end only one session. The
  scope keeps `OOMPolicy=continue`, so the kernel ending one compiler leaves the session
  running. Without systemd, or when `systemd-run` refuses, the server starts as before and its
  log says so.
- Tests leave nothing in `/tmp`: unit tests put their worlds in one directory per test process
  that goes when the process exits, after failed tests too, and the next run removes those of
  killed runs. Three Python test worlds now remove themselves (`KEEP_WORLD=1` keeps them).

## 0.21.176 — 2026-12-13

- Android app: start and close sessions, windows and panes without the computer. **+** in the
  session list opens *New session*: machine (the paired one or one behind it), folder (browsed
  from the home), the agent `imkr spawn` would start or a shell, an optional name and first
  message; the app lands in the new pane once the agent is ready. A long press on a session
  offers *Close session…*, asked by its name with its running agents named. A pane's menu (⋮)
  opens a pane beside or below, a new window, and closes the pane or its window after asking;
  the last pane or window is offered as closing the session. The lists show each change at once.
- `imkr start [NAME] --dir DIR [--shell] [--message -]`, `imkr split [--pane N] [--below|--window]`
  and `imkr close --pane N | --window N`; `imkr remote` serves them to the apps as `/api/dirs`,
  `/api/start`, `/api/split` and `/api/close`, on another machine over ssh. A folder is a plain
  path: one with shell characters is refused before anything starts. A change on a machine behind
  is read back from it at once. An older imkr there is named too old, in one line.

## 0.21.175 — 2026-12-12

- Android app: the terminal in a pane scrolls. Claude Code in full screen mode (`"tui":
  "fullscreen"`) keeps its transcript itself and the pane has no history, so the phone had
  nothing to scroll; a swipe past the text now turns the mouse wheel over the pane, as at the
  computer, and the agent scrolls its transcript — only when the program takes the mouse, never
  as arrow keys. A pane with history (a shell) scrolls on the phone through the 200 lines it
  holds, and new output no longer moves the lines being read. A round arrow in the corner goes
  back to the end. An older imkr on the machine says so instead of scrolling.
- `imkr scroll [--pane N] LINES` and `POST /api/scroll` (`Request::Scroll`): turn the wheel over
  a pane for its program, how `imkr remote` scrolls a full screen agent here and on another
  machine.

## 0.21.174 — 2026-12-12

- `imkr spawn` sends the briefing only once the agent shows it is ready, and it goes off. An
  agent that is slow to come up (an update check, a version manager's question) writes nothing
  for seconds, and imkr took that quiet for ready: the briefing was typed in before Claude Code
  ran and stood unsent in its input line once it did. Measured with Claude Code 2.1.341 behind a
  start silent for 4 s: 2 of 2 bees never began before, 3 of 3 began now. Ready is the agent's
  input line drawn empty, or idle said by its hook or extension (Claude Code's `SessionStart`
  comes within 0.2 s of its input line, measured). What shows neither within two minutes — a version manager's question in front of
  it, say — is left as it is and said like a question, with what to send afterwards; nothing is
  typed into it. `imkr list --json` tells `input_empty` and `reported` for each pane.
- A bee that never had a turn is no longer *done*: not in the sidebar, the session list or
  `imkr list`, and not to its keeper. Its start alone looked like work and then like a stop, so a
  bee whose briefing never went off was reported done and taken for finished. Done now needs
  something to have reached the agent (a prompt it took, input it took, your Enter), and not
  while it has just started with no prompt since or while what imkr typed in stands unsent.

## 0.21.173 — 2026-12-12

- Android app: a draft of two or more lines no longer pushes the send arrow into the input's
  rounded corner. The field's corners grew rounder than the circles in them once it was taller
  than one line, so the arrow (and the keyboard symbol) touched the edge; now the corners
  follow the circles at every height, and the controls keep the same distance to the edge as
  on one line — with the microphone, stop and cancel too. They also stay centred on the last
  line as the text grows: the second line no longer pushes the first one up and leaves the
  last 4 dp below the arrow. Four lines take 104 dp instead of 96.
- Android app: while dictating, the red microphone or stop button no longer touches the send
  arrow: 4 dp lie between them, as between the text and the controls.
- Notifications from every machine: the phone is paired with one machine, and agents on the
  machines that one reaches (the ones in its session list) now notify you through it — waiting,
  failed, account, done and a keeper's question, with the machine's name; a tap opens the pane
  there. Their events come along on the session list the paired machine asks for every few
  seconds anyway: no extra connection, no pairing per machine. Each event arrives once, also with
  several sessions asking, after a restart or from a machine that was away (what it had
  meanwhile comes when it is back, up to a day old). A machine away holds up nothing; one with an
  older imkr is listed as before and sends nothing.

## 0.21.172 — 2026-12-12

- Android app: the microphone works like voice messages in chat apps. Hold to record and let go
  to send, as before; slide up while holding to lock it (a lock shows over the field), or just
  tap it to start locked — then a stop button sends and an ✕ throws the recording away. Slide
  left while holding to throw it away too.
- Android app: folding the keyboard away no longer shows *Not up to date: Cannot reach …:
  stopped.* for a moment. Each step of the keyboard's animation restarted the pane's live view
  and cut the one still connecting, which the app took for a lost connection; now a stop while
  connecting is no failure, and a new size is taken once the screen has settled — one reconnect
  per fold instead of four or five. A connection that is really lost is still said.

## 0.21.171 — 2026-12-12

- *Later at the computer*: mark a session as one that wants you once you sit at a keyboard
  again — no note, just the mark. `◷` before its name in the sidebar, the session list and
  `imkr ls`, on every machine; the search (`Ctrl+B /`) lists the marked sessions first, with when
  and from where. Set and taken off with `Ctrl+B s L`, `l` in the session list (sessions on other
  machines too), `imkr later [--clear]`, and in the app with a long press on the session. The mark
  is saved with the session and stays until taken off; opening the session leaves it.
- `imkr notepad [--pane N] [--json] [add | send I | rm I]`: a pane's notepad for scripts —
  list it, add a note from stdin, hand one to the agent (typed in once it is idle, never into a
  question) or remove one. A note is named by its number and its text, so a pad changed meanwhile
  is not edited blindly.
- Android app: a long press on a session marks it *Later at the computer* (a small clock in the
  list) or takes the mark off. A pane's bar has the notepad, with the number of notes waiting: read
  the notes `Ctrl+B t` keeps, write one, hand it to the agent, copy or remove it. A machine whose
  imkr is too old for either says so.
- `imkr remote`: `POST /api/later` and `POST /api/notes` for paired devices, also for sessions on
  the machines behind it; the mark notes the device's name.
## 0.21.170 — 2026-12-11

- `imkr remote` comes back within about ten seconds after it ended or was killed: each server looks
  every ten seconds, in a thread of its own, instead of every minute. (Bug #1789: a killed remote
  left the phone without a connection for up to a minute.)
- `imkr remote --background` detaches by itself: it starts the remote in a session of its own,
  logging to `remote.log`, and returns once it serves, saying where; started from a terminal, the
  remote no longer ends with it, and no longer writes its log into the terminal. With one serving
  already it says so, naming its version and process id, and starts nothing.
- Two remotes started at once: one serves, the other ends with its own exit status and a line in
  the log, instead of ending quietly as if it had served.
- `remote.log` is added to instead of being emptied at every start, and moves to `remote.log.old`
  past 1 MiB. Each start logs the version and process id it serves with, and a restart for a new
  binary says so: the log tells which version serves since when.

## 0.21.169 — 2026-12-11

- Android app: dictation with the computer's speech recognition. When the paired machine has a
  speech-to-text service set up, a microphone sits in the input before the send arrow: hold it
  and speak, let go, and the text lands in the field at the cursor to check before sending —
  never sent by itself. The recording goes over the paired connection to `imkr remote`, which
  hands it to the service; it stays in memory on both sides and is never logged. The app asks
  for the microphone at the first press, records only while held and in front, and stops at two
  minutes. Without a service there is no microphone, and the keyboard's own dictation is as
  before.
- `[transcribe]` in `config.toml` names that service: a Whisper with OpenAI's form (speaches,
  whisper.cpp's server, LocalAI, a cloud) or a FastAPI Whisper service's (`api =
  "whisper-service"`), with `language`, `model`, a `prompt` of words to expect (Keeper, Pane,
  rebase) and a `api_key_file`. imkr has no model of its own. The docs show how to set one up on
  Linux with an NVIDIA GPU and on macOS.
- `imkr remote`: `GET /api/dictate` says whether the machine dictates, `POST /api/dictate` takes a
  WAV recording of up to two minutes from a paired device (4 MiB; everyone else stays under the
  usual 256 KiB) and answers its text; two at a time. A failing service is a 502 or 504 with the
  service's own words.
- curl's config and the text it quotes are one helper now (`src/curl.rs`), for push and
  dictation alike.

## 0.21.168 — 2026-12-11

- The questions to you belong to the session, one board per session, not to two panes that
  always take room: the sidebar shows `?2` at every session with two open questions, and a click
  on it or **Ctrl+B K** opens them as a dialog over the window — another session's on this
  machine too, without going there (one on another machine is gone to, Ctrl+B K there). Enter opens one to
  answer it, Tab goes on to your answers and the keeper's, Esc closes; closing a question shows
  the list again. A new question also says so in the session and as a notification. `imkr
  question dialog [SESSION]` opens the same list in a terminal.
- `imkr keeper` no longer opens the question and answers panes; `imkr question pane` still adds
  them when asked for.
- After a restart the question pane, the answers pane and the message pane run again and show
  what they showed (#1780). Before, they came back under their old names as empty shells: a
  restored session started every pane as a fresh shell and only resumed agents. As with a window
  of `imkr hosted`, the line that starts it again stays visible at the top of the message pane.
- An answer given in the dialog notes where it was given, as one from the phone does
  (`answered_by`: *terminal on laptop*), with its time; the dialog, `imkr question ls` and the
  app show it.
- The keeper's agent learns of an answer without a question pane too: it is found beside the
  message pane, or as the session's only agent.

## 0.21.167 — 2026-12-11

- The phone app of 0.21.166 did not reach the release: one of its tests waited for the step
  before the one it checked and failed now and then. The test now waits for what it checks; the
  app itself is the same as in 0.21.166, which this release delivers. A failing app test now
  names itself in the build log.

## 0.21.166 — 2026-12-11 (app not released, see 0.21.167)

- Android app: the session list is denser: lower rows, the fold arrow closer to the session's
  symbol, and each tree line in the colour of what it leads to, dimmed (a window's colour, honey
  to a keeper or a bee). A session has one symbol: a terminal, a hive for a keeper (no more ⚑
  beside it), a bee for a bee. A keeper's name is in the honey of its hive. Every symbol is now
  from Material Symbols, Outlined, in one line weight.
- Android app: over an open pane the title bar, the window tabs and the window's layout are
  lower, so the terminal shows more lines. The window's layout of panes is folded away to begin
  with: a symbol beside the phone in the bar unfolds it to pick a pane, and folds it again.
- Android app: the session list's bar is lower and has one symbol, a gear, for a settings screen:
  notifications (on or off; opens them), unpairing set apart at the bottom (it still asks
  first), and the app's version and the machine it is paired with. The bell and the unpair
  symbol are gone from the bar.
- Android app: the key bar and the line to type under a pane are slimmer: smaller keys with a
  thinner outline, a lower field with smaller text and a smaller send circle. They are as easy
  to hit as before.

## 0.21.165 — 2026-12-11

- One line of `config.toml` that imkr cannot use no longer costs every other setting: a bad
  value, a line that is not TOML or a broken `[[commands]]`/`[[hooks]]` entry is left out on its
  own and its default applies, everything else counts as written. Before, an old
  `sidebar = false` threw away `name`, `hosts`, `notifications` and the rest, and `imkr msg`
  took the machine's own name for another machine.
- `sidebar = false` and `sidebar = true` are read again, as `[sidebar] enabled`.
- Every command names the lines it could not use, and unknown keys, on stderr with file and
  line and what applies instead, once per state of the file (a terminal and hooks or scripts
  are told separately); the server shows the first one in its note. Before, most commands ran
  on defaults without a word.
- `imkr settings check` lists those lines every time and fails while there are any.

## 0.21.164 — 2026-12-11

- The question board and the answers pane under it show each question or answer on one row:
  number, time, where it comes from and the text cut to the pane, so a long one no longer pushes
  the others out of sight. ↑↓ (`j`/`k`) select a row, shown inverted; **Enter** or `o` opens it
  whole in a popup over the window. An open question can be answered right there, word for word
  and over several lines (Alt+Enter or Ctrl+J for a new line, Enter sends, Ctrl+R takes the
  recommendation); an answer given meanwhile elsewhere is not overwritten. Esc closes, and asks
  a second time before it throws a typed answer away. `a`, Tab, PgUp/PgDn and `g`/`G` work as
  before. `imkr question show F3` and `imkr answer show A2` print an entry whole.
- `imkr remote` serves a keeper's question board to paired devices, plain and over TLS:
  `POST /api/questions` reads the open questions and the last answers both ways, `POST
  /api/answer` answers an open question word for word, noting the device's name (the board shows
  *answer (from Pixel): …*); one answered meanwhile is refused (409), not overwritten. Sessions on
  other machines go through `imkr question` there. `imkr question add` tells devices listening for
  the new kind `question`, live and pushed, with the question's number only. The apps' core has
  the calls (`questions`, `answer_question`), so the iPhone app gets them too.
- `imkr question answer F3 --open` answers only an open question; `--by NAME` notes where the
  answer came from.
- An answer given in the dialog or on a paired device is passed on to the keeper's agent as one
  message, once it is on the board: *F3 answered (paired device Pixel): …*, word for word, with
  `imkr question ls --answers` named as the source. A refused answer sends nothing.

- Android app: a keeper's open questions (`?1` before its name) are a tap of their own and open
  its board: open questions, your last answers and the keeper's, one row each. A row opens whole
  in a dialog; an open question is answered there, word for word and over several lines, or with
  the keeper's recommendation, and lands on the board from this phone. A new question arrives as
  a notification of its own kind (*Keeper imkr asks: …*, on by default) that opens it ready to
  answer. A machine whose imkr is too old says so.

## 0.21.163 — 2026-12-11

- The Android app's session list tells the levels apart: a session behind a terminal symbol, a bee
  (a session another one started) behind a bee, and under each session its windows — number and
  name in the window's colour, how many panes — with their panes under them. A pane's line no
  longer repeats its window.
- Over an open pane the Android app shows the session's windows as tabs and, for a split window,
  its layout small as the computer has it: tap a tab for another window, tap a pane, swipe over the
  layout or use its arrows for another pane. Back still leads to the sessions.
- The Android app's input is one rounded field over the whole width, as in chat apps, with the
  round send arrow inside it; a long press on the arrow types without Enter (the separate Type
  button is gone). The key bar shows Tab, the arrows and Enter as symbols, each named on a long
  press.
- The Android app types straight into a pane: the keyboard symbol in the input row opens the
  keyboard without suggestions, and every key goes on at once — letters, Backspace, Enter — in
  its order. `/api/keys` takes `backspace` from the phone (a key for the user, like Ctrl-C;
  never an agent's).
- `/api/state`, `imkr ls --json` and the pane list give each pane its `rect` in its window (x, y,
  w, h in cells). Optional: older apps ignore it, and the apps' core reads it as `Pane.rect` for
  the Apple app too.

## 0.21.162 — 2026-12-11

- Android app: a pairing the phone could not read right after an update stays usable. Every part
  of the app (screens, live connection, pushes) shares one store that reads the Keystore one call
  at a time, so the screen and the live service starting together no longer race for the key;
  once read, the pairing is kept in memory and no later failed read takes it away from the screen
  while the live service is using it.
- Android app: the pairing screen that says the pairing cannot be read keeps reading it for an
  hour and moves on to the sessions as soon as it reads. *Details* shows why each read failed (the
  exception and its causes, which key, StrongBox, TEE or software) with *Copy* for a bug report.
- Android app: a new pairing gets a key under a second alias, and the old key goes only once the
  new file is in place: no moment, not even a crash while pairing, leaves a pairing without its
  key. Pairings stored before keep working.

## 0.21.161 — 2026-12-11

- The Android app draws a pane in its own font, Adwaita Mono (OFL-1.1, cut to about 350 KB a
  weight): Claude Code's spinner, ⏵⏵, ⎿, box corners and other symbols no longer show as boxes,
  and every one of them is one column wide, so boxes close where the terminal drew them instead
  of a column off. Nerd Font icons take one column too.
- The Android app shows a pane in its colours: what the program set (16, 256 and colours of its
  own), bold, dim, italic, underlined and inverse. Colours too dark for the app's background are
  lifted until they read. The apps' core turns them into colours and offsets the app draws, for
  the Apple app as well.
- `POST /api/read` takes `"styled": true` and then also answers `styles`: per line, the stretches
  that do not look plain, as `[start, end, fg, bg, attrs]`. Without it the answer is as before.
  `imkr read --styled` prints the same as JSON; `imkr remote` uses it for another machine's pane,
  and shows a pane of an older imkr plain.
- The Android app shows an open pane live: a spinner turns, text appears as it is typed, at up to
  ten screens a second, instead of a new picture every two seconds. Only while the pane is on the
  screen; with a machine whose imkr is older it reads every two seconds as before.
- `GET /api/watch?session=S&pane=N` (also `host`, `lines`, `cols` and `rows`) sends a pane as
  Server-Sent Events: its whole screen with its looks first, then only the lines that changed,
  at most ten times a second and nothing while nothing changes. With `cols` and `rows` the pane
  keeps the device's size while it is watched.

## 0.21.160 — 2026-12-11

- Android app: a stored pairing the phone cannot read for a moment (right after an update, while
  the live connection reads it too) is no longer deleted. The app reads it again a few times
  before it asks to pair again, and even then keeps it: a pairing goes only when the machine
  refuses it or you unpair.
- Android app: no more crash ("imkr keeps stopping") when the live connection ends for good, for
  instance after the machine's certificate changed: the service no longer stops a connection it
  has closed already, which happened again at every start while notifications were on.
- Android app: the live connection no longer stays off without a word when the phone cannot read
  its pairing for a moment (right after an update). It reads it again as the app does, four
  times half a second apart, then with a growing wait up to five minutes, says so in its quiet
  notification, and listens as soon as it reads.
- Android app: the bars show symbols instead of words. The session list has a bell (crossed out
  while notifications are off) and an unlink symbol for Unpair, which still asks first; a pane has
  a phone symbol for *Phone size*, filled while on, which leaves its title more room. Each is a
  48 dp touch target, named for screen readers, and shows its name on a long press.
- Android app: every session in the list folds on its own, as a machine does: the arrow before
  it hides its panes and its bees (and theirs), and the app remembers it across restarts. Lines
  as in a file tree join machine, sessions, bees and panes, drawn to fit any font size; the list
  stays flat, one and a half characters per level.

## 0.21.159 — 2026-12-11

- Android app: the line to type into a pane grows to four lines at most and scrolls inside after
  that, so the pane stays in view, with the keyboard open too. Send is an arrow button (Enter
  included), Type a word next to it (no Enter); both are 48 dp touch targets with names for
  screen readers.
- Android app: with *Phone size* off, a pane is shown at the readable 12 sp again and moved
  sideways by dragging, as in the first version, instead of shrunk to the screen's width. A
  double tap shows the whole width as an overview, another goes back to 12 sp at the left edge
  and the bottom line; a pinch zooms out no further than the whole width.

## 0.21.158 — 2026-12-11

- The Android app gets its notifications without another app: while notifications are on, a
  foreground service keeps a connection to the paired machine over the apps' TLS port
  (`GET /api/events`, Server-Sent Events) and shows each event at once. Nothing to set up on the
  machine. It reconnects by itself (at once on a new network, else backing off up to five
  minutes), starts again after a reboot or an app update, and comes back with the last event it
  got: what it missed comes after, once, up to a day old. A quiet notification says whether it is
  connected. The settings lead to Android's battery exemption and say what Xiaomi and Samsung
  phones need besides.
- Each event has a number, the same on the live connection and pushed through UnifiedPush: a
  phone with ntfy too shows it once. The servers hand their events to `imkr remote` in
  `live-events.jsonl` in the state directory (0600, the last 64, nothing of a screen).
- A device has one live connection: a newer one ends the older; `imkr remote forget` ends it.
- `imkr push test` reaches the phones that listen live too.
- The app no longer compares its own looks at the machine to notify while it is open: the live
  connection does that, open or closed.
- The apps' core (`mobile/core`) has `Listener`, the live connection with its reconnecting, for
  the Apple app to use as well.
- The Android app shows a pane at the phone's size: the pane takes as many columns and rows as fit
  the screen at a readable 12 sp, so Claude Code and other programs redraw for the phone, also
  when it is turned or the keyboard opens. It gets its own size back when the phone leaves the
  pane or the app, or 12 seconds after the phone's last read if it just vanishes; at the size the
  layout has by then. *Phone size* in the pane's top bar turns it off for the full-width view.
- `POST /api/read` takes `fit` (the device's columns and rows), `POST /api/release` gives the pane
  back; `imkr read --fit COLSxROWS|off --holder NAME` does the same for another machine's pane.
  Two phones on one pane: the smaller size of the two.
- The app's session list goes in one character per level instead of two, so a bee's bee and
  its panes stay on a phone's screen.

## 0.21.157 — 2026-12-11

- The release attaches the signed Android app: 0.21.156 signed it, but stopped before the upload
  because the runner's apksigner names the certificate as `V2 Signer:` rather than `Signer #1`.

## 0.21.156 — 2026-12-11

- `imkr remote` serves the apps' API over TLS 1.3 (post-quantum key exchange) on a port of its
  own, 4658 next to the page's 4657, with a self-signed certificate of the machine: made once,
  kept in `remote-tls.pem` (0600) next to the other state, used again after restarts. The pairing
  link and `imkr remote pair` carry its SHA-256 fingerprint; the app trusts exactly that
  certificate and checks that the server holds its key, so whoever answers in the machine's place
  gets neither the token nor a keystroke. The page stays on plain HTTP.
- `imkr remote rotate-cert` makes a new certificate; apps paired before must pair again.
- `remote_tls_listen` opts in to the apps from the home Wi-Fi (a LAN address, or `0.0.0.0`):
  only the apps' API is served there, the token still required. Default: where the page listens.
- Phones paired before TLS move to it by themselves at the app's next start: they ask for the
  port and certificate over the VPN connection they already trust (`GET /api/tls`), prove it works
  over TLS and keep it. Without it they keep plain HTTP, inside a VPN only, as before.
- The app says when a machine shows another certificate (*not the machine this phone was paired
  with*) and when a pairing link's certificate part is damaged. The core speaks HTTP itself now
  (ureq is gone): one request, one deadline, one size limit, plain or pinned TLS.
- Each release has the Android app as `imkr-android.apk`, with a `.sha256` in `sha256sum`'s
  format: built from the tag with every check of the app, signed with the project's release key,
  versionName the tag's version and versionCode from it (0.21.156 is 21156). The release notes
  and the workflow's log print the signing certificate's SHA-256; the README and *On the phone*
  say how to check it with `apksigner verify --print-certs`. Without the key a build still works
  and stays `app-release-unsigned.apk`; the release job fails instead of attaching it.
- The app says when the paired machine runs a newer imkr than itself, and links that release's
  APK. It reads the machine's version from `/api/state` and asks nobody else.
- The Android app notifies you when an agent waits for you, fails, runs out of its account or
  (if you turn it on) is done, also while the app is closed, through UnifiedPush — a distributor
  such as ntfy, no Google Play Services or Firebase. A tap opens the agent's pane. Each kind has
  its own switch and notification channel; without a distributor the open app notifies from its
  own polling. `imkr push test` reaches the paired phones too.
- `imkr remote` takes a device's push address and Web Push keys with `POST /api/push` and keeps
  them with the pairing: unpairing in the app or `imkr remote forget` ends it. What is sent is
  who and where, never the pane's content, encrypted for the phone (RFC 8291, `aes128gcm`), so
  the push server in between cannot read it. Only HTTPS addresses (plain HTTP to loopback or a
  VPN's 100.64.0.0/10); the address is logged by its host only. Same quiet rule and two-minute
  limit as `[push]`.

## 0.21.155 — 2026-12-10

- imkr builds and runs on macOS (Apple silicon, `aarch64-apple-darwin`). Everything that asks the
  system about processes (working directory, command line, environment, children, the binary
  that was replaced, open files, mounts) goes through one platform module: Linux reads `/proc` and
  signals through a pidfd as before; macOS asks libproc, sysctl and kqueue. The release has a
  `imkr-aarch64-apple-darwin.tar.gz` with its checksum; `install.sh`, `imkr upgrade` and
  `imkr hosts sync` pick it on a Mac. CI runs fmt, clippy and the tests on macOS too.
- What is weaker on macOS: a signal is sent after checking the process is still the one imkr
  started (Linux's pidfd makes that exact); a passed descriptor gets close-on-exec just after it
  arrives; the environment of Apple's own system binaries can't be read (agents such as Claude
  are not affected); desktop notifications and images from the clipboard aren't there yet. The
  Hyprland screen backend and the systemd boot unit stay Linux only.

## 0.21.154 — 2026-12-10

- The Android app's session list looks like imkr's sidebar: grouped by machine (one that is off
  greyed and shut, one without sessions says so), keepers first with ⚑ and their bees under them,
  the sidebar's glyphs and colours for each agent, a working agent's spinner, and closed sessions
  in a *Closed (n)* group, shut to begin with. What you open or shut stays so across restarts. The
  dark theme is imkr's own; Nerd Fonts' symbols (Symbols Nerd Font Mono, MIT) are built in.
- A pane in the app opens at its full width, its text sized to the screen, without resizing the
  pane on the machine; pinch zooms in, drag moves, double tap fits again, upright and sideways.
- `/api/state` also lists the machines that did not answer, with a `problem` (`offline`, …).
- `/api/pair` refuses (422) a device named like the machine; the app now suggests the phone's own
  name. Devices paired before keep their names.
- `imkr remote`'s settings and files are now named `remote` too: the config keys `remote` and
  `remote_listen` (were `web`, `web_listen`; the settings entry *Remote control for phones* sets
  `remote`), and in the state directory `remote.log`, `remote-devices.json`, `remote-seen.json`
  and `remote-pairing.json`. The first imkr of this release renames them once: the two keys in
  the config file (every other line, comment and the order stay as they are) and the four files,
  so paired devices stay paired. Where the new key or file already exists it wins and the old
  one is left alone. After that nothing reads the old names. `imkr settings sync` keeps
  `remote` and `remote_listen` on each machine, as it kept `web` and `web_listen`.

## 0.21.153 — 2026-12-10

- `imkr web` is gone; it is `imkr remote` since 0.21.152 (ai-brain-harness calls the new name
  since 0.12.6). `imkr web` now fails like any unknown command, and the usage it prints names
  `imkr remote`. A remote server still running under the old name (`imkr web --background`)
  fails its restart after this upgrade. A running imkr session brings it back as
  `imkr remote` within a minute; with no session running, nothing does until one starts —
  start it by hand with `imkr remote --background`.

## 0.21.152 — 2026-12-10

- `imkr web` is now `imkr remote`: the Android app is native, and the command is named for what
  it does. `imkr remote pair`, `devices`, `forget`, `page`, `state` and `send` as before. `imkr web`
  still works for this release and says on stderr that it is now `imkr remote`; ai-brain-harness
  calls `imkr web page|state|send` and moves to the new name next. The settings keys (`web`,
  `web_listen`), the paired devices and the log (`web.log`) keep their names, nothing to migrate.
- For the native apps, `imkr remote` also takes a paired device's token as
  `Authorization: Bearer <token>` (exactly that form, bounded length), pairs over
  `POST /api/pair` with JSON, reads a pane over `POST /api/read` and types named keys over
  `POST /api/keys`. An expired, used or unknown pairing code gets one and the same answer.
- Ctrl-C is a key only the user may send (`imkr remote`, the app, `send --for-the-user`); an
  agent's `send --key ctrl-c` is still refused.
- New: the Android app (`android/`), a native Kotlin/Compose view over a shared Rust core
  (`mobile/core`, UniFFI): pair by link, sessions and agent states of every machine, read a
  pane, type into it with a key bar, unpair. Not published yet. The core refuses plain HTTP
  outside this device and a VPN (100.64.0.0/10) and keeps the token out of every log and error.

## 0.21.151 — 2026-12-09

- Release builds use thin LTO, one codegen unit and no symbols: 13.7 MB to 10.5 MB.
- The sidebar borrows the watcher's session lists instead of copying them per frame
  (17.4 MB to 0.8 MB allocated per build with 180 sessions).
- `git status` for the sidebar runs in a thread: a slow repository no longer holds up input.

## 0.21.150 — 2026-12-09

- Fix: `imkr new --start` with `IMKR_SOCKET` set started its server on the default socket and
  then waited in vain on the given one. The server now listens where the client waits.
- The end-to-end scripts in `tests/` pass again on the current build.

## 0.21.149 — 2026-12-09

- Code structure: `app.rs` is now `src/app/` (one file per theme), `cli.rs` is `src/cli/` (one file
  per command); the longest functions are split into named steps. No change in behaviour.

## 0.21.148 — 2026-12-09

- Code: clippy::pedantic is on; comments carry no ticket numbers, dates or names.
- Sizes that could overflow (web resize, tmux socket, menus) now saturate instead of wrapping.

## 0.21.147 — 2026-12-09

- imkr calls `ai-brain-harness` by its English names (`message`, `notice`, `keepers`, `--from`,
  `--machine` …). This needs ai-brain-harness 0.11.0 or newer.

## 0.21.146 — 2026-12-09

- imkr brings a plain `keeper` skill: `imkr skill keeper --install`, and `imkr skill --install`
  adds it where no keeper skill is yet (one from AI Brain stays). `imkr keeper` names both ways.
- README: AI Brain is an optional integration; without `ai-brain-harness`, imkr never calls it.

## 0.21.145 — 2026-12-09

- First release from the fresh open-source repository: one cleaned commit, private
  data removed, `AGENTS.md`, `SECURITY.md`, `CONTRIBUTING.md` and this changelog added.

## 0.21.144 — 2026-12-09

Security hardening ahead of the open-source release.

- `imkr web`: at most 64 connections at once, 20 s for a whole request head, the device
  token compared in constant time, and a warning when it listens outside loopback and a VPN.
- Contact messages reach `ai-brain-harness` on stdin (needs harness 0.10.0); push
  addresses and bodies reach curl as a config on stdin; logs name only the push host.
- Poisoned locks are recovered instead of panicking in turn, so one failed helper thread
  no longer ends the server.
- The socket directory must be a real directory owned by the user.
- `imkr upgrade` and `install.sh` refuse a release without a checksum.
- Every `unsafe` block is documented; undocumented ones are denied.
- Dependencies updated (all RustSec advisories cleared); cargo-deny and CI on every push.

Earlier versions were released without a changelog.

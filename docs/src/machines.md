# Other machines

The machine you sit at is the **operator**, the beekeeper if you like (the *Imker* imkr is named
after): it tends every hive, every machine with its sessions and agents, and every connection
starts there, with your ssh keys. Any of your machines can be the operator, whichever you sit at.

One imkr for the sessions here and on other machines, without an imkr inside an imkr: the
sidebar and the session list (`Ctrl+B S`) show every machine's sessions, and picking one switches
this terminal over to it. Every machine of yours is in both lists, also one where nothing runs,
one with only closed sessions, one that does not answer and one only the register knows: as
*+ new session…* with why (*nothing runs there yet*, *not reachable*, *in the register, not
reached yet*), and in `Ctrl+B s n` with the same words. imkr runs on that machine and keeps its shells and agents going when the
connection drops; this terminal stays the client, so keys, clipboard, images and the window size
are local. On the other machine the list offers this one's sessions to come back to. Machines
are marked from where you sit: `⌂` is the one your terminal runs on, `⇄` any other, and the
control bar says `⇄ machine` while you work on one you do not sit at. Every machine shows them
all: on another one, your terminal tells its imkr what runs on yours and on every machine yours
knows, so you go from there straight to a third, connecting from your own machine with your own
ssh keys.

Machines come from the settings and from `imkr --host`:

```toml
hosts = ["workstation"]   # as ssh knows them, e.g. from ~/.ssh/config
```

`imkr --host server` goes straight to a session there (`-s NAME` picks one), and remembers the
host. Plain `imkr` goes back to the session used last, wherever it was; with *Session list on
start* in the settings it opens the session list there first. If the machine is out of reach, it
shows a session that runs here and says why in the bar. If none runs here, it says why and asks for
the name of a new one; without a terminal to ask in, it ends and starts none.

It runs `ssh -C server imkr proxy` through a login shell, with `~/.cargo/bin` and `~/.local/bin`
added to the PATH, so ssh should log in without a password (keys, an agent or `ControlMaster`).
The sessions there are listed every 5 seconds with `imkr ls --json`, which needs this version
of imkr there too; the sidebar says if it is missing or the machine does not answer. If imkr is
missing on a machine, `imkr --host` offers to install the latest release there (into
`~/.local/bin`), and `imkr hosts sync` brings every known machine up to date at once: installed
where it is missing, upgraded with all its running sessions everywhere else. With
Tailscale, the machines of your tailnet that are online and not used yet show as suggestions when
you start a session on another machine (`Ctrl+B s n`), by their MagicDNS name.

### A machine that does not answer

A machine that takes the connection but never answers is given up after a minute. Typing a password or
confirming a new host key takes as long as you need; only what a jump host or a `ProxyCommand` asks
counts towards it. With a `ConnectTimeout` of your own in `~/.ssh/config`, yours holds; `0` there
waits without an end, while `none` is the same to ssh as no setting.

### When the connection breaks

A session on another machine runs on when the line to it breaks: Wi-Fi changed, the laptop asleep, a
VPN gone for a moment. Your terminal says so over the last picture and tries again by itself, at once
and then after 1, 2, 4, 8 and 15 seconds, from then on every 15 seconds for as long as you leave it
open. `Enter` tries right away, `Ctrl+C` leaves.

What you type meanwhile is **not** sent, not later either; once connected again imkr says so. A line that
goes silent without an end is noticed after 15 to 20 seconds. What you type in that time may arrive
late or be lost, as with any ssh connection.

imkr stops trying when the machine answers and the session no longer runs there, when it refuses the
login, and when ssh would have to ask you something (a password, an unknown host key): it ends and says
why. Nothing is started on the
other machine by reconnecting.

A terminal on another machine gets at most 20 pictures a second while programs write; what you type
shows at once.

When another machine sends you on to a session here or on a third machine, when your session there ends
and imkr goes to another one, or when that machine turns you away and imkr shows a session here, a new one you name too, imkr
first says where you were and what comes next. Only `Esc` goes on, and does nothing else; the session
shows once you have let go of the keys for a second. Whatever else you type is left out. That machine decides when it happens, and
the Enter meant for it must not answer an agent somewhere else.

### Machines that know of each other

You add a machine once, by hand, on any of your machines (`imkr hosts add NAME [ADDRESS]
[--user USER]`, or `imkr --host NAME`), and the others learn of it. Every machine keeps a
register of your machines: name, machine id, address, login, and when that was last true. Once a
minute, when the machines ask each other for their sessions anyway, each sends its register and
gets the other's back, and both join them: if A knows B and B knows C, A learns of C. Whoever
reaches a machine is in its register too, at the address its ssh connection came from, so a new
laptop that reaches the desktop shows up on the desktop as well.

**What a machine is called, where it is, its login and its key change only by its own word**, or by
what you do on this machine (`imkr hosts add NAME ADDRESS`, a pairing). Other machines introduce new
ones and fill in a missing address, an IP address and no name, nothing more: otherwise one that was taken over could give its own
address for another, and the session you open there, `imkr send` and `imkr msg` would go to it (up to
0.21.229 they did). Its own word is a login here, or an answer from where that machine is known to be:
a host's name alone does not prove it, as any paired machine can bring a host of any name here. Its
address is the one the connection came from or went to, not the one it claims. This has a price:

- A machine with a **new address** in your VPN tells every machine it asks for sessions, which it does
  each minute as long as a session runs on it. Others do not pass the address on. Where it does not
  get to (no session runs on it, or it cannot reach that machine), type `imkr hosts add NAME ADDRESS`
  there. The same goes for an address you typed with `hosts add`: it holds on that machine only.
- Where you typed a **name for an address** (`imkr hosts add nas nas.example.org`), your other machines
  do not take it over, as it could be anything in their ssh config: add the machine on each of them. One
  that came from another machine up to 0.21.229 is not tried any more.
- A new **name** of a machine is likewise known where it logs in or is asked itself. Until then it goes
  by the old name here, also for `imkr hosts rm`. With two machines of one name that takes out neither
  and names their ids: give the one you mean.
- A new **login** is known where the machine logs in itself. An answer changes none, as one machine can
  be a host here twice, as `alice` and as `root`: each of the two keeps the login you gave it.
- A machine you add under **another name and another address** than the register has for it shows
  twice, once under each name: that it says it is the same one is not enough. `imkr hosts` shows
  what such a host says. The same goes for one installed anew behind a host of another name.
- A machine with a **new key** but its old id is paired again with each machine it is to get into.
- A machine ssh reaches through a **port of its own or a jump host** (`Port`, `ProxyJump` in
  `~/.ssh/config`) has no address in the register from that: another machine can have the same one. It is
  known by the name you gave it there, and no other machine fills in an address for it.
- An **address you type** with `imkr hosts add NAME ADDRESS` stays one of that machine, also when it logs in
  from another one: at home and over the VPN it is the same machine. Typed wrong, type it again: that
  moves only NAME, not the machine that answered at the wrong one.
- **Where a paired machine is** shows in its ssh connection. What it says of its own address does not count,
  and `imkr hosts add NAME ADDRESS` from there is refused; `imkr hosts add NAME` makes it known here.
  imkr asks it there, not by its name, which could be that of another machine; only a name of your
  `~/.ssh/config`, or a host you added yourself, is asked the way you set up.
- A **name of your `~/.ssh/config`** is yours, also if you only gave it a login or a port there: no machine from the register becomes a host here by one, be
  it new or renamed to it, as a machine picks its own name. A renamed one stays under the name it had here. For
  a new one `imkr hosts` says so; if it is the machine you have there, `imkr hosts add NAME` once.
  An entry that only repeats what ssh assumes anyway cannot be told from none, so such a name is not protected.

A wrong address an imkr up to 0.21.229 took in stays after the update. Look through `imkr hosts`
once: *the same machine as NAME* behind a host you did not add under two names means that the
other machine answers in its place. `imkr hosts add NAME ADDRESS` with the right address mends it: that is the machine called NAME, whatever
answered under it so far. If two machines go by that name, it changes neither, names their ids and asks you
to take one out first, or to give one another name. The key known for
that machine until then lets nobody in here any more, as another machine may have brought it; its own
one comes back when this machine asks it, within a minute or two. If only the address is wrong, a login of the machine itself over your VPN mends it too. Versions up to
0.21.229 still believe what others say of a machine, so update all of yours.

A machine from the register shows as a host once ssh got in from here, without prompting, and
imkr answered there; until then `imkr hosts` lists it as *in the register, not reached yet*, and
it is tried again every ten minutes. For a quarter of an hour after this machine paired, or
after the machine's entry last changed (a machine paired just now), it is tried every minute
instead: the new machine learns this one's key only with the next exchanges. imkr does not search your network: it never knocks at a
peer of your NetBird or Tailscale network that no machine of yours named, and it never lists the
peers of a NetBird network at all. Such a network is often shared with other people's machines,
and nobody who installs imkr is to see them all.

`imkr hosts rm NAME` takes a machine out everywhere: it leaves a removal with its time in the
register, which travels like any entry, so the machine does not come back over the others.
`imkr hosts add NAME`, on any of your other machines, takes it back; so does pairing it again.

### Pairing a new machine

A machine imkr finds in the register still needs ssh to let it in. Instead of copying keys into
`authorized_keys` by hand, pair the new machine with **one** of yours, with a code:

```bash
# on a machine you already have (it shows the code and waits 10 minutes)
imkr hosts pair
# on the new machine, with the address the first one showed; it asks for the code
imkr hosts join https://100.96.1.2
```

The code is typed when `join` asks for it, or piped in for a script; it is not taken as an argument,
because every account on a machine can read the command lines on it and the shell keeps them in its
history.

`hosts pair` listens on this machine's VPN address (100.64.0.0/10, Tailscale or NetBird), or on
127.0.0.1 without one, on port 4659. Without a VPN name this machine's address in the local network:
`imkr hosts pair --listen 192.168.1.20` (`ADDR[:PORT]`); it never listens on a public address, on
all of them, or on an IPv6 link-local one (`fe80::…`), which other machines cannot use as shown.
A firewall must let the port in; with ufw on, `hosts pair` prints the line for it, such as
`sudo ufw allow in on wt0 to any port 4659 proto tcp`. The code is good for ten minutes and five wrong tries. Typing it on the new machine is
the confirmation: whoever knows it sits at both.

Everything goes over TLS 1.3, and the code proves to each machine that the other end is the one
with the code on its screen, not someone in between ([the pairing protocol](pairing-protocol.md)).
Up to 0.21.227 this went in plain HTTP, protected by the VPN alone. Both machines need a newer
imkr now: an older one is told to run `imkr update` and nothing is taken from it. Machines paired
before stay paired, they have talked over ssh all along. Whether someone sat in between back then
cannot be told afterwards; to be sure, compare what `imkr hosts key` prints on one machine with its
line in `~/.ssh/authorized_keys` on the others.

Both sides then let each other in with their own machine key `~/.ssh/imkr-<machine id>` (ed25519,
comment `imkr@NAME`, made by imkr on that machine where it is missing, so it was never anywhere
else), take each other's register and ssh host keys (into
`~/.local/state/imkr/machines/known_hosts`, so the first ssh does not take a key unseen), and
become hosts of each other. Nothing else asks first: there is no searching of the VPN, and no key
gets written without a code.

**Once is enough.** The register entry of a machine carries its key, and every machine that gets
the entry lets that machine in. Within a minute or two, as the machines ask each other for their
sessions, the new one's key reaches all your other machines and theirs reach it. Only a **paired** machine takes keys at all: one with a key of its own
from `hosts pair`, `hosts join` or `hosts key`. A machine you only reach by a login you set up
yourself (a server you use with `--host`, a machine that is never paired) never stores the keys
of others and never touches its `authorized_keys`, not even for a backup, however often your
machines ask it for its sessions. Keys are taken
only from a machine that may hand them on: on the machine that is asked, the asking one has just
logged in (by a key you set by hand it has a shell there anyway; by a key of imkr's it was paired);
on the asking side, what comes back loses the keys it passes on for others, because answering does
not prove those may get in. The answering machine's own key stays: ssh has just checked its host
key, so a machine that runs no session (and so never asks anyone) still gets its key to the others. `imkr hosts` says for each machine *paired* (imkr lets it in) or *key by hand* (a line you
wrote lets it in).

**One key per machine.** imkr pairs with `~/.ssh/imkr-<machine id>`, not with `~/.ssh/imkr`: that
one may be the same file on several machines (copied by a dotfile manager such as chezmoi), and a
key that several machines hold cannot be taken from one of them. A key that the register shows
for more than one machine lets in none of them (imkr removes its lines for it). ssh is offered the
own key first and `~/.ssh/imkr` after it, so lines you set up by hand keep working.

**Revoking.** `imkr hosts rm NAME` takes the machine's key out of `authorized_keys` here, and the
removal travels with the register, so every other machine takes it out too. A machine whose key
imkr removed cannot bring itself back. Only a later pairing or `imkr hosts add` undoes a removal,
and that has a time of its own in the register: a machine that merely reports itself, however late,
stays out, and what it says about having been let in does not count (`imkr gate` knows which machine
logged in). It cannot run `hosts add` for itself on another machine either. Entries dated more than
five minutes ahead are refused, so a machine whose clock runs that far ahead is not heard until its
clock is right. Up to 0.21.227 a machine could undo its removal by telling a third one
that it is there before that one had heard; if you took out a machine you do not trust, look at
`imkr hosts` once more after the update. An imkr that old also does not note the time of letting in:
a machine you took out and added again **with it** can be taken out once more after the update, as soon
as one of your machines still knows the old removal, and it stays out even when all of them are updated.
`imkr hosts add NAME` on an updated machine lets it in again everywhere; on that machine itself once it
has asked the other one for its key, which needs ssh to get there. Otherwise pair the two again. A key
you also put in by hand stays; imkr says so.

What a machine brings in before **all** your machines have heard of its removal stays: a paired machine
may introduce new machines with their keys, that is how pairing once is enough, and one that has not
heard yet still takes them and passes them on. After taking out a machine you do not trust any more,
look through `imkr hosts` and take out what you do not know, and look again some minutes later. A
machine that was off hears of the removal only when it is back: look once more then.

**What a paired machine may say.** Names, ids, accounts, addresses and keys that come with a register
are checked before they are kept, and once more before a line of `authorized_keys` is written.
A key that is known here changes only when that machine itself logs in and names another one, or when
you pair it with this machine again. Once a machine has logged in or answered here itself, no other
one brings a first key for it either, only a machine you pair with this one. The same goes once you typed
`imkr hosts add` with its address here, or to take it back.
Nor can one give a key that is known here to a second machine, or take it for its own: the key stays
with the first one known with it, also after that one is taken out. Only with a key not heard of
here yet can a paired machine be first, and give it to an id it made up: that of a new machine, or a new
one of a machine known here, before that one logged in with it. That lets nobody in
who does not hold the key, but the real one then goes by the wrong name here, or by its old key: take the unknown
machine out with `imkr hosts rm` (taking out the real one alone leaves that line, and with it its
key, in place) and pair the real one with a new key (on it, remove
`~/.ssh/imkr-<machine id>` and its `.pub`, then `imkr hosts key`).
Versions up to 0.21.227 did not: a paired machine could send a key with line breaks in it and so
get a line without `restrict` and `command=`, a login of its own, which `hosts rm` did not take out.
If a machine you do not trust was ever paired, look through `~/.ssh/authorized_keys` for lines you
did not write; imkr's own all start with `restrict,pty,command=`.

A paired machine speaks for its agents and for the user sitting at it, for nobody else: `--from` takes
an address (`claude@laptop:api/0`) or `"the user at …"` with that machine's own name, no other words,
and without `--from` the message is from that user too. An answer on the board (`imkr answer reply`,
`imkr question answer`) is from that user as well; one you give on a phone names both, `the user at
laptop, on Pixel 9`. After you renamed the machine, until this one hears of it, the message comes
under the name known here. In front of an agent too always stands the machine its message came from, by
that name, whatever `--from` says, and only if that name is its own (see below): `imkr/0` or `codingmachine:imkr/0` from `laptop` comes as
`laptop:imkr/0`, and from the outbox of a host under the name of that host. No message is passed on to a
third machine, which would take it for the word of the user or an agent here: send it there from where
it comes from. From the outbox a machine gets only what is held for it.

Nor does it get on to a third machine from here with imkr: `imkr tap`, `read`, `mail` and `cp` with an
address there and `--host` are refused, as it would come there with this machine's login. With `hosts
add` it makes only itself known here, and not by a name your `~/.ssh/config` has anything for, be it a user or a port alone.

**ssh is never given the bare name a machine gave itself.** It could be that of another machine: an entry
of your `~/.ssh/config`, or whatever the DNS has for it. So it stands in front of the machine's agents
only if it leads to that machine from here: as a host here that is it, or because the register has an
address for it, which it has once the machine asked this one for its sessions, or was paired. ssh then
goes to that address. Otherwise the name of the host it is here stands there. A machine that is neither,
or that is called like an entry of your `~/.ssh/config` and is no host here, whatever its address,
has no agents that can write here, and starts no session for a pane of its own; its user still is heard.
Type `imkr hosts add NAME` here, which counts once it answers, or pair the two.

The same goes for what you send. `imkr msg NAME:…`, `imkr read NAME:…` or `--host NAME` with a name that is no host here
(`imkr hosts` lists them) and not in your `~/.ssh/config`, but that a machine in the register has, goes to
the address noted for that machine, and imkr says so: if you meant another machine that has this name in
the DNS, `imkr hosts add NAME ADDRESS` it. With no address ssh is not started, a message waits in `imkr
outbox` and imkr says that too. `imkr cp` copies nothing to or from such a name while it is no host here,
and goes to the same address as ssh then, with your own key. A machine of the register becomes a host by itself
once this one reaches it and an imkr answers there; `imkr hosts add` does it at once. Any other name you type goes to ssh as it
is, and an address or `localhost` always does, also if a machine calls itself by it. A machine called by an address, or by
a name with more than plain letters, digits, `-`, `_` and `.`, becomes no host here by itself.

A name a machine gave up, as it took another one, still is not handed to ssh. What waits under the last one
it had is for that machine, and for a week the next machine that takes the name does not have it yet,
unless it is a host here. Nor can it make itself the host of that name with `hosts add`, or of one that
still is another machine's. If you want the name for a machine of your own, `imkr hosts add` it.

`imkr hosts rm NAME` drops what waits in the outbox here for that machine and says how many messages that
were, as the next machine of that name would get them. `imkr hosts add NAME` without an address brings back
the very machine you took out, and says so; with an address the name is for the machine there.

What the agents of a session report to a
pane on a machine that is not known like this waits in the outbox too. It waits 24 hours, for the machine
to ask for it. What a paired machine can still have this one do is try a machine it introduces, at the IP
address it gave, and ask that one for its sessions every few seconds once an imkr answers there. An address
from before this version may be a name; of your hosts it is kept. And when you pair a machine that is called like
an entry of your `~/.ssh/config`, imkr takes it for the one you have there, as you let it in yourself.

A session it starts here (`imkr new --by`, `imkr spawn`) is always for a pane on that machine, whatever
address it names: the pane gets the reports of the agents in it. One it brings back here from a hive
stays under its keeper only if that one is on the same machine, or if this machine has noted the same
keeper for it, in the session or in its own copy of the hive; put it back with `imkr set-parent`, on
this machine itself. The same holds for the hives and the archive this machine takes over from it. A
session that is there stays whose it is: a paired machine changes neither for whom it runs nor, unless
it was started for a pane of its own, whether it is marked as a keeper's.

**Two machines of one name** speak for no user here, neither of them, and nor does a machine that goes
by this one's name: give one of them another `name` in its config. A name also stays with the machine
first known by it here: any paired machine can say that another one is gone or has a new name, so that
alone does not free the old one. What frees it is `imkr hosts rm` on this machine, or pairing the new
one with it, so after installing a machine anew do one of the two on every machine where it is to speak
for you again; a removal that only came with the register is not enough. The name of a host here counts
as taken too, also while that host has not answered yet; one you added without an address, where your
ssh config has nothing for the name either, goes to the machine of that name in the register if there is only one. A
machine that logs in here with a new name frees its old one, unless a host here has that name. A machine
you installed anew is a new one with its old name. The refusal and `imkr hosts` name the ids of both;
take the old one out with `imkr hosts rm ID`. By the name none goes: imkr asks which you mean, also when one
only had that name before, or has it in another spelling (`Carol`, `carol.`). A name
with characters that do not show, with signs such as `]` or `:`, or with letters outside the Latin
alphabet, some of which look just like Latin ones, speaks for no user either (nor does a host here with
such a name, or with more than a plain login before the `@`), and its agents cannot
write to yours: the name stands in front of what they write, where it could pass for a sender of its
own. The same goes for one of more than 64 characters or with "the user" in it. A name with a full stop
or another sign behind it counts as the one without. An umlaut or accent has to be one character: some
programs on a Mac write `ü` as a `u` and a mark of its own, which looks the same and is refused; type the
name anew then. Give such a machine
another `name`. In front of its agents only plain letters, digits, `-`, `_` and `.` count, as in the name
of a host: the DNS reads some other characters as digits. A machine called `büro` can write here as
the host it is here, which pairing makes it. Of two machines of one name the agents of the one first known by it here still can write
to yours. Those of the other one cannot, as the answers would go to the first, nor those of one that goes
by this machine's name, as `localhost`, or by the name of a host here that has not answered yet; unless it
is a host here under a name of its own, which then stands in front. Out of the outbox here a machine
gets what is held for the host it is here, and for the name it gives itself if that is its alone and not
in your `~/.ssh/config`; where it gets nothing, `imkr msg` says so when it puts a message there.

There are two rules for a name, one for each way a machine is heard:

| How it is heard | What is known for certain | Who speaks for the user there |
|---|---|---|
| It logs in here (`imkr gate`) | its id, by its key; the name is its own word or that of other machines | the machine alone with that name. Of two, none: here nothing tells which one you mean |
| This machine asks it and takes its outbox | where it is: ssh checked the host key of the host you know by that name | the host by that name: one ssh reaches by the name itself, or at the address it was paired at. At an address from the register or from `hosts add`, only if no other machine has or had that name here |

So with two machines called `laptop`, the one you reach as `laptop` is still heard when this machine
fetches from it, while neither is when it logs in here.

**Where a machine is** only it says itself, by logging in here; otherwise a pairing with this machine or
`imkr hosts add NAME ADDRESS` typed on it. What another machine says of that is taken only
while no address is known. A host here does not go over to the next machine that takes its name, and a
machine that answered before and now has the id of another one is not taken for that one, unless your ssh
config says where it is. `imkr hosts rm` of such a host may then mean that other machine, once the
first one is out; it says whom it took out.

What a paired machine still can do is be a nuisance: take another one out of the register, or claim its
name, so that neither speaks for you here until you take one out. It can also be the first to name a
machine not known here yet, with a wrong address. The real one, once it logs in here, is known with its own
address and login, but the host of that name stays what it was, and what you send there goes to the
wrong machine until you type `imkr hosts add NAME ADDRESS`. Look through `imkr hosts` now and then: it
shows where each host is.

This is about what imkr itself says of a message. A paired machine can type into your agents
(`imkr send`, or a window of yours it shows), and what it types can spell out anything, also the line
`[imkr message from the user at …]`. An address is its word too: it can name an agent of another
machine. Pair only machines you trust like this one.

**Only its own lines.** imkr writes and removes only lines that end in `imkr:<machine id> NAME`.
Every other line of `authorized_keys` stays byte for byte. Before the first change the file is
copied to `~/.ssh/authorized_keys.imkr-backup`; it is written whole through a file beside it, mode
0600. A file that is there but cannot be read is left alone, and imkr says so: who gets in did not
change then, also not by `hosts rm`. If a machine's key is already in a line of yours, imkr adds none (ssh takes the first line
with a key, so a second, restricted one would change nothing).

**What the restriction protects, and what not.** imkr's lines look like

```
restrict,pty,command="/home/you/.local/bin/imkr gate MACHINE-ID" ssh-ed25519 AAAA… imkr:MACHINE-ID laptop
```

`restrict` turns off port, agent and X11 forwarding and the user's `~/.ssh/rc`; `pty` is allowed
again because hosted windows (`imkr --host H new`) attach with a terminal. `imkr gate` runs a
command only if it is exactly in the form imkr itself sends over ssh (a login shell running
`imkr …` with the variables imkr sets), checked by building it again, and only the commands imkr
sends by itself: what the lists, messages, hosted windows, `imkr --host`, `spawn`, hives, `settings
sync`, `hosts sync` and the phones need. Everything else needs a login of your own there, such as
`account`, `hosts rm`, `plugin`, `hive rename`, `connect`, `remote`, `run`, `screen allow` or
`wabe install`. So if you call imkr on that machine yourself (`ssh -i ~/.ssh/imkr-… laptop 'imkr …'`), use your own key for it.
So a paired machine gets no shell, no `scp`/`sftp`, no tunnel into your network through this one, and
cannot pair further machines here. It is **not** a sandbox: `imkr send` and `imkr new -- CMD` type into
panes and start programs, which is what imkr is for, so a paired machine can do what you can do
in a pane. Pair only machines that are yours. A machine that was taken over before you revoked it
may have handed on keys of its own in the meantime: check `imkr hosts` afterwards.

**Machines set up by hand before.** They keep working as they are. To move them to keys of their
own, so each can be revoked alone:

1. On each machine that is to take part, once: `imkr hosts key` makes `~/.ssh/imkr-<machine id>`
   and puts it in the register; from then on it is paired. (A pairing does the same.) Over the
   next minute or two every paired machine that already reaches it by the old key takes the new
   key in, as an imkr line. Machines you leave out (servers) stay as they are.
2. Wait until `imkr hosts` on every machine says *paired* for all the others.
3. Then remove the lines with the old, copied key from `~/.ssh/authorized_keys` on each machine,
   take `~/.ssh/imkr` out of the dotfile manager and delete it. From then on `imkr hosts rm NAME`
   shuts that one machine out everywhere.

Until step 3 a removed machine still gets in by the copied key: imkr does not touch lines it did not
write, and it cannot tell which machines hold a copied key.

Over a paired key, everything imkr does between machines works: sessions, switching, hosted
windows, messages, hives, archive, `settings sync`, `hosts sync` upgrading imkr. Installing imkr
on a machine that does not have it (`hosts sync`, `imkr --host`) needs your own login there; a
paired machine always has imkr. Older versions of imkr ignore the keys in the register; they need
`imkr update` to take part.

**NetBird and Tailscale.** The machines of your tailnet that are online and not used yet show as
suggestions when you start a session on another machine (`Ctrl+B s n`, group *Tailscale*);
`imkr hosts vpn` lists them and what imkr knows of each (`imkr hosts tailnet` still works). A
NetBird network is offered nowhere, not in `Ctrl+B s n`, not in `imkr hosts vpn`: imkr does not
even ask `netbird` for its peers. Your own machines there come in the ways above (`imkr hosts
add NAME ADDRESS`, the register, `imkr hosts pair`), and imkr then reaches them at their NetBird
address like at any other.

**Without `~/.ssh/config`.** imkr notes the address and login of every machine it reached
(`~/.local/state/imkr/host-routes.json`; `imkr hosts` shows them, `imkr hosts add NAME ADDRESS
[--user USER]` sets one by hand). ssh is called with the name as long as ssh knows it (an entry in
`~/.ssh/config`, or a name that resolves), else with that address. Host keys: for an address of
your own VPN (100.64.0.0/10, where Tailscale and NetBird give theirs) imkr passes
`StrictHostKeyChecking=accept-new`, so a machine seen for the first time is taken and kept in
`~/.local/state/imkr/machines/known_hosts`; a key that **changed** still stops ssh. Any other
address keeps ssh's own rules. imkr puts keys into `authorized_keys` only after a pairing with a
code (see *Pairing a new machine*); otherwise ssh must already let you in.

`imkr settings sync` keeps the settings the same on all known machines: the config (without
what belongs to one machine: `name`, `hosts`, `remote`, `remote_listen`), session templates, saved
layouts, the list of accounts (without their logins) and your own plugins (not the ones installed with `imkr plugin add`, every machine gets
those itself). imkr remembers what both had after each sync, so whatever one side changed since
goes to the other: the config setting by setting, the other files whole. What both changed keeps
this machine's setting (a file: the newer one). On the first sync, only missing config keys
travel, in both directions. Existing differing values stay on their own machines and are listed
as conflicts, even with `--yes`. Align them manually and sync again to establish a baseline.
Until then, later runs still protect those differences; changes to existing keys do not propagate.
A settings file on either side that cannot be read, or a config or account list that is not
TOML, stops the sync before anything is written, with the file and the reason.
An imkr up to 0.21.228 on the other machine does not say so, nor that its config is a link (into your
dotfiles, say): what it did not send is left alone there and named, until imkr there is updated.
Missing files are
copied, the config too; a file with nothing in it counts as missing, not as every setting taken out.
If you change a setting where the config is missing or empty, imkr writes only that one, below a line
that says so; the next sync brings the others back. Leave that line in, comments of your own may stand
above it. With three machines or more, sync first with one that still has all your settings (`imkr settings
sync HOST`): after a sync with one that has only a few, those few count as all there are.
The replaced file is kept in `.sync-backup/` next to the config, and running sessions
load the result. It lists what goes where and asks first (`--yes` does not); `imkr hosts sync`
does it too, after the update, with the same confirmation. Without a terminal it leaves
the settings as they were; use `imkr settings sync --yes` explicitly for unattended copying.
Files deleted on one machine are not deleted on the others.
Accounts are joined: each machine gets the ones it lacks, a subscription shows there as not logged
in until `imkr account login NAME`, and its default counts once it is logged in. An account with a
provider (its own server, key or model) and the default only come along when the sync is started on
the machine that gets them: a paired machine cannot bring them by itself, as agents there would send
their work to that server. The same goes for most settings: by itself a paired
machine brings only how imkr looks and what its keys do ([the list](settings.md#settings-that-stay-on-their-machine)),
layouts, and templates without commands. Nothing that runs a command, picks a program or an account, or
names an address comes, such as `[push]`, `[[hooks]]`, `[agent_commands]` and plugins. The sync names what
was left out. To bring a change to those to a paired machine, start the sync there. Logins never travel: two machines
renewing one login would log each other out.

A single window can run on another machine too, in the session you are in: `Ctrl+B w h` asks
for the machine, or `imkr --host server new [--dir D] [-- command]` from a pane. The program
runs in a new window of the session there (started if needed), and this window shows it, at its
size, typing into it. If the connection drops, it connects again on its own; if this machine
restarts, the window comes back with the session and finds the program still running there.
It closes when the program there ends; closing it here leaves the program running, in its window
there. An agent in it counts as one of this session's: its state shows on the window, in the
sidebar, the inbox and the agent list, and answering it from the inbox types there. Under the hood it is `imkr hosted server PANE` here and `imkr attach-pane PANE` there.

Agents of the other sessions, here and on other machines, are listed under *Agents* below this
session's own, grouped by session (`⇄ workstation · brain`), those that need you first. A click
goes to the session and shows the agent's pane. When one elsewhere comes to need you or finishes,
imkr tells you as it does for its own: in the bar, with a bell, and a notification.

Images reach agents on other machines too. An agent pastes an image from the clipboard of the
machine it runs on, and in a session on another machine that is not the one in front of you.
So `Ctrl+V` there looks first into this machine's clipboard (`wl-paste`, else `xclip`): an image
in it goes over the connection as a file into `~/.cache/imkr/paste/` on the other machine, and
its path is pasted into the focused pane, which Claude Code takes as the image. Without an image
`Ctrl+V` goes through as always. Files there older than three days are removed.

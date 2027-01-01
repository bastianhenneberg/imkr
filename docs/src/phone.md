# On the phone

`imkr remote` shows this machine's sessions on a phone, in the Android app (see below; an
iPhone app is beginning) or in
a browser: the agents that wait for
you or are done, with their last lines and buttons to answer (`1`, `2`, `y`, Enter, Esc, or a
line of text), every session with its windows and panes, and any pane as a terminal (xterm.js)
to watch and type into, with a row of the keys a phone lacks (Esc, Tab, Ctrl, arrows) and
Nerd Fonts' symbols built in, so prompts show their icons. *Fit*
gives the pane the phone's size while you look at it, else the page shrinks the pane's text to
fit. It works in any browser, Android or iPhone, and nothing is set up besides: the server is
part of the imkr binary and is updated with it (`imkr update` and `imkr hosts sync`).

The other machines imkr knows (`hosts`, and those reached with `--host`) are on the page too,
grouped by machine: their agents in the inbox, their sessions and panes, reached through ssh as
the session list reaches them. So one machine with `imkr remote` is enough; pair the phone with the
one that is always on.

A firewall on the machine must let the port in, on the VPN only. With ufw and NetBird:
`sudo ufw allow in on wt0 to any port 4657 proto tcp` (Tailscale: `tailscale0`). `imkr remote` and
`imkr remote pair` say so when ufw is on and the port is not let in. What it turns away (wrong
code, unknown device, another site's page) goes into `~/.local/state/imkr/remote.log` with the time
and the device's address, as do pairings: if the page never shows and the log has nothing, the
request did not reach the machine.

It listens on this machine's VPN address if there is one (Tailscale and NetBird both hand out
addresses from 100.64.0.0/10), else only on 127.0.0.1, port 4657; `--listen` or `remote_listen`
picks another address. Put it on a VPN, not the open internet: with the phone in the same
tailnet or NetBird network, `http://<address>:4657` is all it takes. In the home Wi-Fi,
`--listen 192.168.1.10` works too, but the page and its cookie then cross the Wi-Fi unencrypted;
`0.0.0.0` (every network) only with care. The Android app needs neither: it speaks TLS to the
machine's own certificate and can be let in from the Wi-Fi alone (`remote_tls_listen`, below).

```bash
imkr remote                 # serve; prints the address, and a code if no device is paired yet
                            # (the one in force, if `imkr remote pair` just made one)
imkr remote pair            # a QR code and code to pair another device, ten minutes, five tries
imkr remote devices         # the paired devices
imkr remote forget phone    # unpair one (or `all`)
imkr remote rotate-cert     # a new certificate for the apps (they pair again)
```

*Whole session*, at the top of an opened session, shows imkr itself in the browser: every
window, the sidebar, `Ctrl+B` and its menus, as in a terminal. With a Bluetooth keyboard (and
glasses, or the phone sideways) that is a full workplace: ⌨ in the terminal's bar switches to
keyboard mode, full screen without the key bar and the line to type in; ⌨ ✕ in the corner, or
leaving full screen, switches back. Over plain HTTP the browser may not keep the screen awake:
set a longer screen timeout on the phone for that.

While a device has the page open, the sidebar of the sessions here lists it under *Phones*, with
the pane or session it shows.

Pairing gives the device a token in a cookie; only paired devices see anything or type into a
pane. Before pairing, the page answers only under an address, `localhost`, or this machine's own
name (its imkr name or host name, also as `NAME.….ts.net`, `NAME.netbird.cloud` or `NAME.local`);
under any other name it says *421 Misdirected Request*, so a website whose name was pointed at this
machine cannot use up the pairing code. *Remote control for phones* in the settings (`remote = true`) keeps it running: every imkr server
looks every ten seconds and starts it when nothing answers on its address, after a reboot too, so
one that ended or was killed is back within about ten seconds. After an update it moves to the new
binary by itself within five seconds, in the same process (its process id stays): the phone only
connects again. Each start writes `serving on … (imkr VERSION, process PID)` into
`~/.local/state/imkr/remote.log`, so the log says which version serves since when; the log is
added to, and moves to `remote.log.old` past 1 MiB.

`imkr remote --background` starts it the same way by hand: detached from the terminal in a session
of its own, logging to `remote.log`, and returns once it serves. If one serves already, it says so
and starts nothing; of two started at once one serves, the other ends and says so in the log.

```toml
remote = true
remote_listen = "100.64.56.232:4657"   # optional
remote_tls_listen = "192.168.1.20"     # optional: the apps from the home Wi-Fi, see below
```

Configs from 0.21.153 and earlier call these keys `web` and `web_listen`, and the state files
`web-devices.json` and so on: the first imkr that runs renames them once, paired devices
included. A key or file that already exists under the new name wins; the old one is left alone.

**Where the page is served.** The page is plain HTTP, and its cookie is a login. So it is served
only where nobody on the way can read it: on 127.0.0.1 and on a VPN address (100.64.0.0/10, inside
WireGuard). If `remote_listen` or `--listen` names another address, the page stays on the VPN address
(for `0.0.0.0`) or on 127.0.0.1, and imkr says so in the terminal, in `remote.log` and in `imkr remote
pair`. The apps are not affected, they speak TLS. When the VPN comes up or goes, or the settings name
other addresses, `imkr remote` moves there by itself within about ten seconds, and phones and pages
connect again. For the page elsewhere:

- `tailscale serve 4657`, or a reverse proxy with HTTPS of your own, in front of that address. That
  also lets a browser install the page as an app, which it does not do without HTTPS.
- `remote_plain_page = true` serves the page unencrypted at the address you named all the same, for
  a network you trust. It stays on this machine ([settings](settings.md)).

100.64.0.0/10 is also what some internet providers give their customers (carrier-grade NAT). imkr
cannot tell the two apart: on such a line without a VPN, set `remote_listen = "127.0.0.1"`.

### For the apps: TLS with the machine's own certificate

The apps talk to `imkr remote` over TLS (1.3 only, with post-quantum key exchange) on a port of
their own: 4658 on the same address as the page, or where `remote_tls_listen` says. The page stays
on plain HTTP: a self-signed certificate in a browser only teaches people to click its warning
away, and the page has its VPN.

The certificate is made the first time `imkr remote` or `imkr remote pair` runs, self-signed,
and kept with the key in `~/.local/state/imkr/remote-tls.pem` (mode 0600); every restart uses it
again. The pairing link carries its SHA-256 fingerprint next to the page's address:

```text
http://100.64.1.2:4657/pair?code=ABCD-EFGH&tls=100.64.1.2:4658&fp=3f9a…
```

A browser opens the page and ignores the rest; the app goes to `tls=` and trusts exactly the
certificate `fp` names, and only a server that proves it holds that certificate's key (the TLS
handshake's signature is checked, not just the certificate shown). `imkr remote pair` prints the
fingerprint too (`SHA-256 3F:9A:…`), to compare by eye.

What the fingerprint protects against: anyone between the phone and the machine — on the Wi-Fi,
a router, a hijacked address — who answers in the machine's place. Without the machine's key they
can't complete the handshake, so the app stops before it sends its token or a keystroke, and says
the machine is not the one it was paired with. It does not protect a machine whose key file was
copied: then `imkr remote rotate-cert`. The QR code on your own screen is the trust: no
certificate authority, no name, no expiry is involved, and the app never takes a new certificate
by itself.

`imkr remote rotate-cert` makes a new certificate. Every app paired before then refuses the
machine (*not the machine this phone was paired with*) until it is paired again with
`imkr remote pair`; `imkr remote forget` removes the old entries. A running `imkr remote` serves the
new certificate from its next connection on.

**In the home Wi-Fi.** By default the TLS port listens where the page does: the VPN address, or
127.0.0.1. To let the app in from the LAN without a VPN, opt in:

```toml
remote_tls_listen = "192.168.1.20"     # this machine's LAN address (port 4658), or "0.0.0.0"
```

Only the apps' API (`/api/…`) and the messages of [other people's imkrs](agents.md#other-peoples-imkrs)
(`/contact/…`) are served there, never the page or its terminals, and every request still needs the
device's or contact's token. Pair while the phone is on that network, so the link names the LAN
address (with `0.0.0.0` it names the VPN address if there is one, else a private one). Let the port
in on the firewall: `sudo ufw allow in on wlan0 to any port 4658 proto tcp`.

**Phones paired before TLS** keep working: their pairing has no fingerprint, so the app speaks
plain HTTP to the page's port as before, and only to loopback or a VPN address (100.64.0.0/10,
inside WireGuard). At its next start the app asks the machine, over that same WireGuard-protected
connection and with its token, where the TLS port is and which certificate it shows
(`GET /api/tls`), connects over TLS with that certificate pinned, and keeps the new pairing once
that worked; if it doesn't (an older imkr, the port blocked), it stays as it was and tries at the
next start. No re-pairing: the fingerprint comes over the channel that already carried the token.
A new pairing link without `tls=`/`fp=` (from an older imkr) pairs the old way, VPN only.

The apps pair through the same code as the page, as JSON, and then send their token as
`Authorization: Bearer <token>` instead of a cookie. A code is good once and for five wrong tries,
whether the page or an app tries it; a code that ran out is only said to have expired.

```text
POST /api/pair   {"code": "ABCD-EFGH", "name": "Pixel"}
              →  {"token": "…", "name": "Pixel", "machine": "laptop", "version": "…"}
GET  /api/state                        Authorization: Bearer <token>
GET  /api/state/live                   (Server-Sent Events)
              →  event: state    data: the state, of each session and pane what the apps read
              →  event: change   data: the same, each session the device has unchanged by its name
POST /api/send   {"session", "pane", "text", "enter", "host"?}   Authorization: Bearer <token>
POST /api/keys   {"session", "pane", "keys": ["esc", "ctrl-c", …], "host"?}
                 both with "no_dialog": true from a conversation: refused (409) while the agent waits
                 or its input line is not in sight; an imkr older than this ignores it
POST /api/read   {"session", "pane", "lines"?, "host"?, "fit"?: {"cols", "rows"}, "styled"?, "as_shown"?}
              →  {"text": "…", "styles"?: [[[start, end, fg, bg, attrs], …], …], "cursor"?: [line, chars] | null, "screen"?: line}
GET  /api/watch?session=S&pane=N[&host=H][&lines=N][&cols=C&rows=R][&as_shown=1]   (Server-Sent Events)
              →  event: screen   data: {"drop", "keep", "tail", "lines": [[text, [run, …]], …], "cursor", "screen"?}
              →  event: problem  data: {"error": "…"}
GET  /api/conversation?session=S&pane=N[&host=H][&since=CURSOR][&before=N | &entry=N][&limit=N][&brief=1]
              →  as `imkr conversation --json` prints it
GET  /api/conversation/live?session=S&pane=N[&host=H][&since=CURSOR][&limit=N][&brief=1]   (Server-Sent Events)
              →  event: conversation  data: the same, later only what changed
              →  event: problem       data: {"error": "…"}
POST /api/release {"session", "pane", "host"?}
GET  /api/tls    →  {"host": null | "192.168.1.20", "port": 4658, "fingerprint": "3f9a…"}
POST /api/questions {"session", "host"?}
              →  {"open": [question, …], "answered": [question, …], "answers": [answer, …]}
POST /api/answer    {"session", "id", "text", "host"?}   →  {"id", "state": "answered"}
POST /api/answers   {"session", "host"?}                 →  {"answers": [{"id", "question", "text", "at"}]}
POST /api/reply     {"session", "id", "text", "host"?}   →  {"id"}
POST /api/later     {"session", "set": true | false, "host"?}   →  {"later": {"at", "by"} | null}
POST /api/notes     {"session", "pane", "host"?, "edit"?: {"op": "add", "text"}
                     | {"op": "send" | "remove", "index", "text"}}   →  {"pane", "notes": [{"text", "sent"}]}
```

With `brief=1` `/api/conversation` leaves out what a list does not show: what the tools gave back
and the changed lines of files, of a tool's input all but the first 300 bytes, of each text all but
the first 16 KiB. It gives at most 60 entries at once, and `answer` only for an agent without a
transcript, where it is all there is. `cut` counts the bytes left out of an entry;
`brief=1&entry=N` gives that one with up to 256 KiB of each text. An older imkr ignores `brief`
and sends everything.

`/api/questions` reads a keeper's [question board](agents.md#the-question-board): its open
questions, the oldest first, the last ten you answered and the keeper's last ten answers, the
latest first, each as `imkr question ls --json` and `imkr answer ls --json` list them.
`/api/answer` answers open question `id` (F*n*) word for word, the same as `imkr question
answer` on the machine, and notes the device's name with it (`answered_by`; the board shows
*answer (from Pixel): …*; one given in the terminal's dialog is noted as *terminal on laptop*). A question answered meanwhile — in the terminal's dialog, by command,
from another phone — is not overwritten: the answer is refused with 409 and the machine's words.
Once an answer is on the board, the keeper's agent is told in one message: *F3 answered (paired
device Pixel): …*, word for word, with `imkr question ls --answers` as the source to check
against; a refused answer tells it nothing.
For a session on another machine (`host`) imkr runs `imkr question ls` and `imkr question
answer --open --by DEVICE` there; an imkr there too old for `--open` refuses the answer, so
nothing is overwritten either.

`/api/answers` reads what a keeper answered the user ([its answers](agents.md#the-keepers-answers)),
the newest 200, `text` as Markdown. `/api/reply` sends the keeper `text` as a reply to answer
`id` (A*n*), the same as `imkr answer reply`; an answer that is not there is refused.

`/api/keys` types named keys as the user: those of `imkr send --key`, and `ctrl-c`, `backspace`
and `ctrl-l`, which only the user may type (an agent's `imkr send --key ctrl-c` is refused). `/api/read` gives a pane's last
`lines` lines (at most 2000, history included), or its screen without `lines`. With `fit` the
pane first takes that size for the device asking, for 12 seconds; every read renews it.
`/api/release` gives the pane back at once. While devices hold a pane it has the smallest of their
sizes, as the screen has the smallest client's; when the last one leaves or stops reading, the pane
gets the size the layout has then. An attached client sees the pane at the phone's size meanwhile.
On another machine the same goes through `imkr read --fit COLSxROWS|off --holder NAME` there; an
older imkr ignores those options and reads the pane at its own size.

With `"styled": true` the answer also says how the text looks: `styles` has one list per line of
`text`, each entry a stretch `[start, end, fg, bg, attrs]` that does not look plain. `start` and
`end` count characters (Unicode scalar values) of that line; `fg` and `bg` are `null` for the
terminal's own colour, 0–255 for a palette colour, or `0x1000000 + 0xRRGGBB` for a colour of its
own; `attrs` adds 1 bold, 2 dim, 4 italic, 8 underlined, 16 inverse. Without `styled` the answer
is `{"text"}` as before, and a machine whose imkr is too old leaves `styles` out. For another
machine's pane imkr asks `imkr read --styled` there, which prints the same as JSON.

The text joins a row that wraps with the next: a line is a line as the program wrote it. With
`"as_shown": true` it comes as the terminal shows it instead, one line per row at the pane's
width, the history too, and `cursor` says where the cursor is: its line in `text` and how many
characters of that line lie before it, blanks past the line's end counted (a shell's prompt ends
in one), or `null` while the program hides it (Claude Code draws its own). Empty rows at the end
are left out only below the cursor. `screen` is the line the terminal's screen begins at (0 when
it begins above the lines read), the history above it: a terminal shows that line at its top, even
with nothing below it. After Ctrl-L the old screen is history and the prompt the screen's top row,
so a phone puts the prompt at the top of an empty screen rather than right under the old output.
For another machine's pane it is `imkr read --as-shown` there; an imkr too old for it joins the
rows and leaves `cursor` out, one a little newer leaves `screen` out.

`/api/watch` shows a pane live, for as long as the device keeps the connection open and stays
paired. imkr reads the pane (its last `lines` lines, 200 by default, at most 2000) up to ten times
a second, on another machine once a second, and sends a `screen` event only when something
changed: drop `drop` lines from the top of what the device has, keep the next `keep`, then the
`lines` sent, then the last `tail` of what it had. The first event drops and keeps nothing and
sends every line. Each line is its text and its runs, as `styles` has them. A spinner sends its
own line, a new line at the bottom drops one at the top and sends the new one. A pane that cannot
be read (its session ended) is one `problem` event; screens follow when it can be read again.
With `cols` and `rows` the pane keeps that size for the device while it is watched, renewed
every three seconds; `/api/release` gives it back. With `as_shown=1` the lines are the rows as
the terminal shows them, and every `screen` event has `cursor` and `screen` as `/api/read` says
them, whole, also when only they changed (then with no lines); without, `cursor` is `null` and
`screen` left out. A comment line
keeps a quiet connection open every 15 seconds.

`/api/conversation` gives [what an agent and its user said](agents.md#what-an-agent-and-its-user-said)
from the agent's transcript, a part at a time: the latest entries (200, at most 500 with `limit`),
those since a `cursor`, or those before one. `/api/conversation/live` sends the same as it grows,
several changes within a quarter of a second as one event; a device that lost its connection
goes on with the last `cursor`. On another machine it is `imkr conversation --json` there, every three
seconds; an imkr too old for it is a `problem`. Both are for paired devices only, as `/api/read` is.

`/api/state/live` is how the apps keep the session list and a pane's window tabs current: one
connection, quiet while nothing changes, instead of asking for `/api/state` every five seconds
(a new TLS connection and the whole state each time). imkr looks at the state every two seconds,
once for all devices watching, and sends a `change` only when something the apps show changed:
a session came, went or was marked, an agent turned. A session the device already has as it is
now comes as its name alone, in its place in the list; the agents' last lines and the tokens
they used, which change all the time, are left out. The agents' ages (`since`) are not resent
as they count on: the app counts them on itself. A comment line every minute shows a quiet
connection is alive, as on `/api/events`. An app talking to an older imkr gets *404* there and
asks for `/api/state` every five seconds as before; older apps keep asking for `/api/state`,
which is unchanged.

`/api/state` lists every machine imkr knows under `hosts`, the ones that did not answer too:
those carry a `problem` — `offline`, `imkr there is too old or missing`, or what went wrong — and
no sessions. Each pane in a session's `all_panes` carries its `rect`, `{"x", "y", "w", "h"}`:
where it sits in its window, in cells from the window's top left (floating panes come after the
tiled ones, over them). The apps draw the window's layout small from it; an older imkr
sends none, and older apps ignore it. A device is named after itself: `/api/pair` refuses (422) a name that is this
machine's, so the device list never shows the machine twice. Devices paired before keep their
names.

### The Android app

Each release has the app as `imkr-android.apk`, with `imkr-android.apk.sha256` beside it: built
from the release's tag, signed with the project's release key, and of the same version as imkr
(0.21.156 is versionName `0.21.156`, versionCode `21156`). Download it on the phone and open it;
Android asks once to allow installing from the browser. Before that, check it on a machine:

```bash
sha256sum -c imkr-android.apk.sha256
apksigner verify --print-certs imkr-android.apk | grep 'SHA-256 digest'
```

The certificate's SHA-256 must read
`9184217a1b635d3c0eadb2439be58f93a2bee47db6b885c252962c34aeadf10e`; the release notes and the
release workflow's log print it too. Android installs a newer APK over an older one only when both
carry the same signature: a phone with an app built by hand (signed with a debug key) has to
uninstall it first, and pair again, since the pairing goes with the app.

When the paired machine runs a newer imkr than the app, the session list says so at the top
(*The machine runs imkr 0.21.157: update the app*). The app learns the version from the machine it
already talks to (`/api/state`). Tapping it updates the app from inside, without the browser: it
downloads that release's `imkr-android.apk.sha256` and `imkr-android.apk` from GitHub (only over
https, and only from github.com and its download hosts, redirects included), shows how far it is
(*Cancel* stops it), and checks the file before Android sees it:

- its SHA-256 is the one the `.sha256` names;
- it is imkr (`dev.imkr.app`), signed with the same certificate as the installed app, the version
  the machine runs, and newer than the app.

Anything else is refused with what was wrong, and the file is deleted. Then Android's installer asks;
after a yes Android replaces the app and the pairing stays. The first time, Android first sends you to
*Install unknown apps* in its settings. If you allow it there and Android's question is gone when you
are back in the app (Android 16 ends it with the back key or arrow), the app asks Android once more by
itself; not allowed, or a second no, ends it quietly. An app built by hand (debug key) refuses a
release's APK as *signed differently*, as Android itself would.

The pairing is kept encrypted with a key in the phone's Keystore, and nothing in the app deletes
it except *Unpair* (in the settings, behind the gear in the session list's bar, after a question)
or the machine refusing it. If the phone cannot read it (right after an update,
a Keystore that does not answer yet), the app says so on the pairing screen and keeps reading it
for an hour, moving on to the sessions as soon as it reads. *Details* on that screen shows why
each read failed (the exception, which key, where the key lives: StrongBox, TEE or software) and
*Copy* puts it on the clipboard for a bug report; it holds no token and no address.

Building it yourself: `android/build.sh` builds the core, runs the app's checks and leaves
`app-release-unsigned.apk` (not installable as is) and `app-debug.apk` in
`android/app/build/outputs/apk/`. `android/release.sh VERSION` makes the signed
`imkr-android.apk` when the key is in the environment (`ANDROID_KEYSTORE` as base64,
`ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`), and refuses without it.

The app shows the sessions as imkr's sidebar does: one heading per machine (⌂ this one, ⇄ the
others), a machine that is off greyed and shut with *off* beside it, one without sessions saying
so. Each level has its own mark, one symbol per session: a **session** is bold behind a terminal
symbol, a **keeper** behind a hive and a **bee** (a session another one started) behind a bee, symbol and name in the
text's colour, so that in a row a colour always tells a state; the bee is the sidebar's (`md-bee`), from the same font. Keepers come first with their open questions (a button with a speech bubble and the number), their bees under them, and each session's agents as numbered dots in the colour
of their state. Under a session hang its **windows**, as imkr numbers them: a window symbol, the
number and name in the window's colour, and how many panes it has; a tap opens its agent's pane.
Under each window, a line per **pane**: the state's glyph (a working agent's spins; a prompt for a
shell), the program and how long it has been so, then its title. Lines as in a file tree join
machine, session, window and pane, and each bee to its session, down to a bee's bee's bee; each
line, a little dimmer, has the colour of what it comes from, as in the sidebar: under a machine its
cyan, under a keeper and a bee the keeper's honey, under a window the window's colour, under a
session of its own the text's. A state colours no line; the dots and the bee show it. A keeper or a bee with
bees under it shows after its dots, as the sidebar does, a bee in the colour of the most urgent
state among them (waiting, failed, working, done, idle) and how many of them are in it: a red bee
and 1 is one waiting for you. A session's row is 40 dp high, its windows and panes 32 dp, so a
session reads as one block and more fits; a tap anywhere on a row is on that row. After an open
session of a machine the next one stands 16 dp apart, as the sidebar's empty row, the machine's
line running through, so an open keeper with its bees ends clearly before the next session; after
a shut one it stands close, and bees follow each other without one. A tap in that gap does nothing. The arrow before
a session and the questions button still take a tap within 48 dp. The gear in the bar opens the
settings: notifications, *Answers button* (the speech bubble behind every keeper's name, on or off), *Symbols* (a legend of every sign and colour of the list), *Unpair* set apart at the
bottom (it asks first), and under it the app's version and the machine it is paired with. The
arrow before a session shuts it: its windows and its bees go, the session stays. A shut row
still says what goes on under it: a shut keeper or bee keeps its own dots and its bee, a shut
machine a bee for all its sessions, and the open questions under it as the same button, whose tap
opens the row to show whose they are; a screen reader says it in words, every agent by state.
Closed and stopped sessions (◌) wait in a *Closed (n)* group
at the bottom of their machine, shut to begin with. What you open or shut stays so, also after
the app restarts. Glyphs and colours are those of the TUI's built-in theme,
on its dark background; Nerd Fonts' symbols are built in (Symbols Nerd Font Mono, MIT).

**What waits for you.** A session waits for you when its keeper asks (`?1`) or an agent in it is
blocked (the red ◆), as the list marks them; a failed or finished agent does not count. The chip
*Needs me* over the list carries how many sessions wait, on every machine the list shows, in red.
Tap it and the list shows only those, each with its machine and only the windows where something
waits (a blocked agent's; a keeper that asks shows its agent's window). A keeper stays above its
waiting bee, without windows of its own. When nothing waits it says *Nothing waits for you* and
offers to show all sessions again. Beside it, with more than one machine, chips choose the machine:
*All* (the default) or one by name, and the list shows only that machine's sessions; both work
together (*laptop* and *Needs me*: what waits on laptop), and *Needs me* then counts that machine.
Like the folds, the choices stay after the app restarts, and the chips say the list is filtered; a
machine that is no longer there means *All*. In an open pane, a red count in the bar's title (*3 >*) says how many *other*
sessions wait; one tap opens the next of them in the list's order, starting after the session on
screen and round to the top: on its blocked agent's pane, else (a keeper that asks) on its first
agent. It replaces the pane on screen, so Back still leads to the list, and from there the count
takes you to the next one again. Nothing waits elsewhere, no count. The number comes from the
same live view of the machine the window tabs use, not from extra asking. Back from a pane, the
list is where you left it.

Over an open pane sit its session's windows as tabs (number and name, the one on screen
underlined; they scroll sideways when there are many): a tap opens that window's agent, else its
first pane. When the window has more than one pane, the layout symbol in the pane's bar (beside
the phone, honey while on) unfolds its layout under the tabs, small, as the computer splits it: each pane a rectangle, the one on screen in honey, an agent's state as a dot.
Tap a rectangle to open that pane, swipe sideways over the layout or use its arrows for the next or
previous pane; *2 of 3* says where you are. The layout is folded away to begin with and stays as
you leave it from pane to pane, until the symbol folds it again or the app restarts. Switching replaces the pane on screen, so Back still
leads to the sessions. On a wide screen (sideways, a tablet) tabs and layout share one row. With a
machine whose imkr is older (no `rect`) the layout shows the panes side by side.

A pane opens at the phone's size (*Phone size*: the phone symbol in the pane's bar, filled while
on; on by default): it gets as many columns and rows as fit the screen at 12 sp, so Claude Code and
other programs draw themselves for the phone and stay readable. The text keeps 8 dp (points on the
iPhone) to the screen's left and right edges, and the columns are counted between them; a finger on
that margin still drags, marks and taps as on the text next to it. Turning the phone or opening the
keyboard gives it the new size once the screen has settled (a quarter of a second), the text there
showing meanwhile: the keyboard folding away is one new size, not one per step. Leave the
pane, or the app, and it gets its own size back; should the phone just vanish (no network, the app
killed), it does so 12 seconds after the last read. The text comes in the rows the terminal shows
at that size: a long command, or a shell prompt longer than the screen is wide, goes on in the
next row, as in a terminal, instead of running off the right edge. Where the program's cursor is
a honey block marks it: where what you type shows. A program that hides its cursor (Claude Code
draws its own) has none, and so has a machine whose imkr is too old to say. Switched off, the pane keeps its size on the
machine and its text the same readable 12 sp: a wide pane is wider than the screen, drag to move
sideways (and up into its history). Pinch to zoom where your fingers are; double-tap for the
overview — the whole width on the screen — and again for 12 sp at the left edge and the bottom
line, where the prompt is. At the bottom line the view moves sideways by itself to keep the
cursor on the screen, a shell's prompt and what is typed after it; reading further up it stays
where you put it. At the bottom line the pane's screen begins at the top, as in a terminal: after
Clear (Ctrl-L) the prompt stands at the top of an empty screen, and the old output is in the
history above it, a swipe down away; `clear` throws the history away as well. Upright and
sideways, with the key bar and the line to type below.

A shell draws its prompt anew whenever its pane changes size — the phone opening the pane, the
keyboard coming or going. Where the prompt is longer than the phone is wide, zsh leaves the part
of the old prompt that wrapped standing above the new one, so a prompt can show twice, and back at
the computer's width the two can stand in one line. That is the shell's own redraw (tmux shows the
same), not lost input: what was typed is there. A shorter prompt, or Clear (Ctrl-L), tidies it.

Swipe down over the text to read older output, up to come back. The phone holds a pane's last 200
lines with their history and scrolls through those itself; new output meanwhile does not move the
lines you are reading, and at the bottom line the view follows it as before. A full screen agent —
Claude Code with `"tui": "fullscreen"`, which keeps its transcript itself and has no history in the
pane — gets the swipe past the text as the mouse wheel over its pane, as at the computer, and
scrolls its own transcript (so it scrolls at the computer too: it is one program). Only a program
that takes the mouse gets it; never arrow keys, which could move a choice in a question. While you
read above the end, a round arrow in the bottom right corner takes you back there in one tap. An
imkr on the machine from before this says so below the text instead (`imkr scroll`, see
[commands](commands.html)).

To copy from a pane, press and hold on its text: the word under your finger is marked — a run
without blanks, so a path or a link is marked whole — with a honey handle at each end, and
the phone's menu over it offers **Copy** and **Select all**. A link that runs to the end of a
full line goes on in the next one, after its indent: Claude Code breaks a long link over lines
itself, and a long press anywhere on it marks all of it, copied as one link without the breaks.
Brackets and quotes around a link and a full stop after it are left out. Drag a handle to move its end, over
more lines too; to reach past the screen, move the text with a finger first, then drag the handle
on. Copy puts the marked text on the clipboard as the terminal shows it, each line without the
blanks at its end, wide characters and emoji once each. Select all takes all the phone holds of
the pane: its last 200 lines with their history (not a full screen agent's own transcript, which
is not in the pane). While text is marked the pane holds
still — new output shows once you are done — and a swipe past the text does not scroll the
program; a tap on the text or Back ends the marking.

A tap on a link in a pane opens a small menu at it: first the address it leads to — a program can
show other text than where its link goes, so you see the address before anything opens — then
**Open**, which hands it to the app your phone opens web pages (or mail) with, and **Copy**, which
puts the address on the clipboard. Links come from the machine: those a program marks as links
(OSC 8; Claude Code marks the links in its answers, also one it breaks over lines, and each of
its lines leads to the whole address), and web addresses written as plain text where they are
sure: `http` or `https`, with more of the line after them. An address at the very end of its line
may go on in the next line — Claude Code's input box breaks long text short of the pane's edge,
a sign-in page at it — so it is no link; press and hold to copy it. Only web and mail links open,
never one that would start something else on the phone (`intent:`, `javascript:`, `file:` …).
A tap beside a link does what it always did, a swipe over one scrolls, and a long press marks text
as before. An imkr on the machine from before this sends no links, and taps open nothing.

The line to type is one rounded field over the whole width, as in chat apps; it grows with its
text up to four lines, and longer text scrolls inside it, so the pane above keeps its room with the
keyboard open too. The round send arrow in its bottom right corner types the text and presses
Enter; a long press on it offers **Type only, without Enter**. Above it, the key bar has the keys a
phone keyboard lacks: Tab, the arrows and Enter as their keyboard symbols, Esc, Ctrl-C and
Clear by name (no symbol says them without doubt). **Clear** sends Ctrl-L: a shell clears its
screen, Claude Code and other full screen programs draw theirs anew. It types nothing else, so a
half-typed line stays where it is, and it never clears an agent's conversation (that would be
`/clear`). Ctrl-L is the user's key, like Ctrl-C: an agent's `imkr send --key ctrl-l` is
refused, and an imkr from before it says it is too old. The bar scrolls sideways where the phone
is too narrow for all its keys, and fades out at its right edge while more keys lie beyond it. A long press on a key shows its name. Keys, the field and
its two round controls are drawn slim, but each still takes a tap within 48 dp.

The keyboard symbol at the start of the field switches to typing straight into the pane: the
keyboard opens, and every key goes on at once (letters, Backspace, Enter), as in a terminal; the
live view shows what it did. The keyboard is asked for no suggestions and no corrections. Keys
that come within 30 ms go together, in their order. The same symbol switches back; the pane screen
always opens with the field. Backspace is the user's key, like Ctrl-C: `/api/keys` takes
`backspace` from the phone, an agent's `imkr send --key` does not (an imkr before this version
refuses it).

**Dictation.** When the machine has a speech-to-text service set up (`[transcribe]` in its
config, see [below](#a-whisper-service-for-dictation)), a microphone sits in the field before
the send arrow; without one there is none, and the phone keyboard's own dictation works as
before. It works like voice messages in chat apps:

- **Hold** the microphone and speak, let go: the recording goes over the paired connection to
  `imkr remote`, which hands it to the service, and the text lands in the field at the cursor, a
  space apart from the words around it, to read and correct before you send it.
- **Slide up** while holding and it locks (the open lock above the field shuts): it records on
  with the finger off. While you hold, a narrow pill over the microphone shows the way: an open
  lock with an arrow under it. The arrow climbs to the lock as you slide and the lock turns
  yellow; locked, let go or thrown away, the pill is gone. A **tap** starts it locked straight away. Locked, the microphone turns into
  a stop button — tap it to send the recording — with an ✕ beside it to throw it away.
- **Slide left** while holding and the recording is thrown away, nothing goes to the machine.

The text is never sent to the pane by itself. Above the field a line says *Listening 0:07:
release to send, left to cancel* while held (the pill says how to lock, and the line ends
before it), *Listening 0:07, locked: stop to send* while locked and *Turning speech into text…* after. A recording stops by itself at two
minutes, and what was said goes. A screen reader starts a locked recording with one activation
and stops it with the next.

The app asks for the microphone at the first press, not before; refused, it says so, and once
Android will not ask again it points to Android's settings. It records only while the button is
held or locked and the app is in front. While it records the screen stays on, so a long dictation
is not cut by the screen timeout. Should the app leave the front anyway (the power key, a call,
another app), the recording ends there and what was said goes to the machine: its text lands in the
field, never in the pane by itself. That holds for a held recording too: the phone takes the finger
away from the button as the screen goes off, and that is not a cancel — only sliding left or the ✕
throws a recording away. The field's text is kept should Android end the app in the
background meanwhile. The recording lives in memory, on the phone and on the machine, and is never written to disk; neither its sound nor its
text goes into a log (`remote.log` notes how many kB and how long). When the service is off,
slow or out of memory, the line says what the machine said (*the speech-to-text service at
127.0.0.1:8092 failed (502): …*) and the field stays as it was. At most two recordings are
turned into text at once; a third is asked to wait a moment.

A pane is drawn in Adwaita Mono (OFL-1.1), built into the app and cut to the scripts and symbols
a terminal shows: Claude Code's spinner (✢ ✶ ✻ ✽), ⏵⏵ before *bypass permissions on*, ⎿ and ❯, box
rules and corners, arrows and block elements all take one column each, so boxes close where the
terminal drew them. A phone's own monospace font has none of these, and the fonts it falls back to
are wider. Nerd Font icons are drawn one column wide, as a terminal fits them, and Powerline's
separators fill their cell, so a prompt's coloured segments join. Everything else
stands in the columns the machine's terminal gives it, too: an emoji or a CJK char in its two, an
emoji with U+FE0F (☁️, ❄️, which starship's prompts use) in the one the terminal counts, a char no
built-in font has in one, drawn smaller where it is wider. The text after them stays in its
column, as on the computer.

An open pane is live: the app watches it through `/api/watch`, so a spinner turns and text
appears as it is typed, at up to ten screens a second. It does so only while the pane is on the
screen: leave it, or the app, and the connection closes. With a machine whose imkr does not know
`/api/watch` yet the app reads the pane every two seconds instead, and at once after you type.

A keeper's open questions show as a button before its name: a speech bubble with a question mark
and how many, outlined and lightly filled in honey. (The same button on a shut row counts the
questions of the sessions under it; a tap there opens the row, to show whose they are.)
Tap the button (a target of its own, 48 dp, not the row) for the keeper's board: its open questions, your last answers and its last answers, one row
each, cut to the screen. Tap a row to read it whole in a dialog: where it comes from, when it was
asked, what it is about, the recommendation and, once given, your answer and where you gave it.
An open question has a field under it: write the answer, over several lines if you like, or
**Take the recommendation** into the field, then **Send** — it lands on the board word for word,
as typed in the terminal, noted as from this phone, and the keeper's agent is told. One answered
meanwhile (in the terminal, from another phone) is not overwritten: the dialog says so and keeps
your text. Pull down to read the board again. The board, like a pane, is kept out of screenshots
and the recent apps. With a machine whose imkr is older the board says so instead.

A long press on a session offers *Later at the computer*: the session gets a small clock in the
list, and `◷` in the sidebar and `imkr ls` at the computer, noted as marked from this phone
([Later at the computer](sessions.md#later-at-the-computer)). The same long press offers *Not
later any more*. `/api/later` sets or clears it; on another machine the mark goes there over ssh.

**The conversation instead of the terminal.** Where an agent runs in the pane, a ring with two
speech bubbles stands at the end of the windows' row. A tap shows what the agent and its user said
in the terminal's place, another tap the terminal again, which is what a pane opens with until you
choose otherwise; the choice is kept for each pane, on the phone only, and goes with the pairing.
It is read from the agent's transcript
([what an agent and its user said](agents.md#what-an-agent-and-its-user-said)), so it is the same
whatever size the pane has:

- what you told the agent has an edge in honey and says *You*; what another agent told it says
  *Message from* and what that agent calls itself, and a background job's end says so; the agent's words come as they are meant, with headings, lists and code.
  Of a very long message the first 200 lines stand there, and **Show all of it** opens the rest;
- what it did in between is one line, *12 steps · 3 files +84 −12 · 1 failed*. A tap unfolds the
  steps, a tap on a step shows all of it: the command, its result, the changed lines;
- what it waits for stands at the bottom in a red frame: the command it wants to run, its plan, or
  its question with the options. **Answer in the terminal** leads there; there are no buttons for
  yes and no here. When a command was too long to be told whole, the frame says how much is missing.
  Where imkr cannot prove on the agent's screen which of its questions waits, the frame says only
  that the agent waits for you, and the terminal shows what it asks. Scrolled up, a line above the
  keys says what waits, and a tap leads to it;
- a tap on a link shows the address first, then **Open** or **Copy**: an agent's words can say
  anything about where a link leads. In a plan the address stands behind the link.

New rows come as they are written, and the view stays at the end; scrolled up it keeps its place,
gets what was said before as you go, and the arrow leads back to the end. A look at the terminal
changes neither the place nor what you unfolded. The field and the keys below type into the pane as
ever, except while the agent waits for an answer or the conversation is not up to date: its dialog
shows in the terminal only, and a key must not answer what you do not see. Two seconds after the agent
is back at its input line they work again, also where no hook tells that the question is over, as after
`Esc`. The machine holds to
that too: should a dialog come up just as you type in the conversation, it types nothing and the app
says so. The same where it does not see the agent's input line: a pane of a few rows can hide a
dialog, and of agents other than Claude Code and Codex (pi, aider, opencode, Gemini) imkr knows neither
the line nor the dialogs. The terminal types there. This check
needs the new imkr on the machine the phone is paired with: an older one ignores it, so update the
machines before the app. An older one behind it types nothing and the app says that it is too old. While the conversation shows, the terminal is not read and has
its own size back, so there is no *Phone size* then. An agent without a transcript shows the last
words on its screen, and the view says so; a machine whose imkr is too old to tell a conversation
says that and offers the terminal. Like the terminal it is kept out of screenshots and the recent
apps.

A pane's bar has a notepad, a pen over lines, with the number of notes waiting on it: the same
notes `Ctrl+B t` keeps at the computer ([Notepad](screen.md#notepad)). It lists them, those
handed over struck through; write a note and **Add** it, **Hand to the agent** types it in once
the agent is idle, never into a question, as Enter on a picked note does at the computer. **Copy**
puts it on the phone's clipboard, **Remove** takes it away. A note is named by its place and its
text: when the notepad changed at the computer meanwhile, the machine refuses, and the app shows
the notepad as it is now. `/api/notes` reads and edits it.

**Written, not sent.** What you wrote or dictated for a pane and did not send stays with that pane:
leave it, open others, close the app, and it is in the field again when you come back. It is kept on
the phone only, and goes when it was sent, when you delete it, or with the pairing.

**What a keeper answered you.** Every keeper's row has a small speech bubble with lines of text right
behind its name (*Answers button* in the settings hides it), and the ⋮ menu of its panes says *Answers*: there is what the keeper answered you, the newest
first, each with your question and without the bees' messages in between
([how it is kept](agents.md#the-keepers-answers)). A tap opens one whole: headings, lists and code
as they are meant, a table as one card per row, since columns side by side do not fit a phone. The
field under it replies to exactly that answer, and the keeper reads which one you mean; what it
says to that comes as a new entry (pull down to read again). The questions the keeper asks *you*
stay on their own board, behind the button before its name.

**Starting and closing, without the computer.** The **+** in the session list's bar opens *New
session*: pick the machine (the paired one or one behind it), the folder (browsed from the home,
*Up* goes on past it to `/`), the agent — the one `imkr spawn` starts, the machine's
`default_agent` — or a shell, and optionally a name (the folder's, made free, when left empty)
and a first message for the agent. *Start* waits until the agent is ready, types the message in
once it is (never into a question it asks first), and the app lands in the new pane. The folder
travels as a path, never as shell text: one with shell characters (`$`, `;`, a backtick …) is
refused before anything starts or goes over ssh; nothing typed on the phone becomes a command line.

While the machine starts it, a loading screen says which session, where and for how long already:
an agent can take a minute or two. *Continue in the background* (or Back) leads to the list, where
the session stands on top as starting, then as ready or asking something first — a tap opens it —
or with the reason why it did not start. With notifications on, one says so too.

The same long press on a session that marks it for later offers *Close session…*: it asks by the
session's name and names the agents that end with it, then closes the session hard, as `imkr
kill-server` does; the session list shows it gone at once (a closed session stays revivable at the
computer, `imkr revive`).

A pane's bar has a menu (⋮): *New pane beside*, *New pane below* — a shell in the pane's folder,
split off the pane on screen — and *New window*, each opened at once; *Close pane…* and *Close
window…* ask first and name what ends there. The session's last pane or last window is offered as
closing the session instead. After a close the app shows the pane left in that window, else
another, else the session list. At the computer the same is `imkr start`, `imkr split` and `imkr
close` ([Commands](commands.md)); the apps reach them through `/api/dirs`, `/api/start`,
`/api/split` and `/api/close` of `imkr remote`, on another machine over ssh. A change on a machine
behind is read back from it at once, so the lists show it without waiting for the next look
around.

A machine whose imkr is older than these says *The imkr on the machine is too old for this: update
it there*, and nothing changes; so does a machine behind it whose imkr is older.

A pane shows its colours: what the program set (16 colours, 256 colours, colours of its own) and
bold, dim, italic, underlined and inverse text. The 16 colours are the app's theme's; text in a
colour too dark for the app's background is lifted until it reads (a contrast of 3:1), unless the
program gave it a background of its own. A machine whose imkr is older shows the pane plain.

### Notifications in the app

The app tells you when an agent waits for you, fails, runs out of its account or (if you like)
is done — also while it is closed. Nothing else to install or set up: the app keeps a
connection to the paired machine, the same TLS connection through your VPN it uses for
everything else, and the machine sends each event down it the moment it happens.

1. In the imkr app, tap the gear in the session list's bar (a long press on any symbol in a bar
   shows its name), then **Notifications** (it says *On* or *Off*), and turn on **Notify me**. Android
   asks whether imkr may notify. Pick the kinds you want: waiting, a keeper's question, failed,
   account and — off to begin with — done. Each kind is a notification channel of its own in Android's settings, too.
2. Let it run in the background: the settings show **Allow in the background** while Android
   still limits imkr's battery use. It opens Android's list; choose imkr, then *Don't optimize*
   (or *Unrestricted*). Phone makers add a setting of their own:
   - **Xiaomi** (HyperOS, MIUI): Settings → Apps → imkr → **Autostart** on, and its battery
     saver → *No restrictions*. Without Autostart it does not start again after a reboot.
   - **Samsung**: Settings → Battery → Background usage limits → **Never sleeping apps** → add
     imkr.
3. On the machine, `imkr push test` sends a test to every phone that takes notifications.

While it runs, a quiet notification says *Connected to …* (or *Reconnecting to …* and why).
Android 14 and later lets you swipe it away; the connection stays. It starts again after the
phone restarts and after an app update; turning notifications off ends it. A tap on a
notification opens the agent's pane. A keeper's question arrives as *Keeper imkr asks: …* with
the question whole when you expand it; a tap opens it in its dialog, ready to answer. The machine
sends only the question's number: the app reads the text over its own connection.

How it holds up: the app reconnects by itself — at once when a network comes (Wi-Fi to mobile,
the VPN back), else after a wait that doubles from a second up to five minutes. Inside the VPN a
change of network usually does not even break the connection. The machine says it is there
every minute; after two and a half minutes of silence the app counts the connection as gone.
Events the phone missed while away — the machine restarted, the phone was in a tunnel — come
when it is back, each once, up to a day old.

**The other machines too.** Pair the app with one machine; agents on the machines it reaches
over ssh (`hosts`, the ones in its session list) notify you through it, with their machine's name,
and a tap opens the pane there. The paired machine asks the others for their sessions every few
seconds anyway; their events come along on that same answer — no connection of their own, no
pairing per machine. A machine that is away holds up nothing; what its agents had meanwhile
comes once it answers again, each event once, up to a day old. Each machine decides its events
itself, as for a phone of its own: nothing while you type in that session there. A machine with
an imkr from before this is listed as before and sends nothing; update it there.

**With ntfy too.** If a [UnifiedPush](https://unifiedpush.org) distributor such as
[ntfy](https://ntfy.sh) is on the phone, the app also registers with it, and the machine posts
each event there as well (encrypted, below). Every event has a number, so one that arrives both
ways is shown once. A distributor helps where a phone maker ends background connections however
they are set up.

The machine keeps each device's address with its pairing; `imkr remote forget` stops the
notifications with the pairing, and turning them off in the app or unpairing there makes the
machine drop the address and keys at once. The rules of
[Push to the phone](#push-to-the-phone) apply: nothing while you type in that session, the same
pane at most every two minutes. The `[push]` settings are not needed for the app; what it
chose counts, not `on`.

What goes to the phone is who and where — `{"v": 1, "kind": "blocked", "machine": …,
"session": …, "pane": …, "window": …, "agent": "claude", "text": "needs you", "id": …}` — and
nothing of the pane. An event of another machine also has `"host"`, the name the paired machine
reaches it by, where a tap opens the pane. When a keeper puts a question on its board (`imkr question add`), a device
that asked for the kind `question` gets `"kind": "question"`, `"agent": "keeper"`, `"text":
"asks F3"` and `"question": 3`: the number, not the question; the app reads the text over its own
connection with `/api/questions`. On the live connection it is that, over the pinned TLS. To a distributor it
goes encrypted for that phone as Web Push does it (RFC 8291, `aes128gcm`): the app's
connector makes a key pair and a secret when it registers, and only the phone can read the
message. The push server in between (ntfy.sh, if you use it) sees that something came and how
big it is, not what it says. Messages for waiting and failed agents go as urgent, the others as
normal; a phone that is off gets them for a day.

The address the phone gets is a secret too (whoever has it can wake your phone): imkr never
logs more than its host, and keeps it and the keys in the private `remote-devices.json`. It
takes only HTTPS addresses — plain HTTP only to the machine itself or inside a VPN
(100.64.0.0/10, Tailscale's range), for your own ntfy, the same rule as for [`[push]`](#push-to-the-phone). The apps' API for it: `POST /api/push`
with `{"endpoint": "https://…", "p256dh": …, "auth": …, "on": [kinds]}`, or
`{"endpoint": null}` to stop.

The live connection is Server-Sent Events: `GET /api/events?on=blocked,failed` with the
device's token, on the apps' TLS port (or the page's port inside a VPN, for a pairing from before
TLS). It begins with `event: ready` and the number the phone is at, then sends `event: notice`
with the JSON above, and a comment line every minute. Coming back, the phone sends
`Last-Event-ID` and gets what came after. A device has one connection: a newer one ends the
older, and `imkr remote forget` ends it within a second. The servers of the sessions hand their
events to `imkr remote` in `live-events.jsonl` (0600) in the state directory: the last 64, the
same JSON as above with the time, nothing of a screen.

Between machines: with a phone paired, the machine sets `IMKR_EVENTS_AFTER` on its `imkr ls
--json` to another machine, the number of the last event it took from it (`imkr gate` lets the
variable through). The machine asked spools its events while that happens (for a day after the
last ask) and lists the newer ones on its first session; `events_at`, the number of its newest,
tells the asking machine that it may ask. How far it got with each machine is kept in
`live-taken.json` (0600), under the spool's lock, so several sessions asking the same machine and
a restart give each event once. A machine met for the first time gives nothing older than the
meeting.

### The Apple app (iPhone, a beginning)

`apple/` holds a first iPhone app (SwiftUI, iOS 17 and later) on the same Rust core as the
Android app (`mobile/core`, through UniFFI): it pairs, lists the sessions with everything the
Android list does, and shows a pane live.
It is not released yet and runs in the iOS simulator only; there is no signed build for a phone.
It looks like the Android app: the same dark theme in imkr's colours, the same glyphs (the
Android app's bundled fonts, Adwaita Mono and the Nerd Font symbols, with their licences in
`apple/App/Fonts`), the same tree and spacing, with iOS's own bars, buttons and menus where
Android uses Material's.

- **Pairing**: paste the link `imkr remote pair` prints, or scan its QR code with the app's own
  camera button (iOS opens a scanned `http://` link in Safari, never in an app, so the camera
  app cannot hand it over as it does on Android). The app shows the machine's address and the
  certificate's SHA-256 as `imkr remote pair` prints them, and pairs after a tap on *Pair*. The
  pairing is kept in the Keychain for this device only: not in a backup, not on another device.
  *Unpair from MACHINE* in the settings deletes it after asking; the machine keeps its entry
  until `imkr remote forget NAME` there, and the question names that command. When the machine
  no longer knows the device, the app goes back to the pairing screen and says so.
- **Sessions**: the tree the Android app draws: each machine (⌂ the paired one, ⇄ one it
  reaches, *off* when it does not answer, *no sessions*), its keepers with their bees indented
  under them on lines in the colour of what they come from, windows and panes under each
  session, every agent's state as the TUI's glyph and colour (a spinner while it works), and a
  *Closed (n)* group, shut until opened. A shut group shows what it hides: its agents by state
  and its questions. What is open or shut is kept across launches. Live over the machine's state
  stream, with the connection's problem above the last known list while it is away; a pull
  asks again at once.
- **Filters**: *Needs me* shows only the sessions that wait for you (a blocked agent or a
  keeper's open questions) with their number in red, and the sessions above them; with nothing
  waiting it says so and offers all sessions again. With more than one machine, *All* and a
  chip per machine. Both are kept across launches.
- **Per session**: a long press opens a menu with *Later at the computer* (or *Not later any
  more*) and *Close session…*, which asks first and names the agents that end with it. The
  `?N` chip opens the session's questions: open ones, your answers and the keeper's, each
  answered in a sheet (*Take the recommendation* fills it in).
- **New session** (the + in the bar): machine, agent or shell, a name, the agent's first
  message, and the folder, browsed on the machine; the started session's pane opens. Until then a
  loading screen says which session starts, where and for how long. *Continue in the background*,
  or going back, leaves it to the machine: the list then shows it over the sessions, starting,
  ready, asking or why it did not start, and a notification says so if those are on. iOS stops an
  app some seconds after it was left; a start whose answer got lost that way says so, and the
  list shows whether the session is there.
- **Answers**: the speech bubble behind every keeper's name (the settings' *Answers button*
  hides it), and *Answers* in its panes' menu, open
  what the keeper answered you, as on Android: the list, the newest first; a tapped answer whole
  and formatted, its tables as cards, with a field to reply to exactly that one.
- **Settings** (the gear): *Notifications* (see
  [Notifications on the iPhone](#notifications-on-the-iphone)), the *Answers button*, the symbols legend, *Unpair*, and
  the app's version with the device name the machine knows. When the machine runs a newer imkr than the app, the list says so and
  links to that release.
- **A pane** does what the Android app's does:
  - its screen live, with its colours, in the terminal's columns (wide chars and emoji
    included). *Phone size* in the bar gives the pane the phone's columns and rows while it is
    shown (on by default, kept across launches); off, it is read at its own size, moved
    sideways, pinched down to the whole width, and a double tap switches between the whole
    width and the readable size.
  - Above it the session's windows as tabs and, with *Panes of the window* on, the window's
    layout: a tap on a pane goes there, arrows and a swipe go to the window's next pane.
    *Windows and panes* splits the pane (beside, below, a new window) and closes the pane, its
    window or, with its last window, the session, after asking.
  - The bar counts the other sessions that wait for you; a tap goes to the next one.
  - A swipe up and down scrolls the program as a mouse wheel does (Claude Code's history, a
    pager); *To the end* comes back.
  - A long press marks a word, a path or a link, a link Claude Code broke over lines whole;
    handles move the ends, iOS's menu copies the marked text or marks all; while text is
    marked the pane holds still.
  - A tap on a link (an OSC 8 link or a plain address; only `http`, `https` and `mailto`)
    shows where it leads, with *Open* and *Copy*.
  - The input line with Send (held: *Type only, without Enter*) and the key bar (Esc, Tab,
    arrows, Enter, Ctrl-C, Clear); the keyboard symbol beside it types straight into the pane,
    key by key. A machine too old to watch a pane is read every few seconds and at once after
    typing.
  - The conversation in the terminal's place, by the ring at the end of the windows' row, as on
    Android: what was said, the steps in one line, what the agent waits for.
  - The notepad in the bar, with the number of notes waiting on it: the notes `Ctrl+B t` keeps
    at the computer, in a sheet; *Add*, *Hand to the agent* (typed in once the agent is idle),
    *Copy* and *Remove*, as on Android.
  - **Dictation** as on Android, on the same path: the app records the microphone itself
    (16 kHz mono, in memory) and sends it over the pairing to `imkr remote`, which hands it to
    the machine's own speech-to-text service. Neither Apple's speech recognition nor Apple's
    servers are involved, so the app asks only for the microphone, at the first press. Hold,
    slide up to lock, tap to lock, slide left to cancel, stop and ✕ when locked, the same words
    above the field. iOS asks once: refused, the line points to the Settings app, where the
    microphone is allowed for imkr under Apps. While it records the phone does not lock by itself;
    leaving the app ends the recording and its text lands in the field, never in the pane by
    itself. The field's text is kept on the phone (in the app's caches, not in backups) until it is
    sent or emptied, or the phone is unpaired, should iOS end the app in the background. In iOS 17 the
    text goes at the end of the field, from iOS 18 at the cursor.
- Leaving the app covers it, so the app switcher's picture shows no pane and no pairing code.
- **Notifications** as on Android while the app is open: see the next section.

Building and checking it needs a Mac with Xcode: `apple/build.sh` builds the core for the
simulator and its Swift bindings, generates the Xcode project with XcodeGen (`apple/project.yml`;
the project is not committed), and runs `swift-format lint`, the build (Swift 6, strict
concurrency, warnings as errors), the unit tests and the UI tests in a simulator of its own
(*imkr iPhone 18 Pro*, shut down at the end). The UI tests pair with a private imkr world on the
Mac (`apple/testworld.py`: its own HOME and socket, `imkr remote` on loopback), type into one
of its panes, switch windows and panes, switch *Phone size*, mark, copy and tap links, hand a
note to a pane whose agent is idle, read a fake agent's conversation, reply to a keeper's answer, and dictate through a fake microphone (`IMKR_FAKE_MICROPHONE`,
debug builds only) to the world's fake speech-to-text service. The snapshot tests (`apple/Tests/SnapshotTests.swift`) draw each screen from the
Android app's fake data into `apple/build/snapshots`, under the names of Android's screenshots,
to lay beside them. The glyphs, colours, spinner, bee counts and some tree drawings both apps
must agree on are in one file, `mobile/look/look.txt`, which both apps' tests read. With
`xcode-select` pointing at the Command Line Tools the script takes Xcode from
`/Applications/Xcode.app`.

### Notifications on the iPhone

**While the app is open** the iPhone app notifies you as the Android app does: an agent waits for
you, fails, runs out of its account or (if you like) is done, or a keeper asks you something —
from every machine the paired one reaches, with the machine's name, as a banner even while you
are in the app. A tap opens the agent's pane; a keeper's question opens ready to answer. In the
settings, **Notifications** (it says *On* or *Off*) has **Notify me** and a switch per kind,
*done* off to begin with; turning it on asks whether imkr may notify. It uses the same live
connection to the paired machine as Android, and comes back with what it missed, each event
once.

**Not while it is closed.** iOS stops an app a few seconds after you leave it, and lets nothing
keep a connection open in the background. Android's app runs on in the background; on the iPhone
only a push through Apple's service (APNs) could wake the app, and that needs a paid Apple
developer account, which imkr's iPhone app does not have yet. So the app notifies you only while
it is open and for the few seconds after you leave it.

**While it is closed: ntfy.** imkr's machines can already push to the [ntfy](https://ntfy.sh)
app for iPhone (from the App Store), without the imkr app:

1. In the ntfy app, subscribe to a topic only you know (a long random name: whoever knows it
   reads along).
2. In every machine's `config.toml` (`imkr hosts sync` takes it along):

   ```toml
   [push]
   ntfy = "https://ntfy.sh/a-topic-only-you-know"
   ```

3. `imkr push test` on the machine sends a test.

What it shows: a notification in the **ntfy app**, not in imkr's. It names machine, session and
agent (`workstation · php: claude needs you`), what the agent works on and, for a question or an
error, the bottom of its screen; the kinds are the ones `[push] on` names (see
[Push to the phone](#push-to-the-phone)). A tap opens the address in `link` (or `imkr remote`'s
page, where it is served in the VPN) in the browser, not the pane in the imkr app.

**Where it goes:** with `https://ntfy.sh/…` the whole text — names, what the agent works on, the
bottom of its screen — goes through ntfy.sh, readable to its operator. With an ntfy server of
your own (`ntfy = "https://ntfy.example.org/topic"`, its `upstream-base-url` set to
`https://ntfy.sh` so that iPhones are woken at once) the text stays on your server: ntfy.sh then
gets only a message number, and the ntfy app fetches the text from your server
([ntfy's docs](https://docs.ntfy.sh/config/#ios-instant-notifications)). Your server has to be
reachable from the phone, inside your VPN is enough.

### The same page in AI Brain

AI Brain can show this page for a machine without `imkr remote` running there: ai-brain-harness
asks imkr for it and carries what the page asks for over its own connection, so no address,
pairing or VPN is needed. Inside a frame the page sends its requests to the page around it
instead of this server. The harness uses three commands:

```bash
imkr remote page            # the page, as imkr remote serves it
imkr remote state           # what it shows: the sessions here and on the other machines (JSON)
imkr remote send            # type into a pane: {"session", "pane", "text", "enter", "host"} on stdin
```

Terminals go through `imkr tap` (see [Agents](agents.md)).

## Push to the phone

The page shows what waits only while it is open. To hear of it with the phone in your pocket,
each machine's imkr can push through [ntfy](https://ntfy.sh) (its app on Android or iPhone,
subscribed to a topic only you know) and/or to a webhook of your own:

```toml
[push]
ntfy = "https://ntfy.sh/a-topic-only-you-know"   # or your own ntfy server
webhook = "https://example.org/imkr"             # gets each event as JSON
on = ["blocked", "failed", "account"]            # the default; "done" too if you like
quiet = 60     # nothing while you typed in that session in the last 60 seconds
link = "http://100.64.56.232:4657"               # what a tap opens; else imkr remote's address
```

Both addresses have to begin with `https://` or `http://`. Plain `http://` works only to the machine itself (`localhost`,
`127.0.0.1`) or into your VPN (100.64.0.0/10), by its address: anywhere else, your home network
included, everyone on the way could read what your agents ask. An older config with such an address
stays as it is, but nothing is sent there; `imkr settings check` names the line, and so does a
running session.

A push names machine, session and agent (`workstation · php: claude needs you`), what the
agent works on and, for a question or an error, the bottom of its screen. Each machine pushes
for its own agents, so the setting belongs in every machine's config (`imkr hosts sync` takes it
along). The same pane pushes the same thing at most every two minutes. `imkr push test` sends
a test and says whether it went out. The imkr app can take these notifications itself, see
[Notifications in the app](#notifications-in-the-app).

With the AI Brain harness connected, the same events also go into AI Brain's shared inbox, where
they stay until ticked off — see [AI Brain](ai-brain.md#events-in-the-shared-inbox). A push
passes, a line in the inbox waits.

## A Whisper service for dictation

imkr has no speech model of its own. The app's microphone works once the machine it is paired
with names a speech-to-text service in `config.toml`; `imkr remote` reads it with each
recording, so a change needs no restart:

```toml
[transcribe]
url = "http://127.0.0.1:8000/v1/audio/transcriptions"   # without it: no microphone in the app
api = "openai"           # the form: "openai" (default) or "whisper-service"
model = "Systran/faster-whisper-large-v3"   # for "openai"; default "whisper-1"
language = "de"          # what you speak; without it (or "auto") the service finds out
prompt = "Keeper, Pane, rebase, commit, push"   # words to expect, as you write them ("openai" only)
api_key_file = "~/.config/imkr/transcribe.key"      # an API key, sent as Authorization: Bearer
```

Two forms are spoken. `openai` is `POST` with the fields `file`, `model`, `language` and
`prompt`, as OpenAI's `/v1/audio/transcriptions` takes them, and with it speaches, whisper.cpp's
server and LocalAI. `whisper-service` sends `audio` and `language`, the form of a small FastAPI
Whisper service (`POST /transcribe`). Both answer `{"text": "…"}`. `prompt` helps Whisper with
words of your trade: without it a spoken *Keeper* may come back as *Kiefer*, *Pane* as *pain*.
The key lives in a file of its own, so `config.toml` can be shared without it; `[transcribe]`
stays on its machine with `imkr settings sync`. imkr calls the service with curl, like every other
address it calls: `https://` uses the system's certificates, and the key and address go to curl
in its config, never on its command line.

A service on the machine itself (`127.0.0.1`) is the simplest: the recording travels over the
paired connection, TLS or the VPN, and no further. One elsewhere is fine with `https://`; plain
`http://` works only to this machine or an address in your VPN (100.64.0.0/10), not to a name or
your home network, where anyone on the way could hear the recording and read the key.

**Linux with an NVIDIA GPU, in Docker:** [speaches](https://speaches.ai/installation/)
(formerly faster-whisper-server) with CUDA, on port 8000:

```bash
docker run \
  --rm \
  --detach \
  --publish 8000:8000 \
  --name speaches \
  --volume hf-hub-cache:/home/ubuntu/.cache/huggingface/hub \
  --gpus=all \
  ghcr.io/speaches-ai/speaches:latest-cuda
```

Fetch a model once ([model discovery](https://speaches.ai/usage/model-discovery/)), then name it
as `model`:

```bash
curl "http://localhost:8000/v1/models/Systran/faster-whisper-large-v3" -X POST
```

`url = "http://127.0.0.1:8000/v1/audio/transcriptions"`, `api = "openai"`.

**Linux with an NVIDIA GPU, without Docker:** [whisper.cpp](https://github.com/ggml-org/whisper.cpp)'s
server, built with CUDA (install CUDA from NVIDIA first):

```bash
git clone https://github.com/ggml-org/whisper.cpp
cd whisper.cpp
cmake -B build -DGGML_CUDA=1
cmake --build build -j --config Release
sh ./models/download-ggml-model.sh base   # multilingual; or a larger one of the list, e.g. large-v3-turbo
./build/bin/whisper-server -m models/ggml-base.bin --host 127.0.0.1 --port 8080 -l de
```

Its [server](https://github.com/ggml-org/whisper.cpp/blob/master/examples/server/README.md)
listens at `/inference` and takes `file`, `prompt` and `response_format`: `url =
"http://127.0.0.1:8080/inference"`, `api = "openai"`. The language is the server's `-l` (`auto` to
detect it).

**macOS:** whisper.cpp's server natively. On Apple Silicon it runs fully on the GPU through
Metal; Docker on a Mac has no GPU, so a container there would run on the CPU only:

```bash
git clone https://github.com/ggml-org/whisper.cpp
cd whisper.cpp
cmake -B build
cmake --build build -j --config Release
sh ./models/download-ggml-model.sh base   # multilingual; or a larger one of the list, e.g. large-v3-turbo
./build/bin/whisper-server -m models/ggml-base.bin --host 127.0.0.1 --port 8080 -l de
```

and the same `[transcribe]` as above. A GPU that other programs share (a TTS, a second model)
may run out of memory: the service then answers with an error (often 500 or 502), and the app
shows it.

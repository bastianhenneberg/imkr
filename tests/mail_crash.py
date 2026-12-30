#!/usr/bin/env python3
"""End to end: a message imkr accepted survives a server that is killed.
Run after cargo build; stdlib only:

    python3 tests/mail_crash.py [path/to/imkr [case…]]

Each case has a session of its own with a fake Claude Code in it, gets its
messages, loses its server to `kill -9` and is brought back with
`imkr revive`. Counted is how often the agent saw each message, before and
after, and what `imkr mail` says of it:

    held     waiting for the agent's own hook while it works
    handed   fetched by its hook, the agent killed before it did anything more
    typed    typed into its input line, the Enter not taken yet
    done     taken and worked off before the crash: must not come again
    update   held through an `imkr update`, then a crash, then another one:
             once, not once per restart
    closed   the pane, then the session, closed on purpose with mail waiting:
             its sender is told, and the session brought back gets its mail
    starting crashed, then `imkr update` while the agent still starts again
    moved    fetched by its hook, then its window moved to another session
    folded   no crash: the first message to a fresh agent, shown as "[Pasted
             text]", loses its Enter (#2055): said overdue (needs a debug
             build, which lets a test shorten the ten minutes)

Exit status 1 when any case failed. The world is that of
tests/keeper_report.py: HOME, XDG_* and the runtime directory in a
temporary folder, no IMKR_SOCKET, notifications off, notify-send a shim,
both buses pointed at sockets that do not exist. Servers are killed by a
pid that was checked to belong to this world.
"""
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from keeper_report import FAKE as BASE  # noqa: E402

MACHINE = 'testhost'
results = []


def patched(text, old, new):
    assert text.count(old) == 1, f'{text.count(old)} times in the fake: {old!r}'
    return text.replace(old, new)


# The fake Claude Code, which here also comes back with `--resume`, keeps
# what it saw across its own restarts, works until it is told to finish,
# and can be deaf to Enter.
FAKE = BASE
FAKE = patched(FAKE, "name = sys.argv[1]\n",
               "name = sys.argv[-1].removeprefix('session-')\n"
               "resumed = '--resume' in sys.argv\n")
FAKE = patched(FAKE, "def save():\n",
               "def saw(how, text):\n"
               "    with open(root/'saw.jsonl', 'a') as f:\n"
               "        f.write(json.dumps({'pid': os.getpid(), 'how': how, 'text': text}) + '\\n')\n"
               "def save():\n")
FAKE = patched(FAKE, "    accepted.append(text)\n", "    accepted.append(text); saw('prompt', text)\n")
FAKE = patched(FAKE, "        hooked.append(got.get('hookSpecificOutput', {}).get('additionalContext', ''))\n",
               "        hooked.append(got.get('hookSpecificOutput', {}).get('additionalContext', ''))\n"
               "        saw('hook', hooked[-1])\n")
FAKE = patched(FAKE, "        hooked.append(got.get('reason', ''))\n",
               "        hooked.append(got.get('reason', '')); saw('hook', hooked[-1])\n")
FAKE = patched(FAKE, "    working_until = time.monotonic() + 3\n",
               "    working_until = time.monotonic() + (900 if 'LONG' in whole + text else 3)\n")
FAKE = patched(FAKE, "        if what == 'flicker':\n",
               "        if what == 'finish':\n            finish()\n"
               "        if what == 'flicker':\n")
FAKE = patched(FAKE, "            if ch == '\\r':\n",
               "            if ch == '\\r' and 'STUCK' in buf and not resumed:\n"
               "                saw('deaf', buf)\n"
               "            elif ch == '\\r':\n")
# Its input line wraps inside the box, as Claude Code's does.
FAKE = patched(FAKE, "    out += f'\\x1b[{h-4};1H\\x1b[38;5;244m{rule}\\x1b[39m'\n"
               "    out += f'\\x1b[{h-3};1H❯\u00a0{shown}'\n",
               "    room = w - 3\n"
               "    rows = [buf[i:i + room] for i in range(0, len(buf), room)] or [shown]\n"
               "    if 'FOLD' in buf: rows = ['[Pasted text #1 +9 lines]']\n"
               "    out += f'\\x1b[{h-3-len(rows)};1H\\x1b[38;5;244m{rule}\\x1b[39m'\n"
               "    for i, row in enumerate(rows):\n"
               "        out += f'\\x1b[{h-2-len(rows)+i};1H\\x1b[K' + ('  ' if i else '❯\u00a0') + row\n")
# At work from before it says what it saw until its hook at the end has come
# back: in between nothing was working, and a test looked just then.
FAKE = patched(FAKE, "def submit(text):\n", "def submit(text):\n    global busy; busy = True; save()\n")
FAKE = patched(FAKE, "    global working_until, working_on, jobs\n",
               "    global working_until, working_on, jobs, busy\n    busy = False\n")
FAKE = patched(FAKE, "'working': working_until is not None}", "'working': busy or working_until is not None, 'in_turn': working_until is not None}")
FAKE = patched(FAKE, "def finish():\n    global working_until\n",
               "def finish():\n    global busy\n    busy = True; end_turn(); busy = False; save()\n"
               "def end_turn():\n    global working_until\n")
# Slow to start, it drops what was typed before it reads.
FAKE = patched(FAKE, "tty.setraw(0)\n",
               "busy = False\n"
               "if (root.parent / 'slow').exists():\n"
               "    print('starting', flush=True); time.sleep(8)\n"
               "tty.setraw(0)\n")
FAKE = patched(FAKE, "draw(); save()\nwhile True:\n",
               "draw(); save(); saw('start', ' '.join(sys.argv[1:]))\n"
               "hook('idle', 'SessionStart')\nwhile True:\n")


def check(label, ok, detail=''):
    results.append((label, ok))
    print(('PASS ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'), flush=True)


class World:
    """A machine of its own for the test: `with World(binary, fake) as world`.
    Its sessions' servers are ended at the end, through their own sockets."""

    def __init__(self, binary, fake):
        self.binary, self.fake_text, self.sessions = binary, fake, []

    def __enter__(self):
        self.folder = tempfile.TemporaryDirectory(prefix='imkr-mc-')
        folder = self.folder.name
        self.root = root = Path(folder)
        self.fake = fake = root / 'bin' / 'claude'
        fake.parent.mkdir()
        fake.write_text(self.fake_text)
        fake.chmod(0o755)
        config = root / 'config.toml'
        config.write_text(f'notifications = "off"\nname = "{MACHINE}"\n'
                          '[sidebar]\nenabled = false\n')
        self.notify_log = notify_log = root / 'intercepted-notifications.log'
        notify = root / 'bin' / 'notify-send'
        notify.write_text('#!/bin/sh\nprintf "%s\\n" intercepted >> "$KEEPER_TEST_NOTIFY_LOG"\n')
        notify.chmod(0o755)
        self.runtime = runtime = root / 'run'
        runtime.mkdir(mode=0o700)
        no_session_bus, no_system_bus = root / 'no-session-bus', root / 'no-system-bus'
        self.env = env = {k: v for k, v in os.environ.items()
                          if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
                          and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
        env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
                   XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
                   IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
                   KEEPER_TEST_ROOT=folder, KEEPER_TEST_IMKR=self.binary,
                   KEEPER_TEST_NOTIFY_LOG=str(notify_log),
                   PATH=str(fake.parent) + ':' + os.environ['PATH'],
                   DBUS_SESSION_BUS_ADDRESS='unix:path=' + str(no_session_bus),
                   DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + str(no_system_bus))
        # The guard, checked before any imkr process starts.
        assert tomllib.loads(config.read_text())['notifications'] == 'off'
        assert shutil.which('notify-send', path=env['PATH']) == str(notify)
        assert not no_session_bus.exists() and not no_system_bus.exists()
        subprocess.run(['notify-send', 'guard self-check'], env=env, check=True, timeout=5)
        assert notify_log.read_text() == 'intercepted\n'
        notify_log.unlink()
        return self

    def __exit__(self, *_):
        try:
            for session in self.sessions:
                self.cli('-s', session, 'kill-server')
            assert not self.notify_log.exists(), 'a notification reached the shim'
        finally:
            self.folder.cleanup()

    def cli(self, *args, timeout=30, binary=None):
        """Runs imkr in this world; None if it did not end in time."""
        try:
            return subprocess.run([binary or self.binary, *args], env=self.env, text=True,
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return None

    @staticmethod
    def until(predicate, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if predicate():
                return True
            time.sleep(.1)
        return bool(predicate())

    def saw(self, name):
        try:
            lines = (self.root / name / 'saw.jsonl').read_text().splitlines()
        except FileNotFoundError:
            return []
        return [json.loads(line) for line in lines]

    def times(self, name, word, since=0):
        """How often the agent got `word`, as a prompt or by hook."""
        return sum(word in s['text'] for s in self.saw(name)[since:] if s['how'] in ('prompt', 'hook'))

    def starts(self, name):
        return sum(s['how'] == 'start' for s in self.saw(name))

    def working(self, name):
        """From the prompt on until the hook at the end has come back."""
        return self.observed(name, 'working')

    def in_turn(self, name):
        """At work, its hook at the prompt has come back: what is sent now
        does not join the turn."""
        return self.observed(name, 'in_turn')

    def observed(self, name, what):
        try:
            return json.loads((self.root / name / 'observed.json').read_text())[what]
        except FileNotFoundError:
            return False

    def rest(self, name):
        """Until its turn is over and imkr has seen it quiet for a while."""
        assert self.until(lambda: not self.working(name), 20), self.saw(name)
        time.sleep(1)

    def do(self, name, what):
        (self.root / name / 'do.tmp').write_text(what)
        (self.root / name / 'do.tmp').replace(self.root / name / 'do')

    def server(self, session):
        """The pid of this world's server of `session`, checked."""
        found = []
        for proc in Path('/proc').iterdir():
            if not proc.name.isdigit():
                continue
            try:
                argv = (proc / 'cmdline').read_bytes().split(b'\0')
                have = (proc / 'environ').read_bytes().split(b'\0')
            except OSError:
                continue
            if (b'server' in argv and f'XDG_RUNTIME_DIR={self.runtime}'.encode() in have
                    and f'IMKR_SESSION={session}'.encode() in have):
                found.append(int(proc.name))
        assert len(found) == 1, f'{session}: servers {found}'
        return found[0]

    def crash(self, session):
        pid = self.server(session)
        os.kill(pid, signal.SIGKILL)

        def gone():
            # A zombie main thread alone is not: the others may still hold
            # the socket, and `revive` finds the session running.
            try:
                status = Path(f'/proc/{pid}/status').read_text()
            except OSError:
                return True
            return 'State:\tZ' in status and 'Threads:\t1\n' in status
        assert self.until(gone, 5), pid

    def back(self, session):
        before = self.starts(session)
        done = self.cli('revive', session)
        assert done.returncode == 0, done.stderr
        assert self.until(lambda: self.starts(session) > before, 20), \
            f'{session}: its agent did not come back\n' + self.cli('-s', session, 'read').stdout

    def start(self, session):
        """A session with the fake agent in it; its address."""
        self.sessions.append(session)
        done = self.cli('-s', session, 'new', '--start', '--', str(self.fake), session)
        assert done.returncode == 0, done.stderr
        assert self.until(lambda: self.starts(session) == 1, 10), session
        panes = json.loads(self.cli('-s', session, 'list', '--json').stdout)
        pane = next(p['pane'] for p in panes if p.get('program') == 'claude')
        return f'{MACHINE}:{session}/{pane}'

    def busy(self, session):
        """An agent whose hook fetched mail once, at work until told."""
        address = self.start(session)
        self.cli('msg', address, 'WARMUP')
        assert self.until(lambda: self.times(session, 'WARMUP') == 1, 30), self.saw(session)
        self.rest(session)
        self.cli('msg', address, 'LONG-RUN')
        assert self.until(lambda: self.times(session, 'LONG-RUN') == 1 and self.working(session), 40), \
            self.saw(session)
        # The layout with the agent and its session is saved once a second.
        time.sleep(2.5)
        return address

    def mail(self, address):
        return json.loads(self.cli('mail', '--json', address).stdout or '{}')

    def said_again(self, address, word):
        """Why imkr said that the message with `word` goes again."""
        notes = self.mail(address).get('notes', [])
        seqs = {n['seq'] for n in notes if n['what'] == 'message' and word in n['text']}
        return [n.get('why') for n in notes if n['what'] == 'again' and n.get('about') in seqs]


def finished():
    failed = [label for label, ok in results if not ok]
    print(f'{len(results) - len(failed)} passed, {len(failed)} failed')
    return 1 if failed else 0


def held(world):
    address = world.busy('held')
    receipt = world.cli('msg', address, 'POST-HELD').stdout.strip()
    print('INFO held, the receipt:', receipt)
    assert world.times('held', 'POST-HELD') == 0 and world.mail(address)['waiting'], world.mail(address)
    world.crash('held')
    world.back('held')
    arrived = world.until(lambda: world.times('held', 'POST-HELD') >= 1, 45)
    time.sleep(8)
    check('held: a message that waited arrives after the crash', arrived,
          f"agent saw {world.saw('held')}\n     mail {world.mail(address)}")
    check('held: once', world.times('held', 'POST-HELD') == 1, world.saw('held'))
    check('held: said to go again, with a reason', len(world.said_again(address, 'POST-HELD')) == 1,
          world.mail(address))


def handed(world):
    address = world.busy('handed')
    world.cli('msg', address, 'POST-HANDED LONG')
    world.do('handed', 'finish')
    assert world.until(lambda: world.times('handed', 'POST-HANDED') == 1, 15), world.saw('handed')
    time.sleep(1)
    world.crash('handed')
    before = len(world.saw('handed'))
    world.back('handed')
    arrived = world.until(lambda: world.times('handed', 'POST-HANDED', before) >= 1, 45)
    time.sleep(8)
    check('handed: a message its hook had fetched arrives again after the crash', arrived,
          f"agent saw {world.saw('handed')[before:]}\n     mail {world.mail(address)}")
    check('handed: once more, not twice', world.times('handed', 'POST-HANDED', before) == 1,
          world.saw('handed')[before:])
    check('handed: said to go again, with a reason',
          len(world.said_again(address, 'POST-HANDED')) == 1, world.mail(address))


def typed(world):
    address = world.start('typed')
    time.sleep(2.5)
    world.cli('msg', address, 'POST-STUCK')
    assert world.until(lambda: any(s['how'] == 'deaf' for s in world.saw('typed')), 20), world.saw('typed')
    world.crash('typed')
    world.back('typed')
    arrived = world.until(lambda: world.times('typed', 'POST-STUCK') >= 1, 45)
    time.sleep(8)
    check('typed: a message that stood unsent arrives after the crash', arrived,
          f"agent saw {world.saw('typed')}\n     mail {world.mail(address)}")
    check('typed: once', world.times('typed', 'POST-STUCK') == 1, world.saw('typed'))
    check('typed: said to go again, with a reason',
          len(world.said_again(address, 'POST-STUCK')) == 1, world.mail(address))


def done(world):
    address = world.start('done')
    world.cli('msg', address, 'POST-DONE')
    assert world.until(lambda: world.times('done', 'POST-DONE') == 1, 30), world.saw('done')
    assert world.until(lambda: not world.working('done'), 15)
    time.sleep(2.5)
    world.crash('done')
    world.back('done')
    time.sleep(25)
    check('done: a message worked off before the crash does not come again',
          world.times('done', 'POST-DONE') == 1 and not world.said_again(address, 'POST-DONE'),
          f"agent saw {world.saw('done')}\n     mail {world.mail(address)}")


def closed(world):
    sender = world.start('sender')
    address = world.busy('closed')
    # A second agent beside it, whose pane is closed.
    world.cli('-s', 'closed', 'new', '--', str(world.fake), 'beside')
    assert world.until(lambda: world.starts('beside') == 1, 10), 'beside'
    panes = json.loads(world.cli('-s', 'closed', 'list', '--json').stdout)
    beside = max(p['pane'] for p in panes)
    world.do('beside', 'block')
    time.sleep(2)
    world.cli('msg', '--from', sender, f'{MACHINE}:closed/{beside}', 'POST-PANE')
    world.cli('msg', '--from', sender, address, 'POST-CLOSED')

    def told(word):
        return [n.get('why') for n in world.mail(sender).get('notes', [])
                if n['what'] == 'overdue' and word in n['text']]
    world.cli('-s', 'closed', 'close', '--pane', str(beside))
    check('closed: the sender is told when a pane closes with its message',
          world.until(lambda: told('POST-PANE') == ['its pane was closed'], 5), world.mail(sender))
    assert told('POST-CLOSED') == [], world.mail(sender)
    world.cli('-s', 'closed', 'kill-server')
    check('closed: the sender is told when the session closes with its message',
          world.until(lambda: len(told('POST-CLOSED')) == 1, 5), world.mail(sender))
    world.back('closed')
    arrived = world.until(lambda: world.times('closed', 'POST-CLOSED') >= 1, 45)
    time.sleep(5)
    check('closed: brought back, the session gets its message once',
          arrived and world.times('closed', 'POST-CLOSED') == 1, world.saw('closed'))
    # Forgotten for good: nothing of its mail is left behind.
    world.do('closed', 'block')
    time.sleep(2)
    world.cli('msg', address, 'POST-FORGOTTEN')
    world.cli('-s', 'closed', 'kill-server')
    kept = [p for p in (world.root / 'state/imkr/mail').glob('*') if 'POST-FORGOTTEN' in p.read_text()]
    forgot = world.cli('forget', 'closed')
    check('closed: forgetting the session drops its mail',
          len(kept) == 1 and forgot.returncode == 0 and not kept[0].exists(), (kept, forgot.stderr))


def folded(world):
    world.env['IMKR_TEST_MAIL_OVERDUE'] = '6'
    address = world.start('folded')
    del world.env['IMKR_TEST_MAIL_OVERDUE']
    time.sleep(2.5)
    world.cli('msg', address, 'FOLD STUCK ' + 'word ' * 200)

    def overdue():
        return [n['why'] for n in world.mail(address)['notes'] if n['what'] == 'overdue']
    world.until(overdue, 15)
    check('folded: a first message its agent never took is said to be overdue',
          overdue() == ['it was typed in but its agent never took it'], world.mail(address))
    enters = sum(s['how'] == 'deaf' for s in world.saw('folded'))
    check('folded: no second Enter into a line imkr cannot read', enters == 1, enters)


def update(world):
    address = world.start('update')
    world.cli('msg', address, 'WARMUP')
    assert world.until(lambda: world.times('update', 'WARMUP') == 1, 30), world.saw('update')
    assert world.until(lambda: not world.working('update'), 15)
    # A question of its own holds mail back, also across an update
    # (which forgets that its hook fetches it, so that a working
    # agent would simply be typed to).
    world.do('update', 'block')
    time.sleep(3)
    world.cli('msg', address, 'POST-UPDATE')
    assert world.mail(address)['waiting'], world.mail(address)
    pid = world.server('update')
    done = world.cli('-s', 'update', 'update')
    assert done.returncode == 0, done.stderr
    time.sleep(4)
    assert world.server('update') == pid, 'the update replaced the process'
    check('update: the message still waits, nothing is said to go again',
          [('POST-UPDATE' in m['text']) for m in world.mail(address).get('waiting', [])] == [True]
          and not world.said_again(address, 'POST-UPDATE') and world.times('update', 'POST-UPDATE') == 0,
          world.mail(address))
    world.crash('update')
    world.back('update')
    arrived = world.until(lambda: world.times('update', 'POST-UPDATE') >= 1, 45)
    time.sleep(8)
    check('update: a crash after it loses nothing, the message arrives once',
          arrived and world.times('update', 'POST-UPDATE') == 1, world.saw('update'))
    assert world.until(lambda: not world.working('update'), 15)
    time.sleep(2.5)
    world.crash('update')
    world.back('update')
    time.sleep(25)
    check('update: and the next crash brings it no second time',
          world.times('update', 'POST-UPDATE') == 1, world.saw('update'))


def starting(world):
    address = world.busy('starting')
    world.cli('msg', address, 'POST-STARTING FOLD')
    world.crash('starting')
    (world.root / 'slow').touch()
    assert world.cli('revive', 'starting').returncode == 0

    def runs():
        panes = json.loads(world.cli('-s', 'starting', 'list', '--json').stdout or '[]')
        return any(p.get('program') == 'claude' for p in panes)
    assert world.until(runs, 10)
    done = world.cli('-s', 'starting', 'update')
    assert done.returncode == 0, done.stderr
    assert world.starts('starting') == 1, 'updated too late: the agent was up'
    arrived = world.until(lambda: world.times('starting', 'POST-STARTING') >= 1, 40)
    time.sleep(3)
    check('starting: updated while its agent starts again, the message arrives, once',
          arrived and world.times('starting', 'POST-STARTING') == 1,
          (world.saw('starting'), world.mail(address)['notes'][-4:]))


def moved(world):
    here, there = world.start('here'), world.start('there')
    world.cli('msg', here, 'POST-MOVED LONG')
    assert world.until(lambda: world.times('here', 'POST-MOVED') == 1, 20)
    world.cli('msg', there, 'OWN-ONE')
    assert world.until(lambda: world.times('there', 'OWN-ONE') == 1, 20)
    world.rest('there')
    world.cli('msg', here, 'POST-SECOND LONG')
    world.do('here', 'finish')
    assert world.until(lambda: world.times('here', 'POST-SECOND') == 1, 20)
    move = world.cli('-s', 'here', 'move-window', 'there')
    assert move.returncode == 0, move.stderr

    def known():
        notes = json.loads(world.cli('-s', 'there', 'mail', '--json').stdout)['notes']
        return [n['text'] for n in notes if n['what'] == 'message']
    # Under the number it had, it was taken for a message of that session.
    check('moved: the session it moved to counts it among its own messages',
          world.until(lambda: any('POST-SECOND' in text for text in known()), 5), known())
    # The layout with its pane is saved once a second.
    time.sleep(3)
    world.crash('there')
    assert world.cli('revive', 'there').returncode == 0
    time.sleep(3)
    notes = json.loads(world.cli('-s', 'there', 'mail', '--json').stdout)['notes']
    texts = {n['seq']: n['text'] for n in notes if n['what'] == 'message'}
    again = [texts.get(n['about'], '') for n in notes if n['what'] == 'again']
    check('moved: after a crash there the moved message is the one said to go again',
          len(again) == 1 and 'POST-SECOND' in again[0], notes)


CASES = [held, handed, typed, done, closed, folded, update, starting, moved]


def side_by_side(binary):
    """Every case at once, each in a process and a world of its own: they
    mostly wait. True if all passed."""
    runs = [subprocess.Popen([sys.executable, __file__, binary, case.__name__],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            for case in CASES]
    for run in runs:
        print(run.communicate()[0], end='', flush=True)
    return not any(run.returncode for run in runs)


if __name__ == '__main__':
    mine = str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve())
    if len(sys.argv) < 3:
        sys.exit(0 if side_by_side(mine) else 1)
    with World(mine, FAKE) as this:
        for case in CASES:
            if case.__name__ in sys.argv[2:]:
                case(this)
    sys.exit(finished())

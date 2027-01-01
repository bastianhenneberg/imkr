#!/usr/bin/env python3
"""End to end for a client on another machine whose line breaks (task #12202, bug #2054).

Two worlds, `lap` where the user sits and `box` with the session, and a fake ssh between
them that passes the bytes of `imkr proxy` on and can misbehave: `silent` keeps standing
but passes nothing on, as when a laptop sleeps; `cut` ends it; `orphan` ends it here and
leaves the proxy there running, as sshd does until it notices; `down` refuses new ones;
`slow` lets 256 KB a second through to the client (`slow_images.py`); `short` ends the next one as soon as the proxy there says it is ready.
The session runs a stand-in for an agent that writes all the time and shows the last key.

  silent    the far line goes silent while the agent writes: a client on the box itself
            still sees its keys and `imkr list` answers
  unread    a program on the box asks and never reads the answers: `imkr list` still answers
  back      the line is cut and the machine out of reach: the far client says so and goes on
            trying; once it answers, the session is back, without what was typed meanwhile
  leave     cut off, Ctrl+C ends the client and not the session
  ended     the session ended meanwhile: the client says why it ends, and starts none
  greeted   the line back breaks before the session was told anything: the client tries again
  replaced  the server has not noticed the broken connection: the new one takes its place
  updated   `imkr update` while a program reads no answers, so that the old server takes a second
            to go: terminals that come in that second, by themselves (their binary was replaced
            too) or just started, show the session and do not end

Each case has its own worlds, and they run at the same time.

Run: cargo build && python3 tests/far_line.py [--binary PATH] [--box PATH] [CASE...]
`--box` is the imkr of the box when it is another version.

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses pointed
at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*. Processes
are ended by the world's folder in their environment: nothing outside is touched.
"""
import argparse, concurrent.futures, fcntl, json, os, pty, shutil, signal, socket, struct
import subprocess, sys, tempfile, termios, threading, time, tomllib, traceback
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent

AGENT = r'''#!/usr/bin/python3
import os, select, termios, tty
tty.setraw(0, termios.TCSANOW)
size = os.get_terminal_size(0)
key, n = '-', 0
os.write(1, b'\x1b[2J')
while True:
    if select.select([0], [], [], .02)[0]:
        for c in os.read(0, 4096).decode(errors='replace'):
            if c.isupper():
                key = c
                with open(os.environ['HOME'] + '/keys', 'a') as f:
                    f.write(c)
    n += 1
    rows = [f'\x1b[{r};1H{(chr(97 + (n + r) % 26)) * (size.columns - 2)}' for r in range(3, size.lines)]
    os.write(1, (f'\x1b[1;1Hkey[{key}]' + ''.join(rows)).encode())
'''

SSH = r'''#!/usr/bin/python3
import json, os, select, subprocess, sys, time
root = os.environ['FAR_ROOT']
flag = lambda name: os.path.exists(os.path.join(root, name))
args, i = sys.argv[1:], 0
while i < len(args):
    if args[i] == '--':
        i += 1
        break
    if args[i] == '-G':
        print('hostname ' + args[i + 1])
        sys.exit(0)
    if args[i] in ('-o', '-p', '-F', '-S', '-i', '-l', '-E', '-J'):
        i += 2
    elif args[i].startswith('-'):
        i += 1
    else:
        break
host, command = args[i], ' '.join(args[i + 1:])
proxy = ' proxy' in command or "'proxy'" in command
if proxy:
    with open(os.path.join(root, 'proxy.log'), 'a') as f:
        f.write(json.dumps([time.time(), args]) + '\n')
if flag('down'):
    sys.stderr.write(f'ssh: connect to host {host} port 22: No route to host\n')
    sys.exit(255)
env = json.load(open(os.path.join(root, 'worlds.json')))[host]
if not proxy:
    os.execve('/bin/sh', ['sh', '-c', command], env)
child = subprocess.Popen(['/bin/sh', '-c', command], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
there = child.stdout.fileno()
ends = [0, there]
free_at = 0
while True:
    if flag('orphan'):
        os.unlink(os.path.join(root, 'orphan'))
        if os.fork():
            os._exit(255)
        for end in (0, 1, 2):
            os.close(end)
        time.sleep(90)
    if flag('cut'):
        child.kill()
        sys.exit(255)
    if flag('silent'):
        time.sleep(.05)
        continue
    busy = max(0, free_at - time.monotonic())
    for end in select.select([e for e in ends if e != there or not busy], [], [], min(busy or .05, .05))[0]:
        slow = end == there and flag('slow')
        data = os.read(end, 4096 if slow else 65536)
        if slow:
            free_at = max(free_at, time.monotonic()) + len(data) / (256 << 10)
        if end == there:
            if not data:
                sys.exit(child.wait())
            if flag('short'):
                os.unlink(os.path.join(root, 'short'))
                child.kill()
                os.close(0)  # first, so that the greeting cannot be written
                os.write(1, data[:1])
                os._exit(255)
            os.write(1, data)
        elif data:
            os.write(child.stdin.fileno(), data)
        else:
            child.stdin.close()
            ends.remove(0)
'''


class Client:
    """`imkr` on a terminal of its own."""

    def __init__(self, env, *args, cols=120, rows=40):
        here, there = pty.openpty()
        fcntl.ioctl(there, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
        self.proc = subprocess.Popen(
            [env['HOME'] + '/bin/imkr', *args], env=env, stdin=there, stdout=there, stderr=there,
            start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
        os.close(there)
        self.tty, self.got, self.born = here, [], time.monotonic()
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        while True:
            try:
                data = os.read(self.tty, 65536)
            except OSError:
                return
            if not data:
                return
            self.got.append((time.monotonic(), data))

    def type(self, text):
        os.write(self.tty, text.encode())

    def since(self, start):
        return b''.join(data for at, data in list(self.got) if at >= start).decode(errors='replace')

    def shows(self, text, start, within=10):
        """Seconds from `start` until `text` was written, None if it never was."""
        while time.monotonic() < start + within:
            if text in self.since(start):
                return time.monotonic() - start
            time.sleep(.01)
        return None

    def ends(self, within=10):
        try:
            return self.proc.wait(within)
        except subprocess.TimeoutExpired:
            return None


class Worlds:
    def __init__(self, binary, on_box):
        self.root = Path(tempfile.mkdtemp(prefix='far-', dir='/var/tmp'))
        self.lap, self.box = self.world('lap', binary, ['box']), self.world('box', on_box, [])
        (self.root / 'worlds.json').write_text(json.dumps({'lap': self.lap, 'box': self.box}))

    def world(self, name, binary, hosts):
        home = self.root / name
        for folder in ('.local/bin', 'bin'):
            (home / folder).mkdir(parents=True)
        (home / 'run').mkdir(mode=0o700)
        shutil.copy(binary, home / 'bin/imkr')
        (home / '.local/bin/imkr').symlink_to(home / 'bin/imkr')
        (home / 'bin/claude').write_text(AGENT)
        (home / 'bin/ssh').write_text(SSH)
        for shim in ('notify-send', 'tailscale', 'netbird', 'ai-brain-harness', 'curl', 'xdg-open'):
            (home / 'bin' / shim).write_text(f'#!/bin/sh\necho "{shim} $*" >> "$HOME/shims.log"\nexit 1\n')
        for file in (home / 'bin').iterdir():
            file.chmod(0o755)
        config = home / 'config.toml'
        config.write_text(f'notifications = "off"\nname = "{name}"\nhosts = {json.dumps(hosts)}\n'
                          'remote = false\nbrain_inbox = false\nrevive_sessions = false\n'
                          'revive_at_boot = false\n')
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX', 'SSH', 'AI_BRAIN'))
               and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
        env.update(HOME=str(home), XDG_STATE_HOME=f'{home}/state', XDG_CONFIG_HOME=f'{home}/config',
                   XDG_CACHE_HOME=f'{home}/cache', XDG_RUNTIME_DIR=f'{home}/run', IMKR_CONFIG=str(config),
                   IMKR_HOSTNAME=name, FAR_ROOT=str(self.root), PATH=f'{home}/bin:/usr/bin:/bin',
                   SHELL='/bin/sh', TERM='xterm-256color',
                   DBUS_SESSION_BUS_ADDRESS=f'unix:path={home}/no-session-bus',
                   DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={home}/no-system-bus')
        assert tomllib.loads(config.read_text())['notifications'] == 'off'
        for shim in ('notify-send', 'ssh'):
            assert shutil.which(shim, path=env['PATH']) == str(home / 'bin' / shim)
        return env

    def imkr(self, env, *args, within=20):
        return subprocess.run([env['HOME'] + '/bin/imkr', *args], env=env, text=True,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=within)

    def start(self):
        """The session `work` on the box, with the agent in it."""
        started = self.imkr(self.box, '-s', 'work', 'new', '--start', '--', 'claude')
        assert started.returncode == 0, started.stderr

    def attach(self, env, *args):
        start = time.monotonic()
        client = Client(env, *args)
        assert client.shows('key[', start, 20) is not None, client.since(start)[-300:]
        return client

    def far(self):
        return self.attach(self.lap, '--host', 'box', '-s', 'work')

    def flag(self, name, on=True):
        if on:
            (self.root / name).touch()
        else:
            (self.root / name).unlink(missing_ok=True)

    def lists(self):
        """Whether the session on the box answers `imkr list` in time."""
        try:
            return self.imkr(self.box, '-s', 'work', 'list', within=5).returncode == 0
        except subprocess.TimeoutExpired:
            return False

    def proxies(self):
        """How many `imkr proxy` run on the box."""
        found = 0
        for pid in filter(str.isdigit, os.listdir('/proc')):
            try:
                args = Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')
                ours = f'HOME={self.root}/box'.encode() in Path(f'/proc/{pid}/environ').read_bytes().split(b'\0')
                found += ours and args[0] == b'imkr' and b'proxy' in args
            except OSError:
                pass
        return found

    def stop(self):
        """Ends every process of these worlds, by their folder in its environment."""
        mark = f'FAR_ROOT={self.root}'.encode()
        for pid in filter(str.isdigit, os.listdir('/proc')):
            try:
                if mark in Path(f'/proc/{pid}/environ').read_bytes().split(b'\0'):
                    os.kill(int(pid), signal.SIGKILL)
            except OSError:
                pass
        time.sleep(.3)
        shutil.rmtree(self.root, ignore_errors=True)


def silent(w, check):
    w.start()
    w.far()
    local = w.attach(w.box, '-s', 'work')
    w.flag('silent')
    time.sleep(6)
    start = time.monotonic()
    local.type('Q')
    # The agent writes only small letters of its own.
    check('a key typed on the box shows there', local.shows('Q', start, 5) is not None)
    check('imkr list answers', w.lists())


def asks_and_never_reads(w):
    """A connection to the session with more answers waiting than its socket holds."""
    asking = socket.socket(socket.AF_UNIX)
    asking.connect(str(w.root / 'box/run/imkr/work.sock'))
    asking.settimeout(2)
    question = b'{"cmd":"list"}'
    try:
        # Answers of some 770 bytes each: several times what the socket holds.
        for _ in range(1000):
            asking.sendall(b'\x04' + struct.pack('>I', len(question)) + question)
    except OSError:
        pass  # the server takes no more of them, or hung up
    return asking


def unread(w, check):
    w.start()
    _asking = asks_and_never_reads(w)
    check('imkr list answers', w.lists())


def cut_off(w):
    """A far client whose line was just cut, with the machine out of reach."""
    w.start()
    far = w.far()
    start = time.monotonic()
    w.flag('down')
    w.flag('cut')
    return far, start, far.shows('connection to box lost', start)


def back(w, check):
    far, start, said = cut_off(w)
    check('the client says the connection is lost', said is not None, far.since(start)[-200:])
    check('and why', far.shows('No route to host', start))
    check('and that typing does nothing', far.shows('what you type now is not sent', start))
    time.sleep(1.5)
    far.type('X')
    time.sleep(1)
    w.flag('cut', False)
    w.flag('down', False)
    again = time.monotonic()
    far.type('\r')
    shown = far.shows('key[', again)
    check('Enter tries at once and the session is back', shown is not None and shown < 3, shown)
    check('it says what was lost', far.shows('what you typed meanwhile was not sent', again))
    typed = time.monotonic()
    far.type('Y')
    check('a key typed now arrives', far.shows('Y', typed) is not None)
    keys = (w.root / 'box/keys').read_text()
    check('what was typed while cut off does not', keys == 'Y', keys)
    # On its own, with the pauses.
    w.flag('down')
    w.flag('cut')
    start = time.monotonic()
    far.shows('connection to box lost', start)
    w.flag('cut', False)
    time.sleep(2)
    w.flag('down', False)
    again = time.monotonic()
    check('without a key it comes back too', far.shows('key[', again, 6) is not None)
    tries = [json.loads(line)[1] for line in (w.root / 'proxy.log').read_text().splitlines()][1:]
    check('every try has a connection of its own and asks nothing', tries and all(
        args.index('ControlPath=none') < min((i for i, a in enumerate(args) if a.startswith('ControlPath=/')),
                                             default=len(args)) and 'BatchMode=yes' in args
        for args in tries), tries)


def leave(w, check):
    far, start, said = cut_off(w)
    check('the client says how to leave', said is not None and far.shows('Ctrl+C: leave', start))
    far.type('\x03')
    check('Ctrl+C ends it', far.ends() == 0)
    check('it says the session runs on', far.shows('the session runs on', start, 5))
    check('and it does', w.imkr(w.box, '-s', 'work', 'list').returncode == 0)


def ended(w, check):
    far, start, _ = cut_off(w)
    w.imkr(w.box, '-s', 'work', 'kill-server')
    w.flag('cut', False)
    w.flag('down', False)
    check('the client ends', far.ends() is not None)
    check('and says why', far.shows('no imkr server running', start, 5), far.since(start)[-200:])
    check('no session was started', w.imkr(w.box, '-s', 'work', 'list').returncode != 0)


def greeted(w, check):
    far, start, said = cut_off(w)
    check('the client says the connection is lost', said is not None, far.since(start)[-200:])
    far.type('X')
    time.sleep(.3)
    w.flag('short')
    w.flag('cut', False)
    w.flag('down', False)
    far.type('\r')
    check('the client is back', far.shows('back on box', start, 20) is not None, far.since(start)[-200:])
    check('and still says that what was typed was not sent', far.shows('was not sent', start, 5) is not None)
    check('after a line that broke again', not (w.root / 'short').exists())
    typed = time.monotonic()
    far.type('Y')
    check('a key typed now arrives', far.shows('Y', typed) is not None)


def replaced(w, check):
    w.start()
    far = w.far()
    start = time.monotonic()
    w.flag('orphan')
    check('the client is back', far.shows('back on box', start) is not None, far.since(start)[-200:])
    time.sleep(1)
    check('and the server shows the session to it alone', w.proxies() == 1, w.proxies())


def updated(w, check):
    w.start()
    # Each looks every 3 s whether its binary was replaced: whenever the
    # second is, it is the turn of some of them.
    near = []
    for _ in range(6):
        near.append(w.attach(w.box, '-s', 'work'))
        time.sleep(max(0, near[-1].born + .5 - time.monotonic()))
    _asking = asks_and_never_reads(w)
    there = w.root / 'box/bin'
    shutil.copy(there / 'imkr', there / 'imkr.new')
    (there / 'imkr.new').replace(there / 'imkr')
    start = time.monotonic()
    with concurrent.futures.ThreadPoolExecutor(1) as pool:
        update = pool.submit(w.imkr, w.box, 'update')
        while not update.done():
            near.append(Client(w.box, '-s', 'work'))
            time.sleep(.3)
        done, took = update.result(), time.monotonic() - start
    check('the update went through', done.returncode == 0, done.stdout + done.stderr)
    check('the old server took its second', took > .9, took)
    time.sleep(3.5)  # by then each has started itself again
    ended = [f'{n}: {c.since(start)[-40:]!r}' for n, c in enumerate(near) if c.proc.poll() is not None]
    check('no terminal ended', not ended, ended)
    typed = time.monotonic()
    near[-1].type('Q')
    time.sleep(2)
    blind = [n for n, c in enumerate(near) if 'Q' not in c.since(typed)]
    check('each shows the session', not blind, blind)


CASES = {case.__name__: case for case in (silent, unread, back, leave, ended, greeted, replaced, updated)}


def run(name, binary, on_box):
    lines, worlds = [], Worlds(binary, on_box)

    def check(label, ok, detail=''):
        lines.append((bool(ok), f'{name}: {label}' + ('' if ok else f'  [{detail}]')))
    try:
        CASES[name](worlds, check)
    except Exception:
        check('ran through', False, traceback.format_exc())
    finally:
        worlds.stop()
    return lines


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, default=REPO / 'target/debug/imkr')
    parser.add_argument('--box', type=Path)
    parser.add_argument('cases', nargs='*', default=list(CASES))
    options = parser.parse_args()
    binary = options.binary.resolve()
    on_box = (options.box or binary).resolve()
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        results = pool.map(lambda name: run(name, binary, on_box), options.cases)
        lines = [line for result in results for line in result]
    for ok, text in lines:
        print(('ok   ' if ok else 'FAIL ') + text)
    sys.exit(not all(ok for ok, _ in lines))


if __name__ == '__main__':
    main()

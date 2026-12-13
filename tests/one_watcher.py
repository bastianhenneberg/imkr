"""End to end for the machine's one watcher (src/app/feed.rs): of three sessions on one machine
only one asks the host from the settings through ssh and lists the VPN, all three show what it
found; when that session ends, another one asks from then on, and a session started later shows
the host at once. One that hangs is not taken for news. Also: a server makes the state folder private, which imkr left 0755.

Before, every session asked for itself: three sessions, three ssh calls to the host every five
seconds and three `tailscale status` a minute.

Run: cargo build && python3 tests/one_watcher.py   (IMKR_BIN=... runs another binary)

Guard (AGENTS.md): notifications off, notify-send, ssh and tailscale shims first on PATH, buses
pointed at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import json, os, shutil, socket, struct, subprocess, sys, tempfile, time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
IMKR = os.environ.get('IMKR_BIN', str(REPO / 'target/debug/imkr'))

root = Path(tempfile.mkdtemp(prefix='imkr-one-watcher-'))
shims = root / 'bin'
shims.mkdir()
calls = root / 'calls.log'
answer = root / 'far.json'
(shims / 'imkr').symlink_to(IMKR)
(shims / 'notify-send').write_text('#!/bin/sh\necho "notify-send $*" >> "$HOME/notify.log"\nexit 1\n')
# ssh far ... imkr ls --json: what far.json says, as the host's imkr would.
(shims / 'ssh').write_text(f'#!/bin/sh\necho ssh "$@" >> {calls}\ncat {answer}\n')
(shims / 'tailscale').write_text(f'#!/bin/sh\necho tailscale "$@" >> {calls}\nexit 1\n')
for shim in ('notify-send', 'ssh', 'tailscale'):
    (shims / shim).chmod(0o755)
# Made open to others, as imkr before this one left it.
(root / 'state/imkr').mkdir(parents=True)
(root / 'state/imkr').chmod(0o755)
home = root / 'home'
(home / 'config/imkr').mkdir(parents=True)
(root / 'run').mkdir(mode=0o700)
config = home / 'config/imkr/config.toml'
config.write_text('notifications = "off"\nrevive_sessions = false\nremote = false\n'
                  'hosts = ["far"]\n')
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'DBUS_', 'TMUX', 'SSH_'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY', 'HYPRLAND_INSTANCE_SIGNATURE')}
env.update(HOME=str(home), XDG_CONFIG_HOME=str(home / 'config'), XDG_STATE_HOME=str(root / 'state'),
           XDG_CACHE_HOME=str(root / 'cache'), XDG_RUNTIME_DIR=str(root / 'run'),
           IMKR_CONFIG=str(config), IMKR_HOSTNAME='box', SHELL='/bin/sh',
           PATH=f'{shims}:/usr/bin:/bin',
           DBUS_SESSION_BUS_ADDRESS=f'unix:path={root}/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={root}/no-system-bus')
for shim in ('notify-send', 'ssh', 'tailscale'):
    assert Path(shutil.which(shim, path=env['PATH'])).resolve() == (shims / shim).resolve(), shim

failures = []


def check(what, ok, detail=''):
    print(('PASS ' if ok else 'FAIL ') + what + ('' if ok else f'  ({detail})'))
    if not ok:
        failures.append(what)


def far(session):
    answer.write_text(json.dumps([{'name': session, 'panes': 1, 'windows': 1}]))


def imkr(*argv):
    return subprocess.run([IMKR, *argv], env=env, capture_output=True, text=True, timeout=30,
                          stdin=subprocess.DEVNULL)


def places(session):
    """The hosts with their sessions as `session`'s server shows them."""
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(10)
        conn.connect(str(root / 'run/imkr' / (session + '.sock')))
        payload = json.dumps({'cmd': 'places'}).encode()
        conn.sendall(bytes([4]) + struct.pack('>I', len(payload)) + payload)
        reader = conn.makefile('rb')
        header = reader.read(5)
        reply = json.loads(reader.read(struct.unpack('>I', header[1:])[0]))
    reply = reply['Ok']
    return {h['host']: h.get('problem') or sorted(s['name'] for s in h.get('sessions') or [])
            for h in reply}


def shows(session, want, within):
    until = time.time() + within
    while True:
        got = places(session)
        if got.get('far') == want or time.time() > until:
            return got
        time.sleep(0.2)


def server(session):
    """The process id of `session`'s server."""
    for proc in Path('/proc').iterdir():
        try:
            argv = (proc / 'cmdline').read_bytes().split(b'\0')
            environ = (proc / 'environ').read_bytes()
        except OSError:
            continue
        values = environ.split(b'\0')
        if f'XDG_RUNTIME_DIR={root}/run'.encode() in values and b'server' in argv \
                and f'IMKR_SESSION={session}'.encode() in values:
            return int(proc.name)
    raise AssertionError(f'no server for {session}')


def ssh_calls():
    """How often the host was asked for its sessions (`imkr ls --json` there)."""
    return sum(1 for line in calls.read_text().splitlines()
               if line.startswith('ssh ') and ' ls --json' in line) if calls.exists() else 0


try:
    far('web')
    for name in ('s0', 's1', 's2'):
        r = imkr('-s', name, 'new', '--start')
        assert r.returncode == 0, r.stderr
    time.sleep(12)
    asked = ssh_calls()
    # One watcher: at 0, 5 and 10 s, one more if the first round came late. Three: 9.
    check('three sessions, one asks the host: at most 4 times in 12 s', 2 <= asked <= 4, asked)
    vpn = [l for l in calls.read_text().splitlines() if l.startswith('tailscale ')]
    check('the VPN is listed once, not by every session', len(vpn) == 1, vpn)
    mode = (root / 'state/imkr').stat().st_mode & 0o777
    check('the state folder is for this account alone', mode == 0o700, oct(mode))
    for name in ('s0', 's1', 's2'):
        got = places(name)
        check(f'{name} shows the host and its session', got.get('far') == ['web'], got)

    # The one that asks is s0, started first. It hangs, holding the lock: the others show
    # that there is no news of the host rather than what it had, and are back once it is.
    s0 = server('s0')
    os.kill(s0, 19)  # SIGSTOP
    try:
        got = shows('s1', 'no news', 45)
        check('with the asking session hanging, s1 says there is no news of the host',
              got.get('far') == 'no news', got)
    finally:
        os.kill(s0, 18)  # SIGCONT
    got = shows('s1', ['web'], 10)
    check('and shows the host again once it goes on', got.get('far') == ['web'], got)

    # The one that asks is s0. It ends; another one asks from then on.
    imkr('-s', 's0', 'kill-server')
    far('api')
    for name in ('s1', 's2'):
        got = shows(name, ['api'], 12)
        check(f'with the asking session gone, {name} still learns what changed there',
              got.get('far') == ['api'], got)
    before = ssh_calls()
    time.sleep(6)
    check('and a session asks the host again', 1 <= ssh_calls() - before <= 2,
          ssh_calls() - before)

    # A session started now shows the host at once, from what was found.
    r = imkr('-s', 's3', 'new', '--start')
    assert r.returncode == 0, r.stderr
    got = shows('s3', ['api'], 2)
    check('a session started later shows the host within 2 s', got.get('far') == ['api'], got)
finally:
    for name in ('s0', 's1', 's2', 's3'):
        imkr('-s', name, 'kill-server')
    shutil.rmtree(root, ignore_errors=True)

print(f'{len(failures)} failed' if failures else 'all passed')
sys.exit(1 if failures else 0)

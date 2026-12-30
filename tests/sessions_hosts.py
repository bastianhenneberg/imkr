"""End to end for starting and closing sessions, windows and panes from the phone: a phone paired
with machine A starts a session there and on machine B behind it, splits its pane, opens a
window, closes a pane, a window and the session, through `imkr remote` on A and ssh to B.
Machine C runs an imkr from before `dirs`, `start`, `split` and `close`: the phone is told it is too old,
nothing else. A folder with shell characters is refused before anything starts or goes to ssh.

The machines are three test worlds on this one; an ssh shim runs the command in the world it
is addressed to (its HOME, its runtime dir), as sshd runs it in the user's login shell. The
default agent is a fake Claude Code: it draws its input box, says it is idle through its hook
and notes every prompt it takes.

Run: cargo build && python3 tests/sessions_hosts.py

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses pointed
at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import http.client, json, os, re, shutil, socket, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
IMKR = str(REPO / 'target/debug/imkr')

FAKE = r'''#!/usr/bin/python3
import json, os, select, subprocess, sys, termios, time, tty
from pathlib import Path
observed = Path(os.environ['HOME']) / ('fake-' + os.environ.get('IMKR_SESSION', 'x') + '.json')
accepted = []; buf = ''
def save():
    observed.write_text(json.dumps({'accepted': accepted, 'input': buf}))
def hook(state, event, prompt=None):
    data = {'hook_event_name': event, 'session_id': 'fake-' + os.environ.get('IMKR_SESSION', 'x')}
    if prompt is not None:
        data['prompt'] = prompt
    subprocess.run(['imkr', 'status', state, '--pane', os.environ['IMKR_PANE']],
                   input=json.dumps(data), text=True, capture_output=True, timeout=10)
tty.setraw(0, termios.TCSANOW)
def draw(note=''):
    h, w = os.get_terminal_size(0).lines, os.get_terminal_size(0).columns
    rule = '─' * (w - 1)
    shown = buf[-(w - 4):]
    sys.stdout.write(f'\x1b[2J\x1b[1;1H Fake Claude Code\x1b[{h-6};1H{note}'
                     f'\x1b[{h-4};1H{rule}\x1b[{h-3};1H❯ {shown}\x1b[{h-2};1H{rule}'
                     f'\x1b[{h-1};1H  ? for shortcuts\x1b[{h-3};{3 + len(shown)}H')
    sys.stdout.flush()
save()
draw()
hook('idle', 'SessionStart')
while True:
    if not select.select([0], [], [], 0.1)[0]:
        continue
    data = os.read(0, 65536).decode(errors='replace')
    data = data.replace('\x1b[200~', '').replace('\x1b[201~', '')
    for ch in data:
        if ch == '\r':
            if not buf:
                continue
            prompt, buf = buf, ''
            accepted.append(prompt)
            hook('working', 'UserPromptSubmit', prompt)
            draw('● OK')
            hook('idle', 'Stop')
        elif ch >= ' ':
            buf += ch
    draw()
    save()
'''


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]

PORT = free_port()
folder = tempfile.mkdtemp(prefix='imkr-sessions-')
root = Path(folder)
shims = root / 'bin'
shims.mkdir()
notify_log = root / 'notify.log'
ssh_log = root / 'ssh.log'
fake = root / 'claude'
fake.write_text(FAKE)
fake.chmod(0o755)
(shims / 'imkr').symlink_to(IMKR)
(shims / 'notify-send').write_text('#!/bin/sh\necho "notify-send $*" >> "$PROOF_NOTIFY_LOG"\nexit 1\n')
# ssh HOST COMMAND: the command in HOST's world, through its login shell, as sshd runs it.
(shims / 'ssh').write_text(f'''#!/usr/bin/env python3
import os, sys
args = sys.argv[1:]
open({str(ssh_log)!r}, 'a').write(' '.join(args) + '\\n')
i = 0
while i < len(args):
    if args[i] in ('-o', '-p', '-F', '-S', '-i', '-l', '-E', '-J'):
        i += 2
    elif args[i] == '-G':
        print('hostname ' + args[i + 1]); sys.exit(0)
    elif args[i] == '--':
        i += 1; break
    elif args[i].startswith('-'):
        i += 1
    else:
        break
host, command = args[i], ' '.join(args[i + 1:])
world = os.path.join({folder!r}, host)
if not os.path.isdir(world):
    sys.stderr.write(f'ssh: Could not resolve hostname {{host}}\\n'); sys.exit(255)
env = dict(os.environ)
for key in [k for k in env if k.startswith('IMKR')]:
    del env[key]
env.update(HOME=world, XDG_STATE_HOME=world + '/state', XDG_CONFIG_HOME=world + '/config',
           XDG_CACHE_HOME=world + '/cache', XDG_RUNTIME_DIR=world + '/run',
           IMKR_CONFIG=world + '/config.toml', IMKR_HOSTNAME=host, SHELL='/bin/sh')
os.execve('/bin/sh', ['sh', '-c', command], env)
''')
for shim in shims.iterdir():
    if not shim.is_symlink():
        shim.chmod(0o755)

def world(name, extra=''):
    home = root / name
    (home / 'run').mkdir(parents=True, mode=0o700)
    (home / '.local/bin').mkdir(parents=True)
    config = home / 'config.toml'
    config.write_text(f'notifications = "off"\nname = "{name}"\nremote = false\nbrain_inbox = false\n'
                      'revive_sessions = false\nrevive_at_boot = false\n' + extra +
                      f'[agent_commands]\nclaude = "{fake}"\n')
    assert tomllib.loads(config.read_text())['notifications'] == 'off'
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
           and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
    env.update(HOME=str(home), XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_CACHE_HOME=str(home / 'cache'), XDG_RUNTIME_DIR=str(home / 'run'),
               IMKR_CONFIG=str(config), IMKR_HOSTNAME=name, SHELL='/bin/sh',
               PROOF_NOTIFY_LOG=str(notify_log), PATH=f'{shims}:{os.environ["PATH"]}',
               DBUS_SESSION_BUS_ADDRESS=f'unix:path={home}/no-session-bus',
               DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={home}/no-system-bus')
    return home, env

a, env_a = world('proofbox', f'remote_listen = "127.0.0.1:{PORT}"\nhosts = ["boxb", "boxc"]\n')
b, env_b = world('boxb')
c, env_c = world('boxc')
# B runs this imkr; C one from before `dirs`, `start`, `split` and `close`, which knows the rest.
(b / '.local/bin/imkr').symlink_to(IMKR)
(c / '.local/bin/imkr').write_text(f'''#!/bin/sh
for word in "$@"; do
    case "$word" in dirs|start|split|close) echo "unknown arguments: $*" >&2; exit 1;; esac
done
exec {IMKR} "$@"
''')
(c / '.local/bin/imkr').chmod(0o755)
for name in ('alpha', 'beta', '.hidden'):
    (a / 'projects' / name).mkdir(parents=True)
(b / 'proj').mkdir()
(c / 'proj').mkdir()
for env in (env_a, env_b, env_c):
    assert shutil.which('notify-send', path=env['PATH']) == str(shims / 'notify-send')
    assert shutil.which('ssh', path=env['PATH']) == str(shims / 'ssh')
subprocess.run(['notify-send', 'self-check'], env=env_a)
assert notify_log.read_text() == 'notify-send self-check\n'
notify_log.unlink()

results = []
def check(label, ok, detail=''):
    results.append(bool(ok))
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'))

def cli(env, *args, stdin=None):
    return subprocess.run([IMKR, *args], env=env, text=True, input=stdin, capture_output=True, timeout=30)

def api(path, body, token=None):
    conn = http.client.HTTPConnection('127.0.0.1', PORT, timeout=150)
    headers = {'Content-Type': 'application/json'}
    if token:
        headers['Authorization'] = 'Bearer ' + token
    conn.request('POST', path, json.dumps(body), headers)
    answer = conn.getresponse()
    return answer.status, json.loads(answer.read() or b'{}')

def seen_on(host, session):
    """The panes the phone sees in `session` on `host`, as `GET /api/state` says now."""
    conn = http.client.HTTPConnection('127.0.0.1', PORT, timeout=30)
    conn.request('GET', '/api/state', headers={'Authorization': 'Bearer ' + token})
    state = json.loads(conn.getresponse().read() or b'{}')
    for machine in state.get('hosts', []):
        if machine['host'] == host:
            return next((s['panes'] for s in machine['sessions'] if s['name'] == session), 0)
    return None

def running(env):
    return [s['name'] for s in json.loads(cli(env, 'ls', '--json').stdout or '[]') if not s.get('dormant')]

def panes(env, session):
    return json.loads(cli(env, '-s', session, 'list', '--json').stdout or '[]')

def taken(home, session):
    for _ in range(50):
        try:
            seen = json.loads((home / f'fake-{session}.json').read_text())['accepted']
            if seen:
                return seen
        except (FileNotFoundError, json.JSONDecodeError):
            pass
        time.sleep(0.2)
    return []

MESSAGE = "look at \"this\" $HOME `x` it's"
remote = None
try:
    # A session on each: A's look around is what learns the other machines' sessions.
    for env, session in ((env_a, 'awork'), (env_b, 'bwork'), (env_c, 'cwork')):
        r = cli(env, '-s', session, 'new', '--start', '--', 'sh')
        assert r.returncode == 0, r.stderr
    remote = subprocess.Popen([IMKR, 'remote'], env=env_a, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=open(root / 'remote.log', 'w'))
    for _ in range(50):
        try:
            socket.create_connection(('127.0.0.1', PORT), timeout=0.2).close()
            break
        except OSError:
            time.sleep(0.1)
    code = next(l for l in cli(env_a, 'remote', 'pair').stdout.splitlines()
                if 'Open on the device' in l).split('code=', 1)[1].split('&', 1)[0]
    status, paired = api('/api/pair', {'code': code, 'name': 'Proof phone'})
    token = paired.get('token')
    check('the phone pairs with A', status == 200 and token, (status, paired))

    def host_session(host, name):
        state = json.loads(cli(env_a, 'remote', 'state').stdout)
        for other in state.get('hosts', []):
            if other['host'] == host:
                return next((s for s in other['sessions'] if s['name'] == name), None)
        return None
    for _ in range(150):
        if host_session('boxb', 'bwork') and host_session('boxc', 'cwork'):
            break
        time.sleep(0.2)
    check('A lists the sessions of B and C', host_session('boxb', 'bwork') and host_session('boxc', 'cwork'))

    # Folders to choose from.
    status, said = api('/api/dirs', {'dir': str(a / 'projects')}, token)
    check('dirs on A: the folders, hidden ones left out', status == 200
          and said.get('dirs') == ['alpha', 'beta'], (status, said))
    status, said = api('/api/dirs', {'host': 'boxb', 'dir': '~'}, token)
    check('dirs on B: through ssh, from its home', status == 200 and 'proj' in said.get('dirs', [])
          and not any(d.startswith('.') for d in said.get('dirs', [])), (status, said))

    # Refused before anything starts or goes to ssh.
    # A's server asks its hosts through ssh on its own (sessions every 5 s,
    # hive and archive export every minute), so the window may hold its
    # calls: count only what these requests would send, a `start` or `dirs`
    # or one of the folders, whole: the last part of one is only `x`.
    refused = ({'dir': str(a / 'projects') + '/alpha; touch /tmp/x'},
               {'host': 'boxb', 'dir': '~/proj$(touch pwned)'},
               {'host': 'boxb', 'dir': '~/`id`'})
    def from_refused(line):
        return (re.search(r'exec imkr (start|dirs)\b', line) is not None
                or any(body['dir'] in line for body in refused))
    before = len(ssh_log.read_text())
    for body in refused:
        status, said = api('/api/start', body, token)
        check(f'a folder with shell characters is refused: {body["dir"]}', status == 400, (status, said))
    window = ssh_log.read_text()[before:].splitlines()
    check('nothing of it went to ssh', not any(map(from_refused, window)), '\n'.join(window))
    check('nothing of it started', running(env_a) == ['awork'] and running(env_b) == ['bwork'],
          (running(env_a), running(env_b)))

    # A session on A with the agent and a first message.
    status, started = api('/api/start', {'dir': str(a / 'projects/alpha'), 'message': MESSAGE}, token)
    check('start on A: named after its folder, the agent ready, the message typed in', status == 200
          and started.get('session') == 'alpha' and started.get('asking') is False
          and started.get('sent') is True, (status, started))
    check('start on A: the agent took the message word for word', taken(a, 'alpha') == [MESSAGE],
          taken(a, 'alpha'))
    check('start on A: imkr ls shows it', 'alpha' in running(env_a), running(env_a))
    status, said = api('/api/start', {'dir': str(a / 'projects/beta'), 'name': 'alpha'}, token)
    check('start on A: a name in use is refused', status == 409 and 'already' in said.get('error', ''),
          (status, said))
    status, shell = api('/api/start', {'dir': str(a / 'projects/beta'), 'name': 'ashell', 'shell': True},
                        token)
    listed = panes(env_a, 'ashell')
    check('start on A: a shell, in its folder', status == 200 and shell.get('session') == 'ashell'
          and len(listed) == 1 and listed[0].get('pane') == shell.get('pane'), (status, shell, listed))

    # Split, a new window, and closing them, on A.
    pane = started.get('pane')
    status, below = api('/api/split', {'session': 'alpha', 'pane': pane, 'how': 'below'}, token)
    status2, window = api('/api/split', {'session': 'alpha', 'pane': pane, 'how': 'window'}, token)
    listed = panes(env_a, 'alpha')
    windows = sorted({p.get('workspace') for p in listed})
    check('split on A: below and a new window', status == 200 and status2 == 200 and len(listed) == 3
          and len(windows) == 2 and below.get('workspace') != window.get('workspace'),
          (status, below, status2, window, listed))
    status, said = api('/api/close', {'session': 'alpha', 'close': 'pane', 'pane': below.get('pane')}, token)
    check('close on A: a pane', status == 200 and len(panes(env_a, 'alpha')) == 2, (status, said))
    status, said = api('/api/close', {'session': 'alpha', 'close': 'window',
                                      'window': window.get('workspace')}, token)
    check('close on A: a window', status == 200 and len(panes(env_a, 'alpha')) == 1, (status, said))
    status, said = api('/api/close', {'session': 'alpha', 'close': 'window',
                                      'window': panes(env_a, 'alpha')[0].get('workspace')}, token)
    check('close on A: the last window is refused, the session is closed as such',
          status == 409 and 'close the session' in said.get('error', ''), (status, said))
    status, said = api('/api/close', {'session': 'alpha', 'close': 'pane', 'pane': pane}, token)
    check('close on A: the last pane is refused too', status == 409, (status, said))
    status, said = api('/api/close', {'session': 'alpha', 'close': 'session'}, token)
    state = json.loads(cli(env_a, 'remote', 'state').stdout)
    check('close on A: the session, gone from imkr ls and the phone\'s state', status == 200
          and 'alpha' not in running(env_a)
          and all(s['name'] != 'alpha' or s.get('dormant') for s in state.get('sessions', [])),
          (status, said, running(env_a)))

    # The same on B, through A.
    status, there = api('/api/start', {'host': 'boxb', 'dir': '~/proj', 'name': 'bnew', 'message': MESSAGE},
                        token)
    check('start on B: through ssh, ready, the message typed in', status == 200
          and there.get('session') == 'bnew' and there.get('sent') is True, (status, there))
    check('start on B: the agent there took the message word for word', taken(b, 'bnew') == [MESSAGE],
          taken(b, 'bnew'))
    check('no message on a command line', '"this"' not in ssh_log.read_text(), ssh_log.read_text())
    # Right away, before A's look around lists it: the phone opens the pane it lands in.
    status, beside = api('/api/split', {'host': 'boxb', 'session': 'bnew', 'pane': there.get('pane'),
                                        'how': 'beside'}, token)
    check('split on B: at once, beside', status == 200 and len(panes(env_b, 'bnew')) == 2, (status, beside))
    # The phone reads it back at once, not one look around (15 s) later.
    check('split on B: the phone sees it at once', seen_on('boxb', 'bnew') == 2, seen_on('boxb', 'bnew'))
    status, said = api('/api/close', {'host': 'boxb', 'session': 'bnew', 'close': 'pane',
                                      'pane': beside.get('pane')}, token)
    check('close on B: a pane', status == 200 and len(panes(env_b, 'bnew')) == 1, (status, said))
    check('close on B: the phone sees it at once', seen_on('boxb', 'bnew') == 1, seen_on('boxb', 'bnew'))
    status, said = api('/api/close', {'host': 'boxb', 'session': 'bnew', 'close': 'session'}, token)
    check('close on B: the session', status == 200 and 'bnew' not in running(env_b), (status, running(env_b)))

    # C's imkr is from before: told so, in a line, and nothing there changed.
    c_before = panes(env_c, 'cwork')
    for path, body in (('/api/dirs', {'host': 'boxc', 'dir': '~'}),
                       ('/api/start', {'host': 'boxc', 'dir': '~/proj'}),
                       ('/api/split', {'host': 'boxc', 'session': 'cwork', 'pane': 0, 'how': 'below'}),
                       ('/api/close', {'host': 'boxc', 'session': 'cwork', 'close': 'pane', 'pane': 0})):
        status, said = api(path, body, token)
        check(f'{path} on an older imkr: too old, said in one line', status == 409
              and said.get('error') == 'the imkr on boxc is too old for this: update it there', (status, said))
    check('nothing on C changed', running(env_c) == ['cwork'] and panes(env_c, 'cwork') == c_before,
          (running(env_c), panes(env_c, 'cwork')))
    check('no notification left the worlds', not notify_log.exists(),
          notify_log.read_text() if notify_log.exists() else '')
finally:
    if remote:
        remote.terminate()
        remote.wait(timeout=5)
    for env, home in ((env_a, a), (env_b, b), (env_c, c)):
        for session in running(env):
            cli(env, '-s', session, 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if all(results) else 1)

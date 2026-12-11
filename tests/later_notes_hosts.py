"""End to end for "later at the computer" and the notepad on another machine: a phone paired with
machine A marks a session on machine B and edits the notepad of one of its panes, through
`imkr remote` on A and ssh to B; `imkr ls` and `imkr note` on B show it, and A's state lists B's
mark. Machine C runs an imkr from before both: the phone is told it is too old, nothing else.

The machines are three test worlds on this one; an ssh shim runs the command in the world it
is addressed to (its HOME, its runtime dir), as sshd runs it in the user's login shell.

Run: cargo build && python3 tests/later_notes_hosts.py

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses pointed
at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import http.client, json, os, shutil, socket, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
IMKR = str(REPO / 'target/debug/imkr')

def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]

PORT = free_port()
folder = tempfile.mkdtemp(prefix='imkr-later-')
root = Path(folder)
shims = root / 'bin'
shims.mkdir()
notify_log = root / 'notify.log'
ssh_log = root / 'ssh.log'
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
    shim.chmod(0o755)

def world(name, extra=''):
    home = root / name
    (home / 'run').mkdir(parents=True, mode=0o700)
    (home / '.local/bin').mkdir(parents=True)
    config = home / 'config.toml'
    config.write_text(f'notifications = "off"\nname = "{name}"\nremote = false\nbrain_inbox = false\n'
                      'revive_sessions = false\nrevive_at_boot = false\n' + extra)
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
# B runs this imkr; C one from before `later` and `notepad`, which knows the rest.
(b / '.local/bin/imkr').symlink_to(IMKR)
(c / '.local/bin/imkr').write_text(f'''#!/bin/sh
for word in "$@"; do
    case "$word" in later|notepad) echo "unknown arguments: $*" >&2; exit 1;; esac
done
exec {IMKR} "$@"
''')
(c / '.local/bin/imkr').chmod(0o755)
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
    conn = http.client.HTTPConnection('127.0.0.1', PORT, timeout=30)
    headers = {'Content-Type': 'application/json'}
    if token:
        headers['Authorization'] = 'Bearer ' + token
    conn.request('POST', path, json.dumps(body), headers)
    answer = conn.getresponse()
    return answer.status, json.loads(answer.read() or b'{}')

remote = None
try:
    # A session on A too: its look around is what learns the other machines' sessions.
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
    check('A lists the sessions of B and C', host_session('boxb', 'bwork') and host_session('boxc', 'cwork'),
          cli(env_a, 'remote', 'state').stdout)
    pane = json.loads(cli(env_b, '-s', 'bwork', 'list', '--json').stdout)[0]['pane']

    # Later at the computer, on B through A.
    status, said = api('/api/later', {'host': 'boxb', 'session': 'bwork', 'set': True}, token)
    listed = cli(env_b, 'ls').stdout
    check('later on B: set from the phone through A, imkr ls on B shows ◷', status == 200
          and '◷ bwork' in listed, (status, said, listed))
    there = json.loads(cli(env_b, 'ls', '--json').stdout)
    check('later on B: named after the phone', there[0].get('later', {}).get('by') == 'Proof phone', there)
    mark = None
    for _ in range(150):
        mark = (host_session('boxb', 'bwork') or {}).get('later')
        if mark:
            break
        time.sleep(0.2)
    check('later on B: A\'s state lists it, for the phone and the sidebar', (mark or {}).get('by') == 'Proof phone',
          mark)
    status, _ = api('/api/later', {'host': 'boxb', 'session': 'bwork', 'set': False}, token)
    listed = cli(env_b, 'ls').stdout
    check('later on B: taken off from the phone', status == 200 and '◷' not in listed, (status, listed))

    # The notepad of a pane on B.
    status, pad = api('/api/notes', {'host': 'boxb', 'session': 'bwork', 'pane': pane,
                                     'edit': {'op': 'add', 'text': "it's \"quoted\" $HOME `x`"}}, token)
    check('notes on B: added through ssh, word for word', status == 200
          and [n['text'] for n in pad.get('notes', [])] == ["it's \"quoted\" $HOME `x`"], (status, pad))
    shown = cli(env_b, '-s', 'bwork', 'note', '--pane', str(pane)).stdout
    check('notes on B: imkr note there shows it', "• it's \"quoted\" $HOME `x`" in shown, shown)
    cli(env_b, '-s', 'bwork', 'note', '--pane', str(pane), 'from B')
    status, pad = api('/api/notes', {'host': 'boxb', 'session': 'bwork', 'pane': pane}, token)
    texts = [n['text'] for n in pad.get('notes', [])]
    check('notes on B: the phone reads what B wrote', status == 200 and texts[-1:] == ['from B'], (status, pad))
    status, pad = api('/api/notes', {'host': 'boxb', 'session': 'bwork', 'pane': pane,
                                     'edit': {'op': 'remove', 'index': 0, 'text': 'from B'}}, token)
    check('notes on B: an edit for a note that moved is refused', status == 409
          and 'no longer there' in pad.get('error', ''), (status, pad))
    status, pad = api('/api/notes', {'host': 'boxb', 'session': 'bwork', 'pane': pane,
                                     'edit': {'op': 'remove', 'index': 1, 'text': 'from B'}}, token)
    check('notes on B: removed by place and text', status == 200 and len(pad.get('notes', [])) == 1,
          (status, pad))
    argv = ssh_log.read_text()
    check('no note text on a command line', '"quoted"' not in argv and 'from B' not in argv, argv)

    # C's imkr is from before: told so, in a line.
    for path, body in (('/api/later', {'host': 'boxc', 'session': 'cwork', 'set': True}),
                       ('/api/notes', {'host': 'boxc', 'session': 'cwork', 'pane': 0,
                                       'edit': {'op': 'add', 'text': 'x'}})):
        status, said = api(path, body, token)
        check(f'{path} on an older imkr: too old, said in one line', status == 409
              and said.get('error') == 'the imkr on boxc is too old for this: update it there', (status, said))
    check('nothing on C changed', '◷' not in cli(env_c, 'ls').stdout
          and 'empty' in cli(env_c, '-s', 'cwork', 'note', '--pane', '0').stdout)
    check('no notification left the worlds', not notify_log.exists(),
          notify_log.read_text() if notify_log.exists() else '')
finally:
    if remote:
        remote.terminate()
        remote.wait(timeout=5)
    for env, session in ((env_a, 'awork'), (env_b, 'bwork'), (env_c, 'cwork')):
        cli(env, '-s', session, 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if all(results) else 1)

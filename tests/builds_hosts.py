"""End to end for `imkr builds`: the build tool's files on machine `cm` show in the sidebar, the bar
and the popup there, and the same line on `lap`, which hears of them only over ssh, through the
`imkr ls --json` it asks for anyway. `old` has an imkr from before (or, with OLD given, that
binary): it shows no builds and its sessions are still listed, both ways.

The machines are test worlds on this one; an ssh shim runs the command in the world it is addressed
to, as tests/sessions_hosts.py has it.

Run: cargo build && python3 tests/builds_hosts.py [OLD-IMKR-BINARY]

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses pointed at
sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*, a tmux server of its
own per world.
"""
import json, os, shutil, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
IMKR = str(REPO / 'target/debug/imkr')
OLD = str(Path(sys.argv[1]).resolve()) if len(sys.argv) > 1 else None
folder = tempfile.mkdtemp(prefix='imkr-builds-', dir='/var/tmp')
root = Path(folder)
shims = root / 'bin'
shims.mkdir()
notify_log, ssh_log = root / 'notify.log', root / 'ssh.log'
(shims / 'notify-send').write_text(f'#!/bin/sh\necho "notify-send $*" >> {notify_log}\nexit 1\n')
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
env = {{k: v for k, v in os.environ.items() if not k.startswith('IMKR')}}
env.update(HOME=world, XDG_STATE_HOME=world + '/state', XDG_CONFIG_HOME=world + '/config',
           XDG_CACHE_HOME=world + '/cache', XDG_RUNTIME_DIR=world + '/run',
           IMKR_CONFIG=world + '/config.toml', IMKR_HOSTNAME=host, SHELL='/bin/sh')
os.execve('/bin/sh', ['sh', '-c', command], env)
''')
for shim in shims.iterdir():
    shim.chmod(0o755)

PLUGIN = '''title = "Builds"
command = "imkr builds --follow"
key = "b"
status = "imkr builds --status 2>/dev/null || true"
interval = 1
bar = true
'''

def world(name, binary, hosts=()):
    home = root / name
    (home / 'run').mkdir(parents=True, mode=0o700)
    (home / '.local/bin').mkdir(parents=True)
    (home / '.local/bin/imkr').symlink_to(binary)
    (home / 'plugins').mkdir()
    (home / 'plugins/builds.toml').write_text(PLUGIN)
    config = home / 'config.toml'
    config.write_text(f'notifications = "off"\nname = "{name}"\nremote = false\nbrain_inbox = false\n'
                      f'revive_sessions = false\nrevive_at_boot = false\nhosts = {json.dumps(list(hosts))}\n')
    assert tomllib.loads(config.read_text())['notifications'] == 'off'
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
           and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
    env.update(HOME=str(home), XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_CACHE_HOME=str(home / 'cache'), XDG_RUNTIME_DIR=str(home / 'run'),
               IMKR_CONFIG=str(config), IMKR_HOSTNAME=name, SHELL='/bin/sh', TERM='xterm-256color',
               PATH=f'{home}/.local/bin:{shims}:{os.environ["PATH"]}',
               DBUS_SESSION_BUS_ADDRESS=f'unix:path={home}/no-session-bus',
               DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={home}/no-system-bus')
    assert shutil.which('notify-send', path=env['PATH']) == str(shims / 'notify-send')
    assert shutil.which('ssh', path=env['PATH']) == str(shims / 'ssh')
    return home, env, binary

def cli(w, *args):
    return subprocess.run([w[2], *args], env=w[1], text=True, capture_output=True, timeout=30,
                          stdin=subprocess.DEVNULL)

def tmux(w, *args):
    return subprocess.run(['tmux', '-S', str(w[0] / 'tmux'), *args], env=w[1], text=True, capture_output=True)

def screen(w):
    return tmux(w, 'capture-pane', '-p', '-t', 'c').stdout

def attach(w, *args):
    tmux(w, 'new-session', '-d', '-s', 'c', '-x', '190', '-y', '45', ' '.join([w[2], *args]))

def until(what, within=20):
    end = time.time() + within
    while time.time() < end:
        found = what()
        if found:
            return found
        time.sleep(0.2)
    return what()

results = []
def check(label, ok, detail=''):
    results.append(bool(ok))
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'))

def put(home, file, value):
    """As the tool writes: beside it, then renamed."""
    path = home / 'state/bau' / file
    path.parent.mkdir(parents=True, exist_ok=True)
    beside = path.with_suffix('.new')
    beside.write_text(json.dumps(value))
    os.replace(beside, path)

def pid_start(pid):
    return int(Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19])

now = int(time.time())
me = os.getpid()
def run(id, machine, state, **more):
    return {'version': 1, 'id': id, 'machine': machine, 'slot': None, 'state': state, 'project': 'manager',
            'name': id, 'kind': 'rust', 'by': '', 'pid': me, 'pid_start': pid_start(me),
            'queued_at': now - 900, 'started_at': None, 'expected': 1200, 'ended_at': None, 'exit': None, **more}

cm = world('cm', IMKR)
lap = world('lap', IMKR, ['cm'] + (['old'] if OLD else []))
old = world('old', OLD, ['cm']) if OLD else None
worlds = [w for w in (cm, lap, old) if w]
try:
    # The build machines are named so that none is this world's: its live load would differ per run.
    for name, short, slots, cpus, load in (('box-a', 'ca', 1, 16, 34.2), ('box-k', 'ki', 2, 12, 3.4),
                                           ('box-m', 'mac', 1, 10, 1.0)):
        put(cm[0], f'machines/{name}.json', {'version': 1, 'name': name, 'short': short, 'slots': slots, 'jobs': 4,
                                             'cpus': cpus, 'reachable': True, 'load': load, 'load_at': now})
    put(cm[0], 'runs/r1.json', run('r1', 'box-a', 'running', slot=1, started_at=now - 700))
    put(cm[0], 'runs/r2.json', run('r2', 'box-k', 'running', slot=1, started_at=now - 100))
    put(cm[0], 'runs/r3.json', run('r3', 'box-k', 'running', slot=2, started_at=now - 1500))
    put(cm[0], 'runs/w1.json', run('w1', 'box-m', 'waiting'))
    put(cm[0], 'runs/d1.json', run('d1', 'box-k', 'done', slot=1, started_at=now - 3000, ended_at=now - 2400, exit=101))
    LINE = 'ca 1/1 · ki 2/2 · mac 0/1 · 1 waiting · load 34 ca'
    check('--status on cm', cli(cm, 'builds', '--status').stdout.splitlines() == [LINE, '1 waiting · load 34 ca'],
          cli(cm, 'builds', '--status'))
    check('--status without a build tool: no line, no failure', (lambda r: (r.returncode, r.stdout))(
        cli(lap, 'builds', '--status')) == (0, ''))
    for w, name in ((cm, 'cwork'), (lap, 'lwork')) + (((old, 'owork'),) if old else ()):
        r = cli(w, '-s', name, 'new', '--start', '--', 'sh')
        assert r.returncode == 0, r.stderr
    attach(cm, '-s', 'cwork')
    attach(lap, '-s', 'lwork')
    if old:
        attach(old, '-s', 'owork')
    check('the bar on cm has the whole line', until(lambda: 'Builds ' + LINE in screen(cm)), screen(cm))
    check('the sidebar on cm has its end', until(lambda: any(
        l.count('1 waiting · load 34 ca') and LINE not in l for l in screen(cm).splitlines())), screen(cm))
    check('the bar on lap has the same line, over ssh alone', until(lambda: 'Builds ' + LINE in screen(lap)), screen(lap))
    check('no pid travels', 'pid' not in json.dumps(json.loads(cli(cm, 'ls', '--json').stdout)[0]['builds']))

    # The popup on lap, on Ctrl+B p b.
    tmux(lap, 'send-keys', '-t', 'c', 'C-b')
    time.sleep(0.3)
    tmux(lap, 'send-keys', '-t', 'c', 'p')
    time.sleep(0.3)
    tmux(lap, 'send-keys', '-t', 'c', 'b')
    wanted = ('box-a  1/1  load 34 on 16 cores', 'of ~20m', 'over', 'Waiting  1', 'Finished', 'box-k exit 101 10m')
    check('the popup on lap shows slots, times, queue and results',
          until(lambda: all(x in screen(lap) for x in wanted)), screen(lap))

    # A killed run: found on cm, told to lap. The process is this test's own child.
    child = subprocess.Popen(['sleep', '600'])
    put(cm[0], 'runs/r2.json', run('r2', 'box-k', 'running', slot=1, started_at=now - 100, pid=child.pid,
                                   pid_start=pid_start(child.pid)))
    time.sleep(1.2)
    check('a run whose process lives goes on', 'ki 2/2' in cli(cm, 'builds', '--status').stdout)
    child.kill()
    child.wait()
    check('killed: its slot is free on cm', until(lambda: 'ki 1/2' in cli(cm, 'builds', '--status').stdout, 5))
    check('killed: lap hears it', until(lambda: 'ki 1/2' in screen(lap) and 'stopped without a result' in screen(lap)),
          screen(lap))
    tmux(lap, 'send-keys', '-t', 'c', 'q')
    check('q closes the popup', until(lambda: 'Finished' not in screen(lap), 5), screen(lap))

    # What only the machine itself knows: its load now, and whose a pid is.
    put(cm[0], 'machines/cm.json', {'version': 1, 'name': 'cm', 'short': 'cm', 'slots': 1, 'cpus': 4, 'load': None})
    put(cm[0], 'runs/r4.json', run('r4', 'cm', 'running', slot=1, started_at=now, pid_start=pid_start(me) + 1))
    said = json.loads(cli(cm, 'builds', '--json').stdout)
    check('its own load is the one now', next(m for m in said['machines'] if m['name'] == 'cm')['load'] is not None, said)
    check('a pid given out again is another process', {r['id']: r['state'] for r in said['runs']}.get('r4') == 'lost', said)

    sent = [l for l in ssh_log.read_text().splitlines() if 'imkr builds' in l or 'state/bau' in l]
    check('no ssh call for builds', not sent, sent)
    if old:
        hosts = lambda w: dict(json.loads((w[0] / 'run/imkr/places.json').read_text()).get('hosts') or [])
        named = lambda w, host: [s['name'] for s in hosts(w).get(host, {}).get('Ok', [])]
        check('an old imkr lists the sessions of a new one', until(lambda: 'cwork' in named(old, 'cm')), hosts(old))
        check('a new imkr lists the sessions of an old one', until(lambda: 'owork' in named(lap, 'old')), hosts(lap))
        check('an old imkr shows no builds and no failure', 'status command' not in screen(old) and 'ki ' not in screen(old),
              screen(old))
    check('no notification left the worlds', not notify_log.exists(),
          notify_log.read_text() if notify_log.exists() else '')
finally:
    for w in worlds:
        tmux(w, 'kill-server')
        for s in json.loads(cli(w, 'ls', '--json').stdout or '[]'):
            if not s.get('dormant') and s.get('panes'):
                cli(w, '-s', s['name'], 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if results and all(results) else 1)

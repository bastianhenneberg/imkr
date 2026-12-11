"""End to end for notifications to a paired phone: in a test world, `imkr remote` serves on
loopback, a device pairs over the apps' API (`POST /api/pair`) and gives its UnifiedPush
endpoint (`POST /api/push`); the endpoint is a local HTTP listener standing in for ntfy.
An agent in that world starts asking (a fake `claude` printing Claude Code's permission
prompt): the listener gets the event as JSON. A second device's endpoint answers 500: the
server's log names its host, not its address. After `imkr remote forget`, the next waiting
agent posts nothing. Nowhere in the world but the private devices file holds an endpoint.

Run: cargo build && python3 tests/push_device.py [OUT_DIR]   (OUT_DIR keeps what arrived)

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses
pointed at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import http.server, json, os, shutil, socket, subprocess, sys, tempfile, threading, time, tomllib
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
IMKR = str(REPO / 'target/debug/imkr')
OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else None
MACHINE = 'pushbox'
SECRET = 'upSecretTopicE2E'
FAILING = 'upFailingTopicE2E'

# What Claude Code shows when it asks: imkr reads this screen as "blocked".
FAKE_CLAUDE = '''#!/bin/sh
printf 'Bash command\\n  rm -rf build\\n\\nDo you want to proceed?\\n\\342\\235\\257 1. Yes\\n  2. No\\n'
read _ _ && read _ _
'''


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


PORT = free_port()
received = []


class Endpoint(http.server.BaseHTTPRequestHandler):
    """The distributor's push server: records each POST, refuses the failing topic."""

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        received.append({'path': self.path, 'body': body.decode()})
        status = 500 if FAILING in self.path else 201
        self.send_response(status)
        self.send_header('Content-Length', '0')
        self.end_headers()

    def log_message(self, *args):
        pass


endpoint = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Endpoint)
threading.Thread(target=endpoint.serve_forever, daemon=True).start()
ENDPOINT = f'http://127.0.0.1:{endpoint.server_address[1]}/{SECRET}?up=1'
FAILING_ENDPOINT = f'http://127.0.0.1:{endpoint.server_address[1]}/{FAILING}?up=1'

folder = tempfile.mkdtemp(prefix='imkr-push-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nremote = false\n'
                  f'remote_listen = "127.0.0.1:{PORT}"\nbrain_inbox = false\n'
                  'revive_sessions = false\nrevive_at_boot = false\n')
notify_log = root / 'notify.log'
ssh_log = root / 'ssh.log'
for shim, log in (('notify-send', 'PROOF_NOTIFY_LOG'), ('ssh', 'PROOF_SSH_LOG')):
    path = root / 'bin' / shim
    path.write_text(f'#!/bin/sh\necho "{shim} $*" >> "${log}"\nexit 1\n')
    path.chmod(0o755)
claude = root / 'bin' / 'claude'
claude.write_text(FAKE_CLAUDE)
claude.chmod(0o755)
runtime = root / 'run'
runtime.mkdir(mode=0o700)
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
           XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
           IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
           PROOF_NOTIFY_LOG=str(notify_log), PROOF_SSH_LOG=str(ssh_log),
           PATH=str(root / 'bin') + ':' + os.environ['PATH'],
           DBUS_SESSION_BUS_ADDRESS='unix:path=' + folder + '/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + folder + '/no-system-bus')
assert tomllib.loads(config.read_text())['notifications'] == 'off'
assert shutil.which('notify-send', path=env['PATH']) == str(root / 'bin' / 'notify-send')
assert shutil.which('ssh', path=env['PATH']) == str(root / 'bin' / 'ssh')
assert shutil.which('claude', path=env['PATH']) == str(claude)
subprocess.run(['notify-send', 'self-check'], env=env)
assert notify_log.read_text() == 'notify-send self-check\n'
notify_log.unlink()

results = []


def check(label, ok, detail=''):
    results.append(bool(ok))
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'))


def cli(*args, stdin=None):
    return subprocess.run([IMKR, *args], env=env, text=True, input=stdin,
                          capture_output=True, timeout=30)


def api(path, body, token=None):
    request = urllib.request.Request(f'http://127.0.0.1:{PORT}{path}', data=json.dumps(body).encode(),
                                     headers={'Content-Type': 'application/json'}, method='POST')
    if token:
        request.add_header('Authorization', f'Bearer {token}')
    try:
        with urllib.request.urlopen(request, timeout=10) as answer:
            return answer.status, json.loads(answer.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b'{}')


def pair(name):
    out = cli('remote', 'pair').stdout
    code = next(l.split('code: ', 1)[1].split()[0] for l in out.splitlines() if 'Pairing code' in l)
    status, answer = api('/api/pair', {'code': code, 'name': name})
    assert status == 200, answer
    return answer['token']


def until(predicate, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.2)
    return predicate()


def secret_holders():
    """Every file in the world whose bytes hold an endpoint's secret part."""
    found = []
    for path in root.rglob('*'):
        if path.is_file() and path != claude:
            data = path.read_bytes()
            if SECRET.encode() in data or FAILING.encode() in data:
                found.append(str(path.relative_to(root)))
    return sorted(found)


remote = None
try:
    r = cli('-s', 'work', 'new', '--start', '--', 'sh', '-c', 'echo READY; exec cat')
    assert r.returncode == 0, r.stderr
    remote = subprocess.Popen([IMKR, 'remote'], env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=open(root / 'remote.log', 'w'))
    assert until(lambda: socket.socket().connect_ex(('127.0.0.1', PORT)) == 0, 10), 'imkr remote'

    phone = pair('Pixel push')
    status, answer = api('/api/push', {'endpoint': ENDPOINT, 'on': ['blocked', 'failed']}, phone)
    check('the phone registers its endpoint', status == 200 and answer == {'on': ['blocked', 'failed']},
          (status, answer))
    other = pair('Tablet push')
    status, _ = api('/api/push', {'endpoint': FAILING_ENDPOINT}, other)
    check('a second device registers one that fails', status == 200, status)
    status, _ = api('/api/push', {'endpoint': 'http://127.0.0.1:1/x'}, '00' * 32)
    check('a stranger cannot register', status == 401, status)

    r = cli('-s', 'work', 'new', '--', str(claude))
    assert r.returncode == 0, r.stderr
    check('the waiting agent reaches the phone\'s endpoint',
          until(lambda: any(SECRET in p['path'] for p in received), 30), received)
    got = next((p for p in received if SECRET in p['path']), {'body': '{}'})
    event = json.loads(got['body'])
    print('     received at', got.get('path', '').replace(SECRET, '<endpoint>'), ':', got['body'])
    panes = json.loads(cli('-s', 'work', 'list', '--json').stdout)
    agent_pane = next(p['pane'] for p in panes if p.get('program') == 'claude')
    check('it says who, where, and nothing of the screen',
          event == {'v': 1, 'kind': 'blocked', 'machine': MACHINE, 'session': 'work',
                    'pane': agent_pane, 'window': event.get('window'), 'agent': 'claude',
                    'text': 'needs you'} and 'rm -rf' not in got['body'], event)
    check('the failing endpoint was tried too', until(lambda: any(FAILING in p['path'] for p in received), 15),
          received)
    if OUT:
        OUT.mkdir(parents=True, exist_ok=True)
        (OUT / 'received.json').write_text(got['body'] + '\n')

    r = cli('remote', 'forget', 'Pixel push')
    check('forget drops the phone', r.returncode == 0, r.stdout + r.stderr)
    before = len([p for p in received if SECRET in p['path']])
    r = cli('-s', 'work', 'new', '--', str(claude))
    assert r.returncode == 0, r.stderr
    # The tablet's endpoint still hears of it: the second agent did go blocked.
    tablet_before = len([p for p in received if FAILING in p['path']])
    until(lambda: len([p for p in received if FAILING in p['path']]) > tablet_before, 30)
    time.sleep(2)
    check('after forget, the phone hears nothing (the other device did)',
          len([p for p in received if SECRET in p['path']]) == before
          and len([p for p in received if FAILING in p['path']]) > tablet_before, received)

    server_logs = [p for p in runtime.rglob('*.log')] + [root / 'remote.log']
    text = '\n'.join(p.read_text(errors='replace') for p in server_logs if p.exists())
    check('the server\'s log says the push failed, by host', 'push to 127.0.0.1' in text, text[-2000:])
    check('the remote log notes the endpoints by host', 'takes blocked,failed by 127.0.0.1' in text, text[-2000:])
    holders = secret_holders()
    check('no file but the private devices file holds an endpoint',
          holders in ([], ['state/imkr/remote-devices.json']), holders)
    devices = next(root.rglob('remote-devices.json'))
    check('the devices file is private', oct(devices.stat().st_mode & 0o777) == '0o600',
          oct(devices.stat().st_mode))
    check('no notification left the world', not notify_log.exists(),
          notify_log.read_text() if notify_log.exists() else '')
finally:
    if remote:
        remote.terminate()
        remote.wait(timeout=5)
    cli('-s', 'work', 'kill-server')
    endpoint.shutdown()
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if all(results) else 1)

"""End to end for notifications from machines the phone is not paired with: a phone pairs with
machine A only, registers a UnifiedPush endpoint (a local listener standing in for ntfy) and
keeps A's live connection open (`GET /api/events`). An agent on machine B starts asking: the
phone gets it from A, pushed and live, once, with B's name, and the pane it names opens through
A (`POST /api/read`). Two servers on A ask B; A restarts: still once. B goes away: A's own agent
still reaches the phone at once; what B had meanwhile arrives once when B is back. Machine C
runs an imkr from before (OLD_IMKR, built from the commit before): A lists it as before and asks
it nothing new. No extra ssh call: B and C are asked equally often.

The machines are three test worlds on this one; an ssh shim runs the command in the world it is
addressed to (its HOME, its runtime dir), as sshd runs it in the user's login shell.

Run: cargo build && OLD_IMKR=/path/to/old/imkr python3 tests/relay_events.py [OUT_DIR]
     (without OLD_IMKR, C runs this imkr with the relay's variable and answer taken out)

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses pointed
at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import base64, http.client, http.server, json, os, shutil, socket, subprocess, sys, tempfile
import threading, time, tomllib
from pathlib import Path

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

REPO = Path(__file__).resolve().parent.parent
IMKR = str(REPO / 'target/debug/imkr')
OLD_IMKR = os.environ.get('OLD_IMKR')
OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else None
SECRET = 'upRelayTopicE2E'

# What Claude Code shows when it asks: imkr reads this screen as "blocked".
FAKE_CLAUDE = '''#!/bin/sh
printf 'Bash command\\n  rm -rf build\\n\\nDo you want to proceed?\\n\\342\\235\\257 1. Yes\\n  2. No\\n'
read _ _ && read _ _
'''


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b'=').decode()


def hkdf(salt, ikm, info, length):
    return HKDF(hashes.SHA256(), length, salt=salt, info=info).derive(ikm)


class Device:
    """A phone's Web Push keys and their decryption (RFC 8291), not imkr's code."""

    def __init__(self):
        self.key = ec.generate_private_key(ec.SECP256R1())
        self.public = self.key.public_key().public_bytes(
            serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
        self.auth = os.urandom(16)

    def registration(self, endpoint):
        return {'endpoint': endpoint, 'p256dh': b64(self.public), 'auth': b64(self.auth)}

    def open(self, body):
        try:
            salt, id_len = body[:16], body[20]
            sender = body[21:21 + id_len]
            shared = self.key.exchange(ec.ECDH(), ec.EllipticCurvePublicKey.from_encoded_point(
                ec.SECP256R1(), sender))
            ikm = hkdf(self.auth, shared, b'WebPush: info\0' + self.public + sender, 32)
            cek = hkdf(salt, ikm, b'Content-Encoding: aes128gcm\0', 16)
            nonce = hkdf(salt, ikm, b'Content-Encoding: nonce\0', 12)
            record = AESGCM(cek).decrypt(nonce, body[21 + id_len:], None)
        except Exception:
            return None
        return record[:-1] if record.endswith(b'\x02') else None


pushed = []


class Endpoint(http.server.BaseHTTPRequestHandler):
    """The distributor's push server: records each POST."""

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        pushed.append({'path': self.path, 'body': body, 'at': time.monotonic()})
        self.send_response(201)
        self.send_header('Content-Length', '0')
        self.end_headers()

    def log_message(self, *args):
        pass


endpoint = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Endpoint)
threading.Thread(target=endpoint.serve_forever, daemon=True).start()
ENDPOINT = f'http://127.0.0.1:{endpoint.server_address[1]}/{SECRET}?up=1'

PORT = free_port()
folder = tempfile.mkdtemp(prefix='imkr-relay-')
root = Path(folder)
shims = root / 'bin'
shims.mkdir()
notify_log = root / 'notify.log'
ssh_log = root / 'ssh.log'
(shims / 'notify-send').write_text('#!/bin/sh\necho "notify-send $*" >> "$PROOF_NOTIFY_LOG"\nexit 1\n')
(shims / 'claude').write_text(FAKE_CLAUDE)
# ssh HOST COMMAND: the command in HOST's world, through its login shell, as sshd runs it. With a
# file `away-HOST` the machine is away: nothing reaches it.
(shims / 'ssh').write_text(f'''#!/usr/bin/env python3
import os, sys
args = sys.argv[1:]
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
open({str(ssh_log)!r}, 'a').write(os.environ.get('IMKR_HOSTNAME', '?') + ' ' + host + ' ' + command + '\\n')
world = os.path.join({folder!r}, host)
if not os.path.isdir(world) or os.path.exists(os.path.join({folder!r}, 'away-' + host)):
    sys.stderr.write(f'ssh: connect to host {{host}} port 22: No route to host\\n'); sys.exit(255)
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
           if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX', 'OLD_IMKR'))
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
(b / '.local/bin/imkr').symlink_to(IMKR)
if OLD_IMKR:
    (c / '.local/bin/imkr').symlink_to(OLD_IMKR)
    C_IMKR = OLD_IMKR
else:
    (c / '.local/bin/imkr').write_text(f'''#!/usr/bin/env python3
import json, os, subprocess, sys
os.environ.pop('IMKR_EVENTS_AFTER', None)
if sys.argv[1:] == ['ls', '--json']:
    out = json.loads(subprocess.run([{IMKR!r}, 'ls', '--json'], capture_output=True, text=True).stdout)
    for s in out:
        s.pop('events_at', None); s.pop('events', None)
    print(json.dumps(out)); sys.exit(0)
os.execv({IMKR!r}, [{IMKR!r}] + sys.argv[1:])
''')
    (c / '.local/bin/imkr').chmod(0o755)
    C_IMKR = str(c / '.local/bin/imkr')
for env in (env_a, env_b, env_c):
    assert shutil.which('notify-send', path=env['PATH']) == str(shims / 'notify-send')
    assert shutil.which('ssh', path=env['PATH']) == str(shims / 'ssh')
    assert shutil.which('claude', path=env['PATH']) == str(shims / 'claude')
subprocess.run(['notify-send', 'self-check'], env=env_a)
assert notify_log.read_text() == 'notify-send self-check\n'
notify_log.unlink()

results = []


def check(label, ok, detail=''):
    results.append(bool(ok))
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'))


def cli(env, *args, binary=IMKR):
    return subprocess.run([binary, *args], env=env, text=True, capture_output=True, timeout=30)


def api(path, body, token=None):
    conn = http.client.HTTPConnection('127.0.0.1', PORT, timeout=30)
    headers = {'Content-Type': 'application/json'}
    if token:
        headers['Authorization'] = 'Bearer ' + token
    conn.request('POST', path, json.dumps(body), headers)
    answer = conn.getresponse()
    return answer.status, json.loads(answer.read() or b'{}')


def until(predicate, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.2)
    return predicate()


live = []


def listen(token):
    """The app's live connection: every `notice` the stream sends, with when it came."""
    conn = socket.create_connection(('127.0.0.1', PORT))
    conn.sendall(f'GET /api/events?on=blocked,failed HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\n'
                 f'Authorization: Bearer {token}\r\n\r\n'.encode())
    buffer = b''
    while True:
        data = conn.recv(4096)
        if not data:
            return
        buffer += data
        while b'\n\n' in buffer:
            block, buffer = buffer.split(b'\n\n', 1)
            lines = block.decode().splitlines()
            if 'event: notice' in lines:
                payload = next(l[6:] for l in lines if l.startswith('data: '))
                live.append({'event': json.loads(payload), 'at': time.monotonic()})


def opened(phone):
    """Every pushed event, opened with the phone's keys."""
    return [json.loads(phone.open(p['body']) or b'{}') for p in pushed if SECRET in p['path']]


def from_machine(events, machine):
    return [e for e in events if e.get('machine') == machine]


def agent_pane(env, session):
    panes = json.loads(cli(env, '-s', session, 'list', '--json').stdout)
    return next(p['pane'] for p in panes if p.get('program') == 'claude')


def ssh_calls():
    lines = ssh_log.read_text().splitlines() if ssh_log.exists() else []
    return {host: sum(1 for l in lines if l.startswith(f'proofbox {host} ') and 'imkr ls --json' in l)
            for host in ('boxb', 'boxc')}


def taken():
    path = a / 'state/imkr/live-taken.json'
    return json.loads(path.read_text()) if path.exists() else {}


remote = None
servers_a = ['awork', 'awork2']
try:
    for env, session, binary in ((env_a, 'awork', IMKR), (env_a, 'awork2', IMKR), (env_b, 'bwork', IMKR),
                                 (env_c, 'cwork', C_IMKR)):
        r = cli(env, '-s', session, 'new', '--start', '--', 'sh', binary=binary)
        assert r.returncode == 0, r.stderr
    remote = subprocess.Popen([IMKR, 'remote'], env=env_a, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=open(root / 'remote.log', 'w'))
    assert until(lambda: socket.socket().connect_ex(('127.0.0.1', PORT)) == 0, 10), 'imkr remote'
    code = next(l for l in cli(env_a, 'remote', 'pair').stdout.splitlines()
                if 'Open on the device' in l).split('code=', 1)[1].split('&', 1)[0]
    status, paired = api('/api/pair', {'code': code, 'name': 'Proof phone'})
    token = paired.get('token')
    check('the phone pairs with A only', status == 200 and token, (status, paired))
    phone = Device()
    status, answer = api('/api/push', {**phone.registration(ENDPOINT), 'on': ['blocked', 'failed']}, token)
    check('it registers its endpoint with A', status == 200, (status, answer))
    threading.Thread(target=listen, args=(token,), daemon=True).start()

    # A finds B able to hand its events, and asks with its mark from then on; C not.
    check('A notes where B\'s events stand', until(lambda: 'boxb' in taken(), 40), taken())
    check('B is asked for its events and spools them now',
          until(lambda: (b / 'state/imkr/live-asked').exists(), 30), sorted(os.listdir(b / 'state/imkr')))
    check('C (older imkr) is never asked with the new variable',
          'boxc' not in taken() and not any(' boxc ' in l[:20] and 'IMKR_EVENTS_AFTER' in l
                                             for l in ssh_log.read_text().splitlines()
                                             if l.startswith('proofbox ')), taken())

    # Numbers: ssh calls per host over the same 20 s; B carries events, C does not.
    before = ssh_calls()
    time.sleep(20)
    after = ssh_calls()
    per_host = {h: after[h] - before[h] for h in after}
    print('     ssh calls in 20 s, two servers on A:', per_host)
    lines = ssh_log.read_text().splitlines()
    for host in ('boxb', 'boxc'):
        kinds = {}
        for l in lines:
            if l.startswith(f'proofbox {host} '):
                what = l.split('exec imkr ', 1)[-1].rstrip("'")
                kinds[what] = kinds.get(what, 0) + 1
        print(f'     all calls A made to {host}:', kinds)
    check('A asks B no more often than C: the events ride on the existing call',
          abs(per_host['boxb'] - per_host['boxc']) <= 1, per_host)

    # An agent on B asks.
    started = time.monotonic()
    r = cli(env_b, '-s', 'bwork', 'new', '--', 'claude')
    assert r.returncode == 0, r.stderr
    b_pane = agent_pane(env_b, 'bwork')
    check('B\'s waiting agent reaches the phone\'s endpoint through A',
          until(lambda: from_machine(opened(phone), 'boxb'), 40), opened(phone))
    check('and the live connection', until(lambda: from_machine([l['event'] for l in live], 'boxb'), 10), live)
    first_push = next(p for p in pushed if SECRET in p['path'])
    first_live = next(l for l in live if l['event'].get('machine') == 'boxb')
    print(f'     from B: pushed after {first_push["at"] - started:.1f} s, '
          f'live after {first_live["at"] - started:.1f} s')
    event = from_machine(opened(phone), 'boxb')[0]
    print('     opened:', json.dumps(event))
    check('it names B, its session and pane, and nothing of the screen',
          event.get('machine') == 'boxb' and event.get('host') == 'boxb' and event.get('session') == 'bwork'
          and event.get('pane') == b_pane and event.get('kind') == 'blocked' and event.get('agent') == 'claude'
          and 'rm -rf' not in json.dumps(event), event)
    check('pushed and live carry the same id: the phone shows it once',
          first_live['event'].get('id') == event.get('id') and event.get('id'), (first_live, event))
    status, screen = api('/api/read', {'host': event['host'], 'session': event['session'],
                                       'pane': event['pane']}, token)
    check('a tap opens that pane, on B, through A', status == 200
          and 'Do you want to proceed' in screen.get('text', ''), (status, screen))
    if OUT:
        OUT.mkdir(parents=True, exist_ok=True)
        (OUT / 'relayed.json').write_text(json.dumps(event, indent=2) + '\n')

    # Once: two servers on A ask B, rounds go by, then A's servers restart.
    time.sleep(12)
    check('once, though two servers on A ask B',
          len(from_machine(opened(phone), 'boxb')) == 1
          and len(from_machine([l['event'] for l in live], 'boxb')) == 1, (opened(phone), live))
    for session in servers_a:
        cli(env_a, '-s', session, 'kill-server')
    for session in servers_a:
        r = cli(env_a, '-s', session, 'new', '--start', '--new', '--', 'sh')
        assert r.returncode == 0, r.stderr
    time.sleep(15)
    check('once, also after A\'s servers restarted',
          len(from_machine(opened(phone), 'boxb')) == 1
          and len(from_machine([l['event'] for l in live], 'boxb')) == 1, (opened(phone), live))

    # B away: A's own agent still reaches the phone at once; B's meanwhile comes once on return.
    away = root / 'away-boxb'
    away.touch()
    time.sleep(6)
    started = time.monotonic()
    r = cli(env_a, '-s', 'awork', 'new', '--', 'claude')
    assert r.returncode == 0, r.stderr
    check('B away: A\'s own agent reaches the phone',
          until(lambda: from_machine(opened(phone), 'proofbox'), 20), opened(phone))
    own = next(p for p in pushed if SECRET in p['path'] and
               json.loads(phone.open(p['body']) or b'{}').get('machine') == 'proofbox')
    print(f'     A\'s own while B is away: pushed after {own["at"] - started:.1f} s')
    check('B away: in time', own['at'] - started < 10, own['at'] - started)
    r = cli(env_b, '-s', 'bwork', 'new', '--', 'claude')
    assert r.returncode == 0, r.stderr
    time.sleep(10)
    check('nothing of B\'s while it is away', len(from_machine(opened(phone), 'boxb')) == 1, opened(phone))
    away.unlink()
    check('B back: what it had meanwhile arrives',
          until(lambda: len(from_machine(opened(phone), 'boxb')) >= 2, 40), opened(phone))
    time.sleep(12)
    check('and once, pushed and live',
          len(from_machine(opened(phone), 'boxb')) == 2
          and len(from_machine([l['event'] for l in live], 'boxb')) == 2, (opened(phone), live))

    # C: an older imkr. Listed as before; its agent rings on C (its own settings), not through A.
    r = cli(env_c, '-s', 'cwork', 'new', '--', 'claude', binary=C_IMKR)
    assert r.returncode == 0, r.stderr
    time.sleep(12)
    state = json.loads(cli(env_a, 'remote', 'state').stdout)
    c_host = next((h for h in state.get('hosts', []) if h['host'] == 'boxc'), {})
    check('C (older imkr) is listed as before', any(s['name'] == 'cwork' for s in c_host.get('sessions', []))
          and not c_host.get('problem'), c_host)
    check('nothing comes from C, nothing breaks', not from_machine(opened(phone), 'boxc'), opened(phone))
    check('the app\'s state carries no events', '"events' not in json.dumps(state), json.dumps(state)[:400])

    logs = [p for p in a.rglob('*.log')] + [root / 'remote.log']
    text = '\n'.join(p.read_text(errors='replace') for p in logs if p.exists())
    check('the endpoint is nowhere in a log or on a command line', SECRET not in text
          and SECRET not in ssh_log.read_text(), text[-1500:])
    check('no notification left the worlds', not notify_log.exists(),
          notify_log.read_text() if notify_log.exists() else '')
finally:
    if remote:
        remote.terminate()
        remote.wait(timeout=5)
    for env, session, binary in ((env_a, 'awork', IMKR), (env_a, 'awork2', IMKR), (env_b, 'bwork', IMKR),
                                 (env_c, 'cwork', C_IMKR)):
        cli(env, '-s', session, 'kill-server', binary=binary)
    endpoint.shutdown()
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if all(results) else 1)

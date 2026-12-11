"""End to end for notifications to a paired phone: in a test world, `imkr remote` serves on
loopback, a device pairs over the apps' API (`POST /api/pair`) and gives its UnifiedPush
endpoint and Web Push keys (`POST /api/push`); the endpoint is a local HTTP listener standing
in for ntfy. An agent in that world starts asking (a fake `claude` printing Claude Code's
permission prompt): the listener gets the event encrypted for the device (RFC 8291), which
opens here with Python's `cryptography`, not imkr's code. A second device's endpoint answers
500: the server's log names its host, not its address. When the phone unpairs the way the app
does (`"endpoint": null`) its push data is gone at once and the next waiting agent posts
nothing to it; `imkr remote forget` drops the other's. Nowhere in the world but the private
devices file holds an endpoint or a device's auth secret.

Run: cargo build && python3 tests/push_device.py [OUT_DIR]   (OUT_DIR keeps what arrived)

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses
pointed at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import base64, http.server, json, os, shutil, socket, subprocess, sys, tempfile, threading, time
import tomllib, urllib.request
from pathlib import Path

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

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


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b'=').decode()


def hkdf(salt, ikm, info, length):
    return HKDF(hashes.SHA256(), length, salt=salt, info=info).derive(ikm)


class Device:
    """A phone's Web Push keys, as the UnifiedPush connector makes them, and its decryption."""

    def __init__(self):
        self.key = ec.generate_private_key(ec.SECP256R1())
        self.public = self.key.public_key().public_bytes(
            serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
        self.auth = os.urandom(16)

    def registration(self, endpoint):
        return {'endpoint': endpoint, 'p256dh': b64(self.public), 'auth': b64(self.auth)}

    def open(self, body):
        """RFC 8291 / 8188: one aes128gcm record; None if it does not open."""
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


PORT = free_port()
received = []


class Endpoint(http.server.BaseHTTPRequestHandler):
    """The distributor's push server: records each POST, refuses the failing topic."""

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        received.append({'path': self.path, 'body': body, 'headers': dict(self.headers)})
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


def secret_holders(*secrets):
    """Every file in the world whose bytes hold one of `secrets`."""
    found = []
    for path in root.rglob('*'):
        if path.is_file() and path != claude:
            data = path.read_bytes()
            if any(secret.encode() in data for secret in secrets):
                found.append(str(path.relative_to(root)))
    return sorted(found)


remote = None
try:
    r = cli('-s', 'work', 'new', '--start', '--', 'sh', '-c', 'echo READY; exec cat')
    assert r.returncode == 0, r.stderr
    remote = subprocess.Popen([IMKR, 'remote'], env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=open(root / 'remote.log', 'w'))
    assert until(lambda: socket.socket().connect_ex(('127.0.0.1', PORT)) == 0, 10), 'imkr remote'

    phone, tablet = Device(), Device()
    phone_token = pair('Pixel push')
    status, answer = api('/api/push', {**phone.registration(ENDPOINT), 'on': ['blocked', 'failed']},
                         phone_token)
    check('the phone registers its endpoint and keys',
          status == 200 and answer == {'on': ['blocked', 'failed']}, (status, answer))
    tablet_token = pair('Tablet push')
    status, _ = api('/api/push', tablet.registration(FAILING_ENDPOINT), tablet_token)
    check('a second device registers one that fails', status == 200, status)
    status, _ = api('/api/push', tablet.registration('http://127.0.0.1:1/x'), '00' * 32)
    check('a stranger cannot register', status == 401, status)
    status, answer = api('/api/push', {'endpoint': ENDPOINT}, phone_token)
    check('an endpoint without keys is refused', status == 400 and 'Web Push keys' in str(answer),
          (status, answer))
    status, answer = api('/api/push', phone.registration('http://push.example/upTopic'), phone_token)
    check('plain http outside loopback and the VPN is refused',
          status == 400 and 'must be an https address' in str(answer), (status, answer))

    r = cli('-s', 'work', 'new', '--', str(claude))
    assert r.returncode == 0, r.stderr
    check('the waiting agent reaches the phone\'s endpoint',
          until(lambda: any(SECRET in p['path'] for p in received), 30), received)
    got = next((p for p in received if SECRET in p['path']),
               {'path': '', 'body': b'', 'headers': {}})
    headers = got['headers']
    check('it goes as Web Push: aes128gcm, a day to live, urgent',
          headers.get('Content-Encoding') == 'aes128gcm' and headers.get('TTL') == '86400'
          and headers.get('Urgency') == 'high', headers)
    check('nothing of it is readable on the way', MACHINE.encode() not in got['body']
          and b'claude' not in got['body'], got['body'][:80])
    opened = phone.open(got['body'])
    check('it opens with the phone\'s keys, and only with them',
          opened is not None and tablet.open(got['body']) is None, opened)
    event = json.loads(opened or b'{}')
    print('     received at', got['path'].replace(SECRET, '<endpoint>'), ':',
          len(got['body']), 'bytes, opened:', (opened or b'').decode())
    panes = json.loads(cli('-s', 'work', 'list', '--json').stdout)
    agent_pane = next(p['pane'] for p in panes if p.get('program') == 'claude')
    check('it says who, where, and nothing of the screen',
          event == {'v': 1, 'kind': 'blocked', 'machine': MACHINE, 'session': 'work',
                    'pane': agent_pane, 'window': event.get('window'), 'agent': 'claude',
                    'text': 'needs you', 'id': event.get('id')}
          and isinstance(event.get('id'), int) and event['id'] > 0
          and b'rm -rf' not in (opened or b''), event)
    check('the failing endpoint was tried too', until(lambda: any(FAILING in p['path'] for p in received), 15),
          received)
    # While both devices are registered: only the private devices file knows them.
    holders = secret_holders(SECRET, FAILING, b64(phone.auth), b64(tablet.auth))
    check('no file but the private devices file holds an endpoint or auth secret',
          holders == ['state/imkr/remote-devices.json'], holders)
    if OUT:
        OUT.mkdir(parents=True, exist_ok=True)
        (OUT / 'received.json').write_bytes((opened or b'') + b'\n')

    # Unpairing in the app: it tells the machine to stop, then forgets the pairing.
    status, answer = api('/api/push', {'endpoint': None}, phone_token)
    devices = next(root.rglob('remote-devices.json'))
    check('unpaired in the app, the machine drops the phone\'s push data at once',
          status == 200 and SECRET not in devices.read_text()
          and b64(phone.auth) not in devices.read_text(), (status, answer))
    before = len([p for p in received if SECRET in p['path']])
    r = cli('-s', 'work', 'new', '--', str(claude))
    assert r.returncode == 0, r.stderr
    # The tablet's endpoint still hears of it: the second agent did go blocked.
    tablet_before = len([p for p in received if FAILING in p['path']])
    until(lambda: len([p for p in received if FAILING in p['path']]) > tablet_before, 30)
    time.sleep(2)
    check('after that, the phone hears nothing (the other device did)',
          len([p for p in received if SECRET in p['path']]) == before
          and len([p for p in received if FAILING in p['path']]) > tablet_before, received)
    r = cli('remote', 'forget', 'Tablet push')
    check('forget drops the tablet and its push data', r.returncode == 0
          and FAILING not in devices.read_text(), r.stdout + r.stderr)

    server_logs = [p for p in runtime.rglob('*.log')] + [root / 'remote.log']
    text = '\n'.join(p.read_text(errors='replace') for p in server_logs if p.exists())
    check('the server\'s log says the push failed, by host', 'push to 127.0.0.1' in text, text[-2000:])
    check('the remote log notes the endpoints by host', 'takes blocked,failed by 127.0.0.1' in text, text[-2000:])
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

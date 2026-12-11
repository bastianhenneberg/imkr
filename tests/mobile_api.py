"""End to end for the apps' way into `imkr remote`: in a test world, `imkr remote` serves the
page on loopback and the apps' API over TLS on a port of its own, `imkr remote pair` opens a
code, and the core of the apps (mobile/core, its `examples/e2e.rs`) pairs over TLS with the
link's certificate pinned, reads the state, types into a pane; the pane then shows the text,
the core reads it back, and the user's Ctrl-C (which an agent may not type) stops the program
in it. Another certificate pinned is refused; a pairing from before TLS moves to it.

Run: cargo build && cargo build -p imkr-mobile --example e2e && python3 tests/mobile_api.py
     [OUT_DIR]   (OUT_DIR keeps `imkr remote state` of the world, the shape the core reads)

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses
pointed at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import hashlib, json, os, shutil, socket, ssl, stat, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
IMKR = str(REPO / 'target/debug/imkr')
E2E = str(REPO / 'target/debug/examples/e2e')
OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else None
MACHINE = 'proofbox'

def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]

PORT = free_port()
TLS_PORT = free_port()

folder = tempfile.mkdtemp(prefix='imkr-mobile-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nremote = false\n'
                  f'remote_listen = "127.0.0.1:{PORT}"\nbrain_inbox = false\n'
                  f'remote_tls_listen = "127.0.0.1:{TLS_PORT}"\n'
                  'revive_sessions = false\nrevive_at_boot = false\n'
                  # A machine ssh never reaches (the shim fails): the state lists it as off.
                  'hosts = ["offbox"]\n')
notify_log = root / 'notify.log'
ssh_log = root / 'ssh.log'
for shim, log in (('notify-send', 'PROOF_NOTIFY_LOG'), ('ssh', 'PROOF_SSH_LOG')):
    path = root / 'bin' / shim
    path.write_text(f'#!/bin/sh\necho "{shim} $*" >> "${log}"\nexit 1\n')
    path.chmod(0o755)
runtime = root / 'run'
runtime.mkdir(mode=0o700)
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
           XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
           IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
           PROOF_NOTIFY_LOG=str(notify_log), PROOF_SSH_LOG=str(ssh_log), PATH=str(root / 'bin') + ':' + os.environ['PATH'],
           DBUS_SESSION_BUS_ADDRESS='unix:path=' + folder + '/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + folder + '/no-system-bus')
assert tomllib.loads(config.read_text())['notifications'] == 'off'
assert shutil.which('notify-send', path=env['PATH']) == str(root / 'bin' / 'notify-send')
assert shutil.which('ssh', path=env['PATH']) == str(root / 'bin' / 'ssh')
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

remote = None
try:
    r = cli('-s', 'work', 'new', '--start', '--', 'sh', '-c', 'echo READY; exec cat')
    assert r.returncode == 0, r.stderr
    remote = subprocess.Popen([IMKR, 'remote'], env=env, stdin=subprocess.DEVNULL,
                           stdout=open(root / 'remote.out', 'w'), stderr=open(root / 'remote.log', 'w'))
    for _ in range(50):
        try:
            socket.create_connection(('127.0.0.1', PORT), timeout=0.2).close()
            socket.create_connection(('127.0.0.1', TLS_PORT), timeout=0.2).close()
            break
        except OSError:
            time.sleep(0.1)
    # `imkr remote` with no device paired yet opens a code itself: pair asks anew.
    r = cli('remote', 'pair')
    link = next(l.split('device: ', 1)[1] for l in r.stdout.splitlines() if 'Open on the device' in l)
    check('pairing link on loopback', link.startswith(f'http://127.0.0.1:{PORT}/pair?code='), r.stdout)
    pem = root / 'state' / 'imkr' / 'remote-tls.pem'
    cert_pem = pem.read_text().split('-----END CERTIFICATE-----')[0] + '-----END CERTIFICATE-----\n'
    fingerprint = hashlib.sha256(ssl.PEM_cert_to_DER_cert(cert_pem)).hexdigest()
    check('the link carries the TLS port and the certificate\'s SHA-256',
          link.endswith(f'&tls=127.0.0.1:{TLS_PORT}&fp={fingerprint}'), link)
    check('the certificate file is private (0600)', stat.S_IMODE(pem.stat().st_mode) == 0o600,
          oct(pem.stat().st_mode))
    shown = ':'.join(fingerprint[i:i + 2] for i in range(0, 64, 2)).upper()
    check('imkr remote pair shows the fingerprint', shown in r.stdout, r.stdout)
    # The TLS port is no second page: a browser stays on plain HTTP.
    tls = ssl.create_default_context(cadata=cert_pem)
    tls.check_hostname = False
    with socket.create_connection(('127.0.0.1', TLS_PORT)) as raw, \
            tls.wrap_socket(raw) as conn:
        conn.sendall(b'GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n')
        answer = b''
        while chunk := conn.recv(4096):
            answer += chunk
        check('over TLS: TLS 1.3, and no page', conn.version() == 'TLSv1.3'
              and answer.startswith(b'HTTP/1.1 404'), (conn.version(), answer[:80]))
    if OUT:
        OUT.mkdir(parents=True, exist_ok=True)
        (OUT / 'state.json').write_text(cli('remote', 'state').stdout)

    # Ctrl-C is the user's: an agent's `send --key ctrl-c` types nothing.
    cat_pane = next(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                    if s['name'] == 'work' for p in s['all_panes'] if p['program'] == 'cat')
    r = cli('-s', 'work', 'send', '--pane', str(cat_pane), '--key', 'ctrl-c')
    check('an agent cannot type ctrl-c', r.returncode != 0 and 'is no key imkr types' in r.stderr,
          r.stdout + r.stderr)

    text = 'hello from the core 7319'
    r = subprocess.run([E2E, link, 'work', 'cat', text, IMKR], env=env, text=True, capture_output=True,
                       timeout=90)
    steps = {s['step']: s for s in map(json.loads, r.stdout.splitlines())}
    check('core ran through', r.returncode == 0, r.stdout + r.stderr)
    paired = steps.get('paired', {})
    check('paired: token, name, machine', paired.get('token_len') == 64
          and paired.get('name') == 'Pixel e2e' and paired.get('machine') == MACHINE, paired)
    check('paired over TLS, the certificate kept', paired.get('port') == TLS_PORT
          and paired.get('fingerprint') == fingerprint, paired)
    devices = cli('remote', 'devices').stdout
    check('the machine lists the device', 'Pixel e2e' in devices, devices)
    again = steps.get('pair again', {})
    check('the code is good once: WrongCode', again.get('wrong_code') is True, again)
    state = steps.get('state', {})
    check('state: machine and session', state.get('machine') == MACHINE
          and 'work' in state.get('sessions', []) and state.get('panes'), state)
    check('the state names the device as the machine knows it', state.get('device') == 'Pixel e2e', state)
    check('sent', 'sent' in steps, steps)
    # The machine that does not answer is there, said to be off (once a session asked it).
    offbox = {}
    for _ in range(100):
        hosts = json.loads(cli('remote', 'state').stdout).get('hosts', [])
        offbox = next((h for h in hosts if h['host'] == 'offbox'), {})
        if offbox:
            break
        time.sleep(0.2)
    check('a machine that does not answer is listed as offline', offbox.get('problem') == 'offline'
          and offbox.get('sessions') == [], offbox)
    machines = state.get('machines', [])
    check('the core groups by machine, this one first', machines[:1] == [{'name': MACHINE, 'problem': None}],
          machines)
    check('a stranger\'s token: NotPaired', steps.get('stranger', {}).get('not_paired') is True,
          steps.get('stranger'))
    wrong = steps.get('wrong certificate', {})
    check('another certificate pinned: WrongCertificate', wrong.get('refused') is True, wrong)
    moved = steps.get('upgrade', {})
    check('a pairing from before TLS moves to it: same certificate, TLS port',
          moved.get('plain_state') == MACHINE and moved.get('port') == TLS_PORT
          and moved.get('same_as_link') is True and moved.get('tls_state') == MACHINE
          and moved.get('again') is False, moved)
    # Read back through the core (`Request::Read` on the pane, before Ctrl-C ends it): once
    # as typed (the terminal echoes it), once from `cat` — so Enter arrived too.
    screen = steps.get('read', {}).get('screen', '')
    check('the core reads the pane: the text, and Enter reached it', screen.count(text) >= 2,
          screen)
    if OUT:
        (OUT / 'pane.txt').write_text(screen)
        (OUT / 'e2e.jsonl').write_text(r.stdout)
    # Live: `imkr push test` (another process) reaches the core over TLS through
    # `imkr remote`, at once; one sent while it was away comes after, once.
    live = steps.get('live', {})
    check('live: connected, a test arrives, stop ends it', live.get('connected') is True
          and live.get('test') is True and isinstance(live.get('id'), int)
          and live.get('stopped') is True and 'live: handed' in live.get('push_test', ''), live)
    back = steps.get('live back', {})
    check('live: back with the last id, the missed event comes once',
          back.get('at') == live.get('id') and isinstance(back.get('missed'), int)
          and back.get('missed') > live.get('id', 0) and back.get('again_at') == back.get('missed')
          and isinstance(back.get('next'), int) and back.get('next') > back.get('missed'), back)
    check('live: a newer connection of the device ends the older', back.get('older_lost') is True, back)
    spool = [json.loads(l) for l in (root / 'state/imkr/live-events.jsonl').read_text().splitlines()]
    check('the live spool holds who and where, nothing of a screen',
          len(spool) == 3 and all(set(e['device']) <= {'v', 'kind', 'machine', 'session', 'pane',
                                                       'window', 'agent', 'text', 'id'} for e in spool),
          spool)
    if OUT:
        (OUT / 'live-events.jsonl').write_text((root / 'state/imkr/live-events.jsonl').read_text())
    check('the user\'s ctrl-c was taken', 'ctrl-c' in steps, steps)
    still = True
    for _ in range(30):
        sessions = json.loads(cli('remote', 'state').stdout)['sessions']
        still = any(p['pane'] == cat_pane for s in sessions if s['name'] == 'work'
                    for p in s.get('all_panes', []))
        if not still:
            break
        time.sleep(0.2)
    check('ctrl-c stopped cat: its pane is gone', not still, sessions)
    if OUT:
        (OUT / 'pane.txt').write_text(screen)
        (OUT / 'e2e.jsonl').write_text(r.stdout)
    log = (root / 'remote.log').read_text()
    check('the remote log notes the pairing', 'paired device Pixel e2e' in log, log)
    said = (root / 'remote.out').read_text()
    check('imkr remote says where the apps reach it over TLS, and the certificate',
          f'TLS on 127.0.0.1:{TLS_PORT}, certificate SHA-256 {shown}' in said, said)
    # Restarted, it shows the same certificate: paired phones keep working.
    remote.terminate()
    remote.wait(timeout=5)
    remote = subprocess.Popen([IMKR, 'remote'], env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    seen = None
    for _ in range(50):
        try:
            with socket.create_connection(('127.0.0.1', TLS_PORT), timeout=0.5) as raw, \
                    tls.wrap_socket(raw) as conn:
                seen = hashlib.sha256(conn.getpeercert(binary_form=True)).hexdigest()
            break
        except OSError:
            time.sleep(0.1)
    check('after a restart the same certificate', seen == fingerprint, (seen, fingerprint))
    # The TLS port taken by something else: the page is served all the same.
    remote.terminate()
    remote.wait(timeout=5)
    with socket.socket() as squatter:
        squatter.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        squatter.bind(('127.0.0.1', TLS_PORT))
        squatter.listen()
        remote = subprocess.Popen([IMKR, 'remote'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=subprocess.DEVNULL, stderr=open(root / 'remote2.log', 'w'))
        page = b''
        for _ in range(50):
            try:
                with socket.create_connection(('127.0.0.1', PORT), timeout=0.5) as conn:
                    conn.sendall(b'GET /manifest.json HTTP/1.1\r\nHost: x\r\n\r\n')
                    page = conn.recv(64)
                break
            except OSError:
                time.sleep(0.1)
        said = (root / 'remote2.log').read_text()
        check('with the TLS port taken the page is still served, and the log says why',
              page.startswith(b'HTTP/1.1 200') and "the apps' TLS port is off" in said, (page, said))
    check('no notification left the world', not notify_log.exists(),
          notify_log.read_text() if notify_log.exists() else '')
    asked = ssh_log.read_text().splitlines() if ssh_log.exists() else []
    check('ssh only tried offbox, through the shim', asked and all('offbox' in l for l in asked), asked)
finally:
    if remote:
        remote.terminate()
        remote.wait(timeout=5)
    cli('-s', 'work', 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if all(results) else 1)

"""End to end for the apps' way into `imkr remote`: in a test world, `imkr remote` serves the
page on loopback and the apps' API over TLS on a port of its own, `imkr remote pair` opens a
code, and the core of the apps (mobile/core, its `examples/e2e.rs`) pairs over TLS with the
link's certificate pinned, reads the state, types into a pane; the pane then shows the text,
the core reads it back, and the user's Ctrl-C (which an agent may not type) stops the program
in it. Another certificate pinned is refused; a pairing from before TLS moves to it. A phone
reading a pane with its own size gives the pane that size until it leaves or its lease runs out.
The core dictates: its recording goes over TLS to `imkr remote`, on to a fake speech-to-text
service (`[transcribe]`), and the text comes back. The core watches the sessions live and
sees one it starts come as a change. The core marks a session "later at the
computer" and puts a note on a pane's notepad; `imkr ls` shows the mark, `imkr note` the note
and the API the terminal's; a note handed over is typed in only once the agent is idle.

Run: cargo build && cargo build -p imkr-mobile --example e2e && python3 tests/mobile_api.py
     [OUT_DIR]   (OUT_DIR keeps `imkr remote state` of the world, the shape the core reads)

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses
pointed at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*.
"""
import fcntl, hashlib, http.client, json, pty, re, signal, struct, termios, threading, os, shutil, socket, ssl, stat, subprocess, sys, tempfile, time, tomllib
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

# A speech-to-text service in the form of a FastAPI Whisper service: what it got, and the
# text it hears in everything.
import http.server
heard = []
class FakeSpeech(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        heard.append((self.path, self.headers.get('Content-Type', ''), body))
        answer = json.dumps({'text': 'Der Keeper soll die Pane rebasen.', 'language': 'de',
                             'duration': 1.0}).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)
    def log_message(self, *args):
        pass
speech = http.server.HTTPServer(('127.0.0.1', 0), FakeSpeech)
threading.Thread(target=speech.serve_forever, daemon=True).start()

def form_field(body, name):
    """The value of form field NAME in a multipart BODY."""
    at = body.find(f'name="{name}"'.encode())
    if at < 0:
        return None
    start = body.index(b'\r\n\r\n', at) + 4
    return body[start:body.index(b'\r\n--', start)]

folder = tempfile.mkdtemp(prefix='imkr-mobile-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nremote = false\n'
                  f'remote_listen = "127.0.0.1:{PORT}"\nbrain_inbox = false\n'
                  f'remote_tls_listen = "127.0.0.1:{TLS_PORT}"\n'
                  'revive_sessions = false\nrevive_at_boot = false\n'
                  # A machine ssh never reaches (the shim fails): the state lists it as off.
                  'hosts = ["offbox"]\n'
                  '[transcribe]\n'
                  f'url = "http://127.0.0.1:{speech.server_port}/transcribe"\n'
                  'api = "whisper-service"\nlanguage = "de"\n')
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
    # A third pane in window 1: the state says where each sits.
    r = cli('-s', 'work', 'new', '--window', '1', '--', 'sh')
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
    # Ctrl-L, the app's Clear key, is the user's as well.
    r = cli('-s', 'work', 'send', '--pane', str(cat_pane), '--key', 'ctrl-l')
    check('an agent cannot type ctrl-l', r.returncode != 0 and 'is no key imkr types' in r.stderr,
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
    # Where each pane sits in its window comes along (the phone draws the layout small):
    # the three panes of window 1 side by side from its top left, none over another.
    split = [p for p in state.get('panes') or [] if p.get('window') == 1]
    rects = sorted(p.get('rect') or [0, 0, 0, 0] for p in split)
    check('the core gets each pane\'s place in its window: window 1 in three, side by side',
          len(rects) == 3 and all(r[2] > 0 and r[3] > 0 and r[1] == 0 for r in rects)
          and rects[0][0] == 0 and all(a[0] + a[2] <= b[0] for a, b in zip(rects, rects[1:]))
          and len({r[3] for r in rects}) == 1, split)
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
    # as typed (the terminal echoes it), once from `cat` — so Enter arrived too. The core reads
    # the rows as the pane shows them (`as_shown`): a line wider than the pane comes in rows.
    screen = steps.get('read', {}).get('screen', '')
    check('the core reads the pane: the text, and Enter reached it',
          screen.replace('\n', '').count(text) >= 2, screen)
    watched = steps.get('watch', {})
    check('the core watches the pane over TLS: the whole screen first, stop ends it',
          watched.get('screen', '').replace('\n', '').count(text) >= 2
          and watched.get('stopped') is True, watched)
    # Typed straight in: Backspace (DEL) took the x back before Enter, so the echoed
    # line and cat's repeat of it are both without it.
    direct = steps.get('direct', {}).get('screen', '')
    check('typed straight in: Backspace deletes, Enter sends the line',
          [line.rstrip() for line in direct.splitlines()].count('bs-ok-') >= 2 and 'bs-ok-x' not in direct,
          direct)
    cleared = steps.get('ctrl-l', {}).get('screen', '')
    check('the user\'s ctrl-l reached the pane as form feed (cat echoes ^L)',
          'ff-ok^L' in [line.rstrip() for line in cleared.splitlines()], cleared)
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
          len(spool) == 4 and all(set(e['device']) <= {'v', 'kind', 'machine', 'session', 'pane',
                                                       'window', 'agent', 'text', 'id', 'question'}
                                  for e in spool)
          and spool[-1]['device']['text'] == 'asks F1',
          spool)
    if OUT:
        (OUT / 'live-events.jsonl').write_text((root / 'state/imkr/live-events.jsonl').read_text())
    wheel = steps.get('scroll', {})
    check('the core turns the wheel over TLS: cat does not take the mouse, nothing sent',
          wheel.get('ok') is True and wheel.get('scrolled') is False, wheel)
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
    asked = steps.get('questions', {})
    check('a keeper\'s question arrives live by its number, without its text',
          asked.get('connected') is True and asked.get('kind_question') is True
          and asked.get('added') == f"F{asked.get('id')}" and asked.get('notice_text') == f"asks F{asked.get('id')}",
          asked)
    check('the core reads the question and its recommendation from the board over TLS',
          asked.get('text_matches') is True and asked.get('recommend') == 'keep it', asked)
    check('the core answers it word for word, from the device; a second answer is refused',
          asked.get('answered') is True and asked.get('again_refused') is True
          and asked.get('answer_kept') is True and asked.get('answered_by') == 'Pixel e2e', asked)
    board = json.loads(cli('-s', 'work', 'question', 'ls', '--all', '--json').stdout)
    check('the answer is on the board as from the terminal, with where it came from',
          board and board[-1].get('state') == 'answered'
          and board[-1].get('answer') == 'Keep it; "until" Friday,\nthen delete it.'
          and board[-1].get('answered_by') == 'Pixel e2e', board)
    log = (root / 'remote.log').read_text()
    check('the remote log notes the pairing', 'paired device Pixel e2e' in log, log)
    dictated = steps.get('dictate', {})
    check('dictation: the machine offers it, the text comes back over TLS',
          dictated.get('on') is True and dictated.get('text') == 'Der Keeper soll die Pane rebasen.',
          dictated)
    path, kind, form = heard[0] if len(heard) == 1 else ('', '', b'')
    wav = form_field(form, 'audio') or b''
    check('the service got the recording as WAV, 16 kHz mono, one second, and the language',
          path == '/transcribe' and kind.startswith('multipart/form-data; boundary=')
          and wav[:4] == b'RIFF' and wav[8:12] == b'WAVE' and len(wav) == 44 + 32000
          and struct.unpack('<HHI', wav[20:28]) == (1, 1, 16000)
          and form_field(form, 'language') == b'de', (len(heard), path, kind, wav[:44]))
    check('the remote log says how much was dictated, never what',
          'dictated 31 kB in ' in log and 'rebasen' not in log, log)

    # The phone's own size: a second device, paired over loopback, reads a pane that says its
    # size whenever it changes (SIGWINCH), as Claude Code redraws then.
    code = next(l for l in cli('remote', 'pair').stdout.splitlines()
                if 'Open on the device' in l).split('code=', 1)[1].split('&', 1)[0]
    def api(path, body, token=None):
        conn = http.client.HTTPConnection('127.0.0.1', PORT, timeout=30)
        headers = {'Content-Type': 'application/json'}
        if token:
            headers['Authorization'] = 'Bearer ' + token
        conn.request('POST', path, json.dumps(body), headers)
        answer = conn.getresponse()
        return answer.status, json.loads(answer.read() or b'{}')
    status, paired = api('/api/pair', {'code': code, 'name': 'Proof phone'})
    token = paired.get('token')
    check('a second device pairs', status == 200 and token, (status, paired))
    # The board over plain HTTP, as an app paired before TLS reaches it.
    cli('-s', 'work', 'question', 'add', 'May the bee push?')
    status, board = api('/api/questions', {'session': 'work'}, token)
    plain_id = next((q['id'] for q in board.get('open', []) if q['text'] == 'May the bee push?'), None)
    check('plain HTTP: the open questions and the last answers', status == 200 and plain_id
          and any(q.get('answered_by') == 'Pixel e2e' for q in board.get('answered', [])), (status, board))
    status, _ = api('/api/questions', {'session': 'work'})
    check('plain HTTP: no board for a stranger', status == 401, status)
    status, _ = api('/api/answer', {'session': 'work', 'id': plain_id, 'text': 'x'})
    check('plain HTTP: no answer from a stranger', status == 401, status)
    status, done = api('/api/answer', {'session': 'work', 'id': plain_id, 'text': 'Yes, push.'}, token)
    listed = cli('-s', 'work', 'question', 'ls', '--all').stdout
    check('plain HTTP: answered, the board says by whom', status == 200
          and 'answer (from Proof phone): Yes, push.' in listed, (status, done, listed))
    status, _ = api('/api/answer', {'session': 'work', 'id': plain_id, 'text': 'No.'}, token)
    check('plain HTTP: answered once', status == 409, status)
    status, _ = api('/api/questions', {'session': 'work', 'host': 'offbox'}, token)
    check('plain HTTP: a machine that does not answer is a problem', status == 409, status)
    # What a keeper answered: read, and replied to where no keeper is.
    cli('-s', 'work', 'answer', 'add', '--q', 'Which map?', '**Leaflet**.')
    status, got = api('/api/answers', {'session': 'work'}, token)
    kept = next((a for a in got.get('answers', []) if a['text'] == '**Leaflet**.'), {})
    check('plain HTTP: the keeper\'s answers with the question', status == 200
          and kept.get('question') == 'Which map?', (status, got))
    status, _ = api('/api/answers', {'session': 'work'})
    check('plain HTTP: no answers for a stranger', status == 401, status)
    status, _ = api('/api/reply', {'session': 'work', 'id': kept.get('id'), 'text': 'x'})
    check('plain HTTP: no reply from a stranger', status == 401, status)
    status, said = api('/api/reply', {'session': 'work', 'id': 99, 'text': 'x'}, token)
    check('plain HTTP: no reply to an answer that is not there', status == 409, (status, said))
    r = cli('-s', 'work', 'new', '--', 'sh', '-c',
            "stty size; trap 'stty size' WINCH; while :; do sleep 0.1; done")
    check('a pane that says its size', r.returncode == 0, r.stdout + r.stderr)
    sized = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                if s['name'] == 'work' for p in s['all_panes'])
    where = {'session': 'work', 'pane': sized}
    def seen():
        text = cli('-s', 'work', 'read', '--pane', str(sized)).stdout
        sizes = re.findall(r'^(\d+) (\d+)$', text, re.M)
        return sizes[-1] if sizes else None
    def settles(want, within=5):
        end = time.time() + within
        while time.time() < end and seen() != want:
            time.sleep(0.1)
        return seen()
    own = settles('never', 2)
    check('the pane has a size of its own', own is not None,
          cli('-s', 'work', 'read', '--pane', str(sized)).stdout)
    status, read = api('/api/read', {**where, 'lines': 50, 'fit': {'cols': 48, 'rows': 20}}, token)
    check('read with the phone\'s size', status == 200 and 'text' in read, (status, read))
    check('the pane takes the phone\'s size', settles(('20', '48')) == ('20', '48'), seen())
    time.sleep(1.5)
    check('the layout leaves it at that size (many loop turns later)', seen() == ('20', '48'), seen())
    status, read = api('/api/release', where, token)
    check('released', status == 200, (status, read))
    check('released: the pane has its own size again', settles(own) == own, (seen(), own))
    api('/api/read', {**where, 'fit': {'cols': 60, 'rows': 15}}, token)
    check('held again', settles(('15', '60')) == ('15', '60'), seen())
    # The phone vanishes without a word: 12 s lease, the loop looks at least every 0.5 s.
    time.sleep(11)
    check('still held just before the lease runs out', seen() == ('15', '60'), seen())
    check('the lease ran out: its own size again', settles(own, 4) == own, (seen(), own))
    status, _ = api('/api/read', {**where, 'fit': {'cols': 48, 'rows': 20}})
    check('no size for a stranger', status == 401 and settles(('20', '48'), 1) == own, (status, seen()))
    r = cli('-s', 'work', 'read', '--pane', str(sized), '--fit', '50x22', '--holder', 'cli')
    check('imkr read --fit, as imkr remote asks another machine', r.returncode == 0
          and settles(('22', '50')) == ('22', '50'), (r.stderr, seen()))
    r = cli('-s', 'work', 'read', '--pane', str(sized), '--fit', 'off', '--holder', 'cli')
    check('imkr read --fit off gives it back', r.returncode == 0 and settles(own) == own,
          (r.stderr, seen()))
    status, _ = api('/api/release', where)
    check('no release for a stranger', status == 401, status)

    # Later at the computer: the core marked `work` from the device; every list sees it until
    # it is taken off.
    marked = steps.get('later', {})
    check('later: the core marks the session, the state names the device',
          marked.get('marked') is True and marked.get('by') == 'Pixel e2e'
          and (marked.get('at') or 0) > 1_700_000_000, marked)
    def work_later():
        return next(s for s in json.loads(cli('remote', 'state').stdout)['sessions']
                    if s['name'] == 'work').get('later')
    listed = cli('ls').stdout
    check('later: imkr ls shows ◷ at the session', re.search(r'◷ work\b', listed), listed)
    r = cli('-s', 'work', 'later', '--clear')
    listed = cli('ls').stdout
    check('later: imkr later --clear takes it off', r.returncode == 0 and '◷' not in listed
          and work_later() is None, (r.stdout + r.stderr, listed))
    status, _ = api('/api/later', {'session': 'work', 'set': True})
    check('later: not for a stranger', status == 401 and work_later() is None, status)
    status, _ = api('/api/later', {'session': 'work', 'set': True}, token)
    check('later over plain HTTP: the state names the second device', status == 200
          and (work_later() or {}).get('by') == 'Proof phone', (status, work_later()))
    r = cli('-s', 'work', 'later')
    check('later: imkr later from the machine names the machine', r.returncode == 0
          and (work_later() or {}).get('by') == MACHINE, (r.stdout + r.stderr, work_later()))
    status, _ = api('/api/later', {'session': 'work', 'set': False}, token)
    check('later: taken off from the device', status == 200 and work_later() is None,
          (status, work_later()))

    # The notepad: the core's note is the terminal's, and the other way round.
    noted = steps.get('notes', {})
    shell = noted.get('shell')
    check('notes: the core adds one, reads it back, the state counts it',
          noted.get('added') is True and noted.get('notes') == ['note from the core']
          and noted.get('counted') == 1, noted)
    pad = cli('-s', 'work', 'note', '--pane', str(shell)).stdout
    check('notes: imkr note shows the core\'s note', '• note from the core' in pad, pad)

    # Sessions, windows and panes, started and closed by the core.
    folders = steps.get('folders', {})
    check('folders: the home\'s, hidden ones left out', 'state' in (folders.get('dirs') or [])
          and not any(d.startswith('.') for d in folders.get('dirs') or []), folders)
    started = steps.get('start', {})
    check('start: a shell session in the home, listed with its pane', started.get('session') == 'corenew'
          and started.get('asking') is False and started.get('panes') == [[started.get('pane'), 1]], started)
    live = steps.get('state live', {})
    check('the sessions live over TLS: all first, the started one as a change within 3 s',
          'work' in (live.get('before') or []) and 'corenew' not in (live.get('before') or [])
          and 'corenew' in (live.get('after') or []) and live.get('device') == 'Pixel e2e'
          and (live.get('seconds') or 99) < 3, live)
    split = steps.get('split', {})
    windows = sorted({w for _, w in split.get('panes') or []})
    check('split: below in window 1, and a window of its own', (split.get('below') or [0, 0])[1] == 1
          and (split.get('window') or [0, 0])[1] != 1 and len(split.get('panes') or []) == 3
          and len(windows) == 2, split)
    closed = steps.get('close', {})
    check('close: the window, then a pane; the last pane is refused', closed.get('window') is True
          and closed.get('pane') is True and 'last pane' in (closed.get('last') or '')
          and closed.get('panes') == [[started.get('pane'), 1]], closed)
    # Closed, as Ctrl+B q ends a session: it runs no more, and can come back by hand.
    listed = cli('ls').stdout
    check('close: the session ends, gone from the running ones', closed.get('session') is True
          and closed.get('running') is False and '◌ corenew' in listed
          and 'corenew' not in json.dumps([s['name'] for s in json.loads(cli('ls', '--json').stdout)
                                           if not s.get('dormant')]), (closed, listed))
    cli('-s', 'work', 'note', '--pane', str(shell), 'from the terminal')
    status, pad = api('/api/notes', {'session': 'work', 'pane': shell}, token)
    check('notes: the API shows the terminal\'s note', status == 200
          and [n['text'] for n in pad.get('notes', [])] == ['note from the core', 'from the terminal'],
          (status, pad))
    status, _ = api('/api/notes', {'session': 'work', 'pane': shell})
    check('notes: not for a stranger', status == 401, status)
    status, pad = api('/api/notes', {'session': 'work', 'pane': shell,
                                     'edit': {'op': 'remove', 'index': 0, 'text': 'from the terminal'}},
                      token)
    check('notes: an edit for a note that moved is refused, nothing removed', status == 409
          and 'no longer there' in pad.get('error', '')
          and len(json.loads(cli('-s', 'work', 'notepad', '--pane', str(shell), '--json').stdout)['notes']) == 2,
          (status, pad))
    status, pad = api('/api/notes', {'session': 'work', 'pane': shell,
                                     'edit': {'op': 'remove', 'index': 0, 'text': 'note from the core'}},
                      token)
    check('notes: removed by place and text', status == 200
          and [n['text'] for n in pad.get('notes', [])] == ['from the terminal'], (status, pad))

    # Handed to the agent: typed in only once it is idle, never while it works or asks.
    got = root / 'agent.log'
    stand_in = root / 'agent.py'
    stand_in.write_text(
        'import os, sys, tty\n'
        'tty.setraw(0)\n'
        'log = open(sys.argv[1], "wb", buffering=0)\n'
        'rule = "\\u2500" * 40\n'
        'os.write(1, ("\\x1b[H\\x1b[2J" + rule + "\\r\\n\\u276f \\r\\n" + rule + "\\r\\n").encode())\n'
        'while True:\n'
        '    got = os.read(0, 1024)\n'
        '    if not got:\n'
        '        break\n'
        '    log.write(got)\n')
    cli('-s', 'work', 'new', '--', 'python3', str(stand_in), str(got))
    agent = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                if s['name'] == 'work' for p in s['all_panes'])
    def report(state):
        return cli('-s', 'work', 'status', state, '--pane', str(agent), '--agent', 'claude', stdin='')
    report('working')
    handed = 'hand this over 4711'
    api('/api/notes', {'session': 'work', 'pane': agent, 'edit': {'op': 'add', 'text': handed}}, token)
    status, pad = api('/api/notes', {'session': 'work', 'pane': agent,
                                     'edit': {'op': 'send', 'index': 0, 'text': handed}}, token)
    check('notes: handed over, kept struck through', status == 200
          and pad.get('notes') == [{'text': handed, 'sent': True}], (status, pad))
    def arrived(within):
        end = time.time() + within
        while time.time() < end:
            if got.exists() and handed in got.read_text(errors='replace'):
                return True
            time.sleep(0.2)
        return False
    check('notes: not typed in while the agent works', not arrived(8),
          got.read_text(errors='replace') if got.exists() else '')
    report('blocked')
    check('notes: not typed into a question', not arrived(8),
          got.read_text(errors='replace') if got.exists() else '')
    report('idle')
    check('notes: typed in once the agent is idle', arrived(20),
          got.read_text(errors='replace') if got.exists() else '')

    # Colours: asked with `styled`, each line's looks come as runs; an app that does not ask
    # gets the answer it always got.
    r = cli('-s', 'work', 'new', '--', 'sh', '-c',
            r"printf 'plain \033[1;31mred\033[0m \033[38;2;215;119;87morange\033[0m\n'; "
            "while :; do sleep 1; done")
    coloured = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                   if s['name'] == 'work' for p in s['all_panes'])
    painted = {'session': 'work', 'pane': coloured, 'lines': 20}
    for _ in range(50):
        status, plain = api('/api/read', painted, token)
        if 'orange' in plain.get('text', ''):
            break
        time.sleep(0.1)
    check('an app that does not ask for looks gets the text alone', status == 200
          and set(plain) == {'text'} and 'plain red orange' in plain['text'], plain)
    status, styled = api('/api/read', {**painted, 'styled': True}, token)
    lines = styled.get('text', '').split('\n')
    at = next((i for i, l in enumerate(lines) if l.startswith('plain red')), None)
    check('styled: the same text, one list of runs per line, bold red and an own orange',
          status == 200 and styled.get('text') == plain['text']
          and len(styled.get('styles', [])) == len(lines) and at is not None
          and styled['styles'][at] == [[6, 9, 1, None, 1], [10, 16, 0x1000000 | 215 << 16 | 119 << 8 | 87,
                                                            None, 0]], styled)
    r = cli('-s', 'work', 'read', '--pane', str(coloured), '--lines', '20', '--styled')
    printed = json.loads(r.stdout or '{}')
    check('imkr read --styled prints the same, as imkr remote asks another machine',
          r.returncode == 0 and printed == {'text': styled.get('text'), 'styles': styled.get('styles')},
          (r.stdout, r.stderr))
    status, there = api('/api/read', {**painted, 'host': 'offbox', 'styled': True}, token)
    check('styled on a machine that does not answer: refused as before', status == 409, (status, there))

    # Live: `GET /api/watch` sends the screen once, then only what changed, at most ~10 a second,
    # and nothing while nothing changes.
    def watching(query, token=token, within=3.0):
        conn = socket.create_connection(('127.0.0.1', PORT), timeout=within)
        auth = f'Authorization: Bearer {token}\r\n' if token else ''
        conn.sendall(f'GET /api/watch?{query} HTTP/1.1\r\nHost: x\r\n{auth}\r\n'.encode())
        return conn, conn.makefile('rb')
    def events_for(stream, seconds):
        # Read until `seconds` are over: a socket file is done after its first timeout.
        got, end, frame = [], time.time() + seconds, {}
        while (left := end - time.time()) > 0:
            stream.raw._sock.settimeout(left)
            try:
                line = stream.readline()
            except (TimeoutError, socket.timeout):
                break
            if not line:
                break
            line = line.decode().rstrip('\r\n')
            if not line:
                if frame:
                    got.append((frame.get('event'), json.loads(frame.get('data', 'null'))))
                frame = {}
            elif not line.startswith(':') and ':' in line:
                k, v = line.split(':', 1)
                frame[k] = v[1:] if v.startswith(' ') else v
        return got
    r = cli('-s', 'work', 'new', '--', 'sh', '-c',
            "printf 'top\\n'; i=0; while :; do i=$((i+1)); printf '\\rtick %d ' $i; sleep 0.01; done")
    ticking = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                  if s['name'] == 'work' for p in s['all_panes'])
    conn, stream = watching(f'session=work&pane={ticking}&lines=20')
    head = stream.readline()
    while stream.readline() not in (b'\r\n', b''):
        pass
    got = events_for(stream, 2.0)
    conn.close()
    screens = [d for e, d in got if e == 'screen']
    first = screens[0] if screens else {}
    later = screens[1:]
    check('watch: the first screen has every line, styled', head.startswith(b'HTTP/1.1 200')
          and first.get('drop') == 0 and first.get('keep') == 0 and first.get('tail') == 0
          and any(l[0] == 'top' for l in first.get('lines', [])), (head, first))
    check('watch: then only the changed line', later and all(len(d['lines']) == 1
          and d['lines'][0][0].startswith('tick') for d in later), later[:3])
    check('watch: at most about 10 screens a second', 10 <= len(screens) <= 22, len(screens))
    conn, stream = watching(f'session=work&pane={coloured}&lines=20')
    while stream.readline() not in (b'\r\n', b''):
        pass
    still = events_for(stream, 1.5)
    conn.close()
    check('watch: a pane that does not change is sent once', [e for e, _ in still] == ['screen'], still)

    # The conversation of an agent, from the transcript its hooks name: a part, then live.
    transcript = Path(folder) / 'transcript.jsonl'
    def say(n, kind, **message):
        with transcript.open('a') as file:
            file.write(json.dumps({'type': kind, 'uuid': f'row-{n}', 'parentUuid': f'row-{n - 1}' if n else None,
                                   'timestamp': f'2026-12-24T11:00:{n:02}.000Z', 'message': message}) + '\n')
    say(0, 'user', content='what is new?')
    cli('-s', 'work', 'status', 'working', '--pane', str(agent), '--agent', 'claude', stdin=json.dumps(
        {'hook_event_name': 'UserPromptSubmit', 'session_id': 'talk', 'transcript_path': str(transcript)}))
    place = f'session=work&pane={agent}'
    def fetched(query, token=token):
        conn = http.client.HTTPConnection('127.0.0.1', PORT, timeout=10)
        conn.request('GET', f'/api/conversation?{query}', headers={'Authorization': f'Bearer {token}'})
        reply = conn.getresponse()
        return reply.status, json.loads(reply.read() or b'null')
    status, talk = fetched(place)
    check('conversation: what was asked, from the transcript', status == 200 and talk['source'] == 'transcript'
          and [e.get('text') for e in talk['entries']] == ['what is new?'], (status, talk))
    status, refused = fetched(place, token='0' * 64)
    check('conversation: not for a device that is not paired', status == 401, (status, refused))
    status, refused = fetched('session=work&pane=999')
    check('conversation: a pane that is not there is refused', status == 409, (status, refused))
    conn = socket.create_connection(('127.0.0.1', PORT), timeout=5)
    conn.sendall(f'GET /api/conversation/live?{place}&since={talk.get("cursor")} HTTP/1.1\r\nHost: x\r\n'
                 f'Authorization: Bearer {token}\r\n\r\n'.encode())
    stream = conn.makefile('rb')
    while stream.readline() not in (b'\r\n', b''):
        pass
    say(1, 'assistant', model='claude-opus-5-5', stop_reason='end_turn',
        content=[{'type': 'text', 'text': 'Nothing much.'}])
    live = [d for e, d in events_for(stream, 2.0) if e == 'conversation']
    conn.close()
    news = [entry.get('text') for d in live for entry in d['entries']]
    check('conversation: live only what is new since the cursor', news == ['Nothing much.']
          and not any(d['fresh'] for d in live), live)
    cli('-s', 'work', 'new', '--', 'sh', '-c', 'seq 1 300; sleep 600')
    counted = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                  if s['name'] == 'work' for p in s['all_panes'])
    time.sleep(0.5)
    conn, stream = watching(f'session=work&pane={counted}')
    while stream.readline() not in (b'\r\n', b''):
        pass
    long = [d for e, d in events_for(stream, 1.0) if e == 'screen']
    conn.close()
    lines = [l[0] for l in long[0]['lines']] if long else []
    check('watch: without lines the last 200', len(lines) == 200 and lines[-1] == '300', (len(lines), lines[-1:]))
    conn, stream = watching(f'session=work&pane={ticking}', token=None)
    check('watch: not for a stranger', stream.readline().startswith(b'HTTP/1.1 401'))
    conn.close()

    # Links: a hyperlink the program marked (OSC 8) and an address written as text reach the
    # phone with the exact URL, on every row they wrap onto at the phone's width; printed before
    # the pane took that width, they moved with their text. An app that does not ask for links
    # in a watch gets lines as before.
    cli('-s', 'work', 'new', '--', 'sh', '-c',
        r"printf 'see \033]8;;https://example.com/docs?q=1\033\\the documentation pages\033]8;;\033\\ "
        r"end\nhttps://example.org/plain/page x\n'; sleep 600")
    linked = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                 if s['name'] == 'work' for p in s['all_panes'])
    time.sleep(0.5)
    at20 = {'session': 'work', 'pane': linked, 'lines': 20, 'styled': True, 'as_shown': True,
            'fit': {'cols': 20, 'rows': 20}}
    status, read_links = api('/api/read', at20, token)
    rows = read_links.get('text', '').split('\n')
    by_row = dict(zip(rows, read_links.get('links', [])))
    docs, page = 'https://example.com/docs?q=1', 'https://example.org/plain/page'
    check('links: a marked link on each of its rows, the exact URL, also after the pane took the width',
          status == 200 and by_row.get('see the documentatio') == [[4, 20, docs]]
          and by_row.get('n pages end') == [[0, 7, docs]], read_links)
    check('links: an address written as text, on both rows it wraps onto',
          by_row.get('https://example.org/') == [[0, 20, page]]
          and by_row.get('plain/page x') == [[0, 10, page]], read_links)
    conn, stream = watching(f'session=work&pane={linked}&lines=20&as_shown=1&links=1&cols=20&rows=20')
    while stream.readline() not in (b'\r\n', b''):
        pass
    linked_lines = next((d['lines'] for e, d in events_for(stream, 1.0) if e == 'screen'), [])
    conn.close()
    check('links: watched with links, a line has them third',
          ['see the documentatio', [], [[4, 20, docs]]] in linked_lines
          and ['n pages end', [], [[0, 7, docs]]] in linked_lines, linked_lines)
    conn, stream = watching(f'session=work&pane={linked}&lines=20&as_shown=1&cols=20&rows=20')
    while stream.readline() not in (b'\r\n', b''):
        pass
    old_lines = next((d['lines'] for e, d in events_for(stream, 1.0) if e == 'screen'), [])
    conn.close()
    check('links: watched without, every line is [text, runs] as an older app reads it',
          old_lines and all(len(l) == 2 for l in old_lines)
          and any(l[0] == 'see the documentatio' for l in old_lines), old_lines)

    # As shown: a phone at its own size gets the rows as the terminal shows them, a line that
    # wraps not joined, and where the cursor is; the cursor moving alone is an event too.
    cli('-s', 'work', 'new', '--', 'sh', '-c',
        "printf 'P%.0s' $(seq 70); printf ' > '; sleep 2; printf '\\033[3D'; sleep 600")
    shell = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                if s['name'] == 'work' for p in s['all_panes'])
    time.sleep(0.5)
    at48 = {'session': 'work', 'pane': shell, 'lines': 20, 'styled': True, 'fit': {'cols': 48, 'rows': 20}}
    status, as_read = api('/api/read', {**at48, 'as_shown': True}, token)
    rows = as_read.get('text', '').split('\n')
    check('as shown: the long line in the rows of 48 columns, the cursor after its prompt',
          status == 200 and rows[-2:] == ['P' * 48, 'P' * 22 + ' >']
          and as_read.get('cursor') == [len(rows) - 1, 25]
          and len(as_read.get('styles', [])) == len(rows), as_read)
    status, joined = api('/api/read', at48, token)
    check('without as_shown: joined as before, no cursor',
          status == 200 and joined.get('text', '').split('\n')[-1] == 'P' * 70 + ' >'
          and 'cursor' not in joined, joined)
    r = cli('-s', 'work', 'read', '--pane', str(shell), '--lines', '20', '--styled', '--as-shown')
    printed = json.loads(r.stdout or '{}')
    check('imkr read --as-shown prints the rows and the cursor, as imkr remote asks another machine',
          r.returncode == 0 and printed.get('text') == as_read.get('text')
          and printed.get('cursor') == as_read.get('cursor'), (r.stdout, r.stderr))
    conn, stream = watching(f'session=work&pane={shell}&lines=20&cols=48&rows=20&as_shown=1')
    while stream.readline() not in (b'\r\n', b''):
        pass
    moved = [d for e, d in events_for(stream, 3.0) if e == 'screen']
    conn.close()
    first = moved[0] if moved else {}
    lines = [l[0] for l in first.get('lines', [])]
    check('watch as shown: the rows, and the cursor in each event',
          lines[-2:] == ['P' * 48, 'P' * 22 + ' >'] and first.get('cursor') == [len(lines) - 1, 25], first)
    check('watch as shown: the cursor moving alone sends it, no line again',
          len(moved) == 2 and moved[1]['lines'] == [] and moved[1]['cursor'] == [len(lines) - 1, 22], moved)
    # Ctrl-L (ESC[H ESC[2J) in a shell: the old screen goes into the history, the prompt is the
    # screen's top row. As shown, the read says which line the screen begins at, so a phone shows
    # the prompt at the top of an empty screen as the terminal does (#1828), the old lines above.
    # A session of its own, the pane as wide as its window; read at its own size: a resize may
    # bring lines back from the history, as in any terminal.
    r = cli('-s', 'cleared', 'new', '--start', '--', 'sh', '-c',
            "seq 1 30; printf '\\033[H\\033[2J$ '; sleep 600")
    assert r.returncode == 0, r.stderr
    cleared = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                  if s['name'] == 'cleared' for p in s['all_panes'])
    time.sleep(0.5)
    at_cleared = {'session': 'cleared', 'pane': cleared, 'lines': 200, 'styled': True, 'as_shown': True}
    status, after = api('/api/read', at_cleared, token)
    rows = after.get('text', '').split('\n')
    top = after.get('screen')
    check('after Ctrl-L: the screen begins at the prompt, the old lines above it',
          status == 200 and isinstance(top, int) and rows[top:] == ['$'] and '30' in rows[:top]
          and after.get('cursor') == [top, 2], after)
    status, joined = api('/api/read', {**at_cleared, 'as_shown': False}, token)
    check('without as_shown: no screen', status == 200 and 'screen' not in joined, joined)
    r = cli('-s', 'cleared', 'read', '--pane', str(cleared), '--lines', '200', '--styled', '--as-shown')
    printed = json.loads(r.stdout or '{}')
    check('imkr read --as-shown prints where the screen begins',
          r.returncode == 0 and isinstance(top, int) and printed.get('screen') == top, (r.stdout, r.stderr))
    conn, stream = watching(f'session=cleared&pane={cleared}&lines=200&as_shown=1')
    while stream.readline() not in (b'\r\n', b''):
        pass
    first = next((d for e, d in events_for(stream, 1.5) if e == 'screen'), {})
    conn.close()
    check('watch as shown: where the screen begins', first.get('screen') == top
          and [l[0] for l in first.get('lines', [])][top:] == ['$'], first)
    conn, stream = watching('session=work', token=token)
    check('watch: wants a pane', stream.readline().startswith(b'HTTP/1.1 400'))
    conn.close()
    conn, stream = watching('session=no-such&pane=1')
    while stream.readline() not in (b'\r\n', b''):
        pass
    gone = events_for(stream, 1.0)
    conn.close()
    check('watch: a session that does not run is a problem, said once',
          [e for e, _ in gone] == ['problem'] and 'no-such' in gone[0][1]['error'], gone)

    # A client attached at the computer, its window growing while the phone holds the pane:
    # given back, the pane has the new layout size. (That it gets it in one step, never the
    # old size in between, is Pane's unit test: the shell here folds two quick SIGWINCHs.)
    def window(fd, rows, cols):
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    attached, fd = pty.fork()
    if attached == 0:
        os.execve(IMKR, [IMKR, '-s', 'work', 'attach'], env)
    def drain():
        try:
            while os.read(fd, 65536):
                pass
        except OSError:
            pass
    threading.Thread(target=drain, daemon=True).start()
    try:
        window(fd, 30, 100)
        os.kill(attached, signal.SIGWINCH)
        laid = settles('never', 3)
        check('attached: the pane has the layout\'s size', laid not in (None, own), (laid, own))
        api('/api/read', {**where, 'fit': {'cols': 48, 'rows': 20}}, token)
        check('held while a client is attached', settles(('20', '48')) == ('20', '48'), seen())
        window(fd, 45, 160)
        os.kill(attached, signal.SIGWINCH)
        time.sleep(1.5)
        check('the window grew: still held', seen() == ('20', '48'), seen())
        api('/api/release', where, token)
        grown = settles('never', 3)
        check('given back: the grown layout size, wider than before',
              grown and int(grown[1]) > int(laid[1]), (grown, laid))
    finally:
        os.kill(attached, signal.SIGTERM)
        os.waitpid(attached, 0)
    # Scrolling a full screen agent: the wheel goes to a program that takes the mouse (as
    # Claude Code with "tui": "fullscreen" does), as SGR wheel events over the pane's middle;
    # a program that does not gets nothing at all, no arrow keys either.
    wheel_log = root / 'wheel.log'
    r = cli('-s', 'work', 'new', '--', 'sh', '-c',
            f"stty raw -echo; printf '\\033[?1049h\\033[?1000h\\033[?1006hWHEEL'; exec cat > '{wheel_log}'")
    check('a pane that takes the mouse', r.returncode == 0, r.stdout + r.stderr)
    wheeled = max(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                  if s['name'] == 'work' for p in s['all_panes'])
    for _ in range(50):
        if wheel_log.exists() and 'WHEEL' in cli('-s', 'work', 'read', '--pane', str(wheeled)).stdout:
            break
        time.sleep(0.1)
    status, took = api('/api/scroll', {'session': 'work', 'pane': wheeled, 'lines': 2}, token)
    status_down, took_down = api('/api/scroll', {'session': 'work', 'pane': wheeled, 'lines': -1}, token)
    time.sleep(0.3)
    got = wheel_log.read_text()
    check('the wheel reaches a program that takes the mouse: two up, one down',
          (status, took, status_down, took_down) == (200, {'scrolled': True}, 200, {'scrolled': True})
          and re.fullmatch(r'(\x1b\[<64;\d+;\d+M){2}\x1b\[<65;\d+;\d+M', got) is not None,
          (status, took, status_down, took_down, got))
    shell_pane = next(p['pane'] for s in json.loads(cli('remote', 'state').stdout)['sessions']
                      if s['name'] == 'work' for p in s['all_panes']
                      if p['program'] == 'sh' and p['pane'] != wheeled)
    status, took = api('/api/scroll', {'session': 'work', 'pane': shell_pane, 'lines': 3}, token)
    check('a program that does not take the mouse gets nothing', (status, took) == (200, {'scrolled': False}),
          (status, took))
    status, _ = api('/api/scroll', {'session': 'work', 'pane': wheeled, 'lines': 3})
    check('no wheel for a stranger', status == 401, status)
    status, _ = api('/api/scroll', {'session': 'work', 'pane': wheeled, 'lines': 'up'}, token)
    check('the wheel wants a number of lines', status == 400, status)
    status, said = api('/api/scroll', {'session': 'work', 'pane': wheeled, 'lines': 3, 'host': 'offbox'}, token)
    check('the wheel on a machine that does not answer is a problem', status == 409, (status, said))
    time.sleep(0.3)
    check('nothing more reached the program', wheel_log.read_text() == got, wheel_log.read_text())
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
    # `ssh -G` only reads the config, it asks nobody.
    asked = ssh_log.read_text().splitlines() if ssh_log.exists() else []
    asked = [line for line in asked if not line.startswith('ssh -G ')]
    check('ssh only tried offbox, through the shim', asked and all('offbox' in l for l in asked), asked)
finally:
    if remote:
        remote.terminate()
        remote.wait(timeout=5)
    cli('-s', 'work', 'kill-server')
    cli('-s', 'cleared', 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if all(results) else 1)

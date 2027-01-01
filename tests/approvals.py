#!/usr/bin/env python3
"""Real Claude Code asks for leave, and a client's inbox answers it.

    cargo build && python3 tests/approvals.py target/debug/imkr --claude /path/to/claude [--long]

Measured with Claude Code 2.1.357 against an endpoint of its own in this file:
no account, no cost. Needs tmux for the client. Takes about a minute; `--long`
waits ten more for a request nobody answers.
"""
import argparse
import base64
import http.client
import http.server
import itertools
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import struct
import subprocess
import tempfile
import threading
import time

ARGS = argparse.ArgumentParser(description=__doc__)
ARGS.add_argument('binary')
ARGS.add_argument('--claude', default=shutil.which('claude'))
ARGS.add_argument('--long', action='store_true')
ARGS = ARGS.parse_args()
BINARY = str(Path(ARGS.binary).resolve())
DIALOG = 'Do you want to'
KEYS = 'Ctrl+Y allow once ·'
# A window each, and there are nine: with --long its agent takes the place of `file`.
AGENTS = ['yes', 'no', 'hand', 'send', 'esc', 'long' if ARGS.long else 'file', 'subs', 'update']

ROOT = Path(tempfile.mkdtemp(prefix='imkr-lv-', dir='/var/tmp'))
print('Evidence:', ROOT, flush=True)
for name in ('home/.claude', 'config', 'state', 'run', 'bin', 'work'):
    (ROOT / name).mkdir(parents=True)
(ROOT / 'run').chmod(0o700)
with socket.socket() as page, socket.socket() as tls:
    page.bind(('127.0.0.1', 0))
    tls.bind(('127.0.0.1', 0))
    PORT, TLS = page.getsockname()[1], tls.getsockname()[1]
(ROOT / 'imkr.toml').write_text(f'notifications = "off"\nremote = false\nremote_listen = "127.0.0.1:{PORT}"\n'
                                f'remote_tls_listen = "127.0.0.1:{TLS}"\n'
                                'brain_inbox = false\nrevive_at_boot = false\n')
# Another machine is this one: what runs there knows the way it came.
(ROOT / 'bin/ssh').write_text("""#!/bin/bash
for word; do [ "$word" = -G ] && { echo "hostname ${!#}"; exit; }; done
while [ $# -gt 0 ] && [ "$1" != -- ]; do shift; done
shift 2
SSH_CLIENT='192.0.2.1 50000 22' exec /bin/sh -c "$*"
""")
(ROOT / 'bin/ssh').chmod(0o755)
NOTIFY = ROOT / 'bin/notify-send'
NOTIFY.write_text(f'#!/bin/sh\necho "$*" >> {ROOT}/notify.log\n')
NOTIFY.chmod(0o755)
(ROOT / 'bin/imkr').symlink_to(BINARY)
(ROOT / 'bin/claude').symlink_to(Path(ARGS.claude).resolve())

numbers = itertools.count(1)
results = []


def reply_to(body):
    """What the model says: it does what the prompt's first word tells."""
    last = [m for m in body.get('messages', []) if m['role'] in ('user', 'assistant')][-1]['content']
    parts = [{'type': 'text', 'text': last}] if isinstance(last, str) else last
    done = [part for part in parts if part.get('type') == 'tool_result']
    if done:
        results.append(json.dumps(done))
        return [('text', 'RESULT SEEN')]
    text = '\n'.join(part.get('text', '') for part in parts)
    if not body.get('tools'):
        return [('text', 'ok')]
    if found := re.search(r'^SUBS (.+)$', text, re.M):
        return [('Agent', {'description': 'p', 'prompt': 'RUN ' + command.strip(), 'subagent_type': 'general-purpose'})
                for command in found[1].split(';;')]
    if found := re.search(r'^EXACTLY (".+")$', text, re.M):
        return [('Bash', {'command': json.loads(found[1]), 'description': 'Runs the probe'})]
    if found := re.search(r'^RUN (.+)$', text, re.M):
        return [('Bash', {'command': found[1].strip(), 'description': 'Runs the probe'})]
    if found := re.search(r'^WRITE (.+)$', text, re.M):
        return [('Write', {'file_path': found[1].strip(), 'content': 'made\n'})]
    return [('text', 'ok')]


class Endpoint(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send(self, data):
        data = json.dumps(data).encode()
        self.send_response(200)
        self.send_header('content-type', 'application/json')
        self.send_header('content-length', str(len(data)))
        self.end_headers()
        if self.command != 'HEAD':
            self.wfile.write(data)

    def do_GET(self):
        self.send({})

    do_HEAD = do_GET

    def event(self, kind, **rest):
        self.wfile.write(f'event: {kind}\ndata: {json.dumps({"type": kind, **rest})}\n\n'.encode())

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get('content-length', 0))) or '{}')
        if 'count_tokens' in self.path:
            return self.send({'input_tokens': 10})
        if '/v1/messages' not in self.path:
            return self.send({})
        n = next(numbers)
        blocks = [{'type': 'text', 'text': what} if kind == 'text'
                  else {'type': 'tool_use', 'id': f'toolu_{n}_{i}', 'name': kind, 'input': what}
                  for i, (kind, what) in enumerate(reply_to(body))]
        stop = 'tool_use' if blocks[0]['type'] == 'tool_use' else 'end_turn'
        message = {'id': f'msg_{n}', 'type': 'message', 'role': 'assistant', 'model': body.get('model'),
                   'content': blocks, 'stop_reason': stop, 'stop_sequence': None,
                   'usage': {'input_tokens': 10, 'output_tokens': 5}}
        if not body.get('stream'):
            return self.send(message)
        self.send_response(200)
        self.send_header('content-type', 'text/event-stream')
        self.send_header('connection', 'close')
        self.end_headers()
        self.event('message_start', message={**message, 'content': [], 'stop_reason': None})
        for i, block in enumerate(blocks):
            text = block['type'] == 'text'
            self.event('content_block_start', index=i,
                       content_block={'type': 'text', 'text': ''} if text else {**block, 'input': {}})
            self.event('content_block_delta', index=i,
                       delta={'type': 'text_delta', 'text': block['text']} if text
                       else {'type': 'input_json_delta', 'partial_json': json.dumps(block['input'])})
            self.event('content_block_stop', index=i)
        self.event('message_delta', delta={'stop_reason': stop, 'stop_sequence': None}, usage={'output_tokens': 5})
        self.event('message_stop')
        self.close_connection = True


endpoint = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Endpoint)
threading.Thread(target=endpoint.serve_forever, daemon=True).start()

ENV = {key: value for key, value in os.environ.items()
       if not key.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'OPENAI', 'DBUS_', 'TMUX'))
       and key not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY', 'NO_COLOR', 'SSH_CLIENT', 'SSH_CONNECTION', 'SSH_TTY')}
ENV.update(HOME=f'{ROOT}/home', XDG_CONFIG_HOME=f'{ROOT}/config', XDG_STATE_HOME=f'{ROOT}/state',
           XDG_RUNTIME_DIR=f'{ROOT}/run', IMKR_CONFIG=f'{ROOT}/imkr.toml', IMKR_HOSTNAME='leave-test',
           SHELL='/bin/bash', TERM='xterm-256color', PATH=f'{ROOT}/bin:/usr/bin:/bin',
           DBUS_SESSION_BUS_ADDRESS=f'unix:path={ROOT}/nobus', DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={ROOT}/nobus',
           ANTHROPIC_BASE_URL=f'http://127.0.0.1:{endpoint.server_port}', ANTHROPIC_AUTH_TOKEN='dummy',
           CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1', DISABLE_AUTOUPDATER='1')
assert shutil.which('notify-send', path=ENV['PATH']) == str(NOTIFY)


def imkr(*command):
    out = subprocess.run([BINARY, '-s', 'one', *command], env=ENV, text=True, capture_output=True, timeout=30, cwd=ROOT)
    assert out.returncode == 0, f'{command}: {out.stdout}{out.stderr}'
    return out.stdout


def until(holds, within=20):
    end = time.monotonic() + within
    while time.monotonic() < end:
        if holds():
            return True
        time.sleep(.1)
    return False


def frame(tag, payload):
    return struct.pack('>BI', tag, len(payload)) + payload


def read(conn, count):
    data = b''
    while len(data) < count:
        more = conn.recv(count - len(data))
        if not more:
            raise EOFError('hung up')
        data += more
    return data


def request(then=b'', **what):
    """Sends a request, and raw input after it; the reply to the request."""
    with socket.socket(socket.AF_UNIX) as conn:
        conn.connect(str(next((ROOT / 'run').rglob('one.sock'))))
        conn.settimeout(10)
        conn.sendall(frame(4, json.dumps(what).encode()))
        while True:
            tag, size = struct.unpack('>BI', read(conn, 5))
            body = read(conn, size)
            if tag == 4:
                break
        if then:
            conn.sendall(frame(8, then))
            time.sleep(.5)
        return json.loads(body)


failed = []


def check(ok, label, shown=''):
    print(('PASS: ' if ok else 'FAIL: ') + label + ('' if ok else f'\n{str(shown)[-3000:]}'), flush=True)
    if not ok:
        failed.append(label)


class Agent:
    """A Claude Code in a pane and a directory of its own."""

    def __init__(self, name):
        self.name, self.pane, self.dir = name, AGENTS.index(name) + 1, ROOT / 'work' / name

    def screen(self):
        return imkr('read', '--pane', str(self.pane))

    def type(self, text):
        """By hand, in a terminal that shows this pane."""
        request(cmd='tap', pane=self.pane, watch=True, then=text.encode())

    def ask(self, prompt):
        self.type(prompt)
        self.type('\r')

    def asks(self):
        return DIALOG in self.screen()

    def hooks(self):
        """Its hooks that wait for an answer, by the directory they run in."""
        found = []
        for process in Path('/proc').iterdir():
            try:
                if (process.name.isdigit() and b'\0blocked\0--wait\0' in (process / 'cmdline').read_bytes()
                        and os.readlink(process / 'cwd') == str(self.dir)):
                    found.append(int(process.name))
            except OSError:
                pass
        return found

    def made(self, name=None):
        return (self.dir / (name or f'made-{self.name}')).exists()


class Client:
    """A terminal with imkr in it, as a user has it."""

    def __init__(self, name='tmux', **env):
        self.socket, self.env = ROOT / name, {**ENV, **env}

    def tmux(self, *command):
        return subprocess.run(['tmux', '-S', str(self.socket), '-f', '/dev/null', *command], env=self.env, text=True,
                              capture_output=True, check=True, cwd=ROOT).stdout

    def start(self, *way):
        self.tmux('new-session', '-d', '-x', '130', '-y', '50', BINARY, *way, '-s', 'one')
        check(until(lambda: (way or 'made' not in self.screen()) and ' one ' in self.screen()), 'a client is attached', self.screen())

    def screen(self):
        return self.tmux('capture-pane', '-p')

    def press(self, *keys):
        self.tmux('send-keys', *keys)

    def resize(self, columns, rows):
        self.tmux('resize-window', '-x', str(columns), '-y', str(rows))
        time.sleep(1)

    def inbox(self, shows):
        """Opens the inbox at the agent that shows `shows`.

        With `--host` the machine is its own remote, and each agent stands there up to three times."""
        self.press('Escape')
        time.sleep(.3)
        self.press('C-b', 'i')
        until(lambda: 'Inbox' in self.screen(), 5)
        for _ in range(3 * len(AGENTS)):
            if until(lambda: shows in self.screen(), .5):
                return True
            self.press('Down')
        return False

    def answer(self, key):
        """Presses `key` once what stands there was there to read, and waits for what is said to it."""
        time.sleep(1.5)
        said = lambda: self.screen().splitlines()[-1]
        before = said()
        self.press(key)
        until(lambda: 'sent' in said() and said() != before, 3)
        # A command that was allowed runs a moment after that is said.
        time.sleep(.3)
        return self.screen()


client = Client()
mail = lambda: imkr('mail')


def of_all_every_request_is_held():
    """At once, so that the machine is busy: a request used to be given up when its dialog was drawn late."""
    asking = [Agent(name) for name in AGENTS if name not in ('file', 'subs')]
    for agent in asking:
        agent.ask(f'RUN touch made-{agent.name}')
    files = [Agent(name) for name in AGENTS if name == 'file']
    for agent in files:
        agent.ask(f'WRITE {ROOT}/work/file/made-file')
    for agent in asking + files:
        check(until(agent.asks), f'{agent.name}: its dialog is up', agent.screen())
    time.sleep(2)
    for agent in asking:
        check(len(agent.hooks()) >= 1 and not agent.made(), f'{agent.name}: the hook waits', agent.screen())


def yes():
    agent = Agent('yes')
    check(client.inbox('│ touch made-yes'), 'yes: the command stands in the inbox', client.screen())
    client.press('C-y')
    until(lambda: 'only just now' in client.screen(), 3)
    time.sleep(.3)
    shown = client.screen()
    check('only just now' in shown and not agent.made(), 'yes: a key pressed too early does nothing', shown)
    check(KEYS in shown and 'the agent says: Runs the probe' in shown, 'yes: its keys and the agent\'s words', shown)
    shown = client.answer('C-y')
    check('sent: allow once' in shown, 'yes: said to be sent', shown)
    check(until(agent.made), 'yes: the command ran', agent.screen())
    check(until(lambda: re.search(r'pane 1: allowed, request \w{16}, by the user at leave-test: .*touch made-yes', mail()), 5),
          'yes: noted as allowed once the agent said so', mail())
    agent.ask('RUN touch made-again')
    check(until(agent.asks), 'yes: it asks again for the next', agent.screen())
    check(client.inbox('│ touch made-again'), 'yes: and that is held too', client.screen())
    client.answer('C-y')
    check(until(lambda: agent.made('made-again')), 'yes: and allowed by a yes of its own')


def no():
    agent = Agent('no')
    check(client.inbox('│ touch made-no'), 'no: the command stands in the inbox', client.screen())
    shown = client.answer('C-n')
    check('sent: deny' in shown, 'no: said to be sent', shown)
    check(until(lambda: any('The user said no, in imkr' in result for result in results)), 'no: the agent is told', results)
    check(until(lambda: 'pane 2: denied, request' in mail(), 5), 'no: noted as denied', mail())
    check(not agent.made(), 'no: the command did not run')


def in_the_terminal(name, decide, runs):
    agent = Agent(name)
    check(client.inbox(f'│ touch made-{name}'), f'{name}: the command stands in the inbox', client.screen())
    time.sleep(1.2)
    decide(agent)
    client.press('C-y')
    time.sleep(.3)
    check('sent: ' not in client.screen(), f'{name}: a yes in imkr comes too late', client.screen())
    check(until(lambda: not agent.hooks(), 5), f'{name}: the hook was let go')
    if runs:
        check(until(agent.made), f'{name}: what was typed decided', agent.screen())
    else:
        check(not agent.made(), f'{name}: nothing ran')
    check(f'pane {agent.pane}: a' not in mail(), f'{name}: nothing is said to be allowed', mail())


def not_a_changed_file():
    agent = Agent('file')
    check(not agent.hooks(), 'file: no hook waits for a changed file')
    check(client.inbox('made-file'), 'file: it stands in the inbox', client.screen())
    shown = client.answer('C-y')
    check(KEYS not in shown and 'nothing sent' in shown and not agent.made(), 'file: but has no key', shown)
    agent.type('1')
    check(until(agent.made), 'file: the terminal decides', agent.screen())


def not_a_helper():
    agent = Agent('subs')
    agent.ask('SUBS touch s1 ;; touch s2')
    for count in (1, 2):
        check(until(agent.asks), f'subs: dialog {count} is up', agent.screen())
        check(not agent.hooks(), f'subs: and no hook waits for dialog {count}')
        # Claude Code drops a key that comes right as it draws a dialog.
        for _ in range(5):
            if agent.asks():
                agent.type('1')
            if until(lambda: sum(map(agent.made, ('s1', 's2'))) >= count, 2):
                break
    check(agent.made('s1') and agent.made('s2'), 'subs: both decided in the terminal', agent.screen())


def over_the_socket():
    agent = Agent('update')
    for way in ('give-leave', 'allow'):
        try:
            got = request(cmd=way, pane=agent.pane, id='', allow=True, by='the agent')
        except (EOFError, ConnectionError) as error:
            got = {'Err': str(error)}
        check('Err' in got, f'nobody can {way} over the socket', got)
    out = subprocess.run([BINARY, '-s', 'one', 'send', '--pane', str(agent.pane), '--key', 'enter'], env=ENV,
                         text=True, capture_output=True, stdin=subprocess.DEVNULL)
    check(out.returncode != 0 and not agent.made(), 'nor press Enter in the dialog', out.stdout + out.stderr)


def update():
    agent = Agent('update')
    imkr('update')
    check(until(lambda: not agent.hooks(), 5), 'update: the hook was let go')
    check(agent.asks() and not agent.made(), 'update: its dialog is still up', agent.screen())
    client.inbox('made-update')
    shown = client.answer('C-y')
    check(KEYS not in shown and not agent.made(), 'update: and is answered in the terminal alone', shown)
    agent.type('1')
    check(until(agent.made), 'update: which it is', agent.screen())


def what_hides_something():
    """Claude Code warns beside a command, and a command that looks like imkr's own words."""
    agent = Agent('yes')
    hidden = 'echo ok\u00a0# no; touch made-nbsp'
    agent.ask('EXACTLY ' + json.dumps(hidden))
    check(until(agent.asks) and client.inbox('made-nbsp'), 'hidden: it asks', agent.screen())
    shown = client.screen()
    flat = re.sub(r'[\s│]+', ' ', shown)
    check(KEYS in shown and 'invisible space' in flat and '\\u{a0}' in shown, 'hidden: the warning stands there', shown)
    client.resize(80, 24)
    until(lambda: 'made-nbsp' in client.screen(), 5)
    shown = client.answer('C-y')
    check(KEYS not in shown and 'no command to allow' in shown and not agent.made('made-nbsp'),
          'hidden: with no room for it there are no keys', shown)
    client.resize(130, 50)
    until(lambda: KEYS in client.screen(), 5)
    client.answer('C-n')
    check(until(lambda: not agent.asks()) and not agent.made('made-nbsp'), 'hidden: denied', agent.screen())

    agent = Agent('no')
    agent.ask('EXACTLY ' + json.dumps('{"a":"$(touch made-json)"}\necho second'))
    check(until(agent.asks) and client.inbox('│ {"a":"$(touch made-json)"}'), 'json: shown as the command', client.screen())
    shown = client.screen()
    check('with {' not in shown and '│ echo second' in shown, 'json: not as a setting', shown)
    client.answer('C-n')
    check(until(lambda: not agent.asks()) and not agent.made('made-json'), 'json: denied', agent.screen())


def behind_ssh():
    """What its client wrote may not have arrived."""
    agent, far = Agent('yes'), Client('far', SSH_CLIENT='192.0.2.1 50000 22')
    agent.ask('RUN touch made-far')
    check(until(agent.asks), 'ssh: it asks', agent.screen())
    far.start()
    check(far.inbox('│ touch made-far'), 'ssh: the command stands in the inbox', far.screen())
    shown = far.answer('C-y')
    check(KEYS not in shown and 'not from this terminal' in shown and not agent.made('made-far'),
          'ssh: but has no key there', shown)
    shown = client.answer('C-y')
    check('sent: allow once' in shown and until(lambda: agent.made('made-far')), 'ssh: and is allowed beside it', shown)
    far.tmux('kill-server')


def from_another_machine():
    """`--host`: the client is where its user is, whatever way it came here."""
    agent, there = Agent('yes'), Client('there')
    agent.ask('RUN touch made-there')
    check(until(agent.asks), 'host: it asks', agent.screen())
    there.start('--host', 'server')
    check(there.inbox('│ touch made-there'), 'host: the command stands in the inbox', there.screen())
    shown = there.answer('C-y')
    check('sent: allow once' in shown and until(lambda: agent.made('made-there')), 'host: and is allowed there', shown)
    there.tmux('kill-server')


class Phone:
    """The whole session in a phone's browser, `where` the machine it is on. It claims to see it all."""

    def __init__(self, token, where):
        self.got, self.conn = b'', socket.create_connection(('127.0.0.1', PORT))
        key = base64.b64encode(os.urandom(16)).decode()
        self.conn.sendall((f'GET /ws?session=one{where}&attach=1&cols=130&rows=50&in_sight=true&IMKR_RELAYED= HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\n'
                           f'Origin: http://127.0.0.1:{PORT}\r\nCookie: imkr_device={token}\r\n'
                           f'Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n'
                           f'Sec-WebSocket-Key: {key}\r\n\r\n').encode())
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        try:
            while more := self.conn.recv(65536):
                self.got += more
        except OSError:
            pass

    def press(self, data):
        mask = os.urandom(4)
        self.conn.sendall(bytes([0x82, 0x80 | len(data)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))


def on_a_phone():
    """Its client writes to a pty that `imkr remote` empties, whatever the phone gets."""
    remote = subprocess.Popen([BINARY, 'remote'], env={**ENV, 'IMKR_RELAYED': ''}, cwd=ROOT, stdin=subprocess.DEVNULL,
                              stdout=(ROOT / 'remote.out').open('w'), stderr=subprocess.STDOUT)
    try:
        check(until(lambda: socket.socket().connect_ex(('127.0.0.1', PORT)) == 0), 'imkr remote serves')
        code = re.search(r'code=([^&\s]+)', subprocess.run([BINARY, 'remote', 'pair'], env=ENV, text=True,
                                                       capture_output=True, timeout=30).stdout)
        web = http.client.HTTPConnection('127.0.0.1', PORT, timeout=10)
        web.request('POST', '/api/pair', json.dumps({'code': code[1], 'name': 'Probe'}),
                    {'Content-Type': 'application/json'})
        token = json.loads(web.getresponse().read())['token']
        for name, where in ('phone', ''), ('phone-far', '&host=server'):
            agent, made = Agent('yes'), f'made-{name}'
            agent.ask(f'RUN touch {made}')
            check(until(agent.asks) and client.inbox(f'│ touch {made}'), f'{name}: it asks', client.screen())
            phone = Phone(token, where)
            told = until(lambda: made.encode() in phone.got and b'not from this terminal' in phone.got, 10)
            check(told and KEYS.encode() not in phone.got, f'{name}: the command stands there without a key',
                  phone.got[-3000:])
            time.sleep(1.5)
            phone.press(b'\x19')
            time.sleep(1.5)
            check(not agent.made(made), f'{name}: and is not allowed there', client.screen())
            phone.conn.close()
            shown = client.answer('C-y')
            check('sent: allow once' in shown and until(lambda: agent.made(made)), f'{name}: but beside it', shown)
    finally:
        remote.terminate()
        remote.wait(10)


def without_a_dialog():
    """`claude -p` in a pane waits for its hook, and nobody can answer it."""
    (ROOT / 'work/print').mkdir()
    pane = {'IMKR': '1', 'IMKR_PANE': '0', 'IMKR_SESSION': 'one', 'IMKR_SOCKET': str(next((ROOT / 'run').rglob('one.sock')))}
    took = []
    for env in (ENV, {**ENV, **pane}):
        begun = time.monotonic()
        out = subprocess.run(['claude', '-p', 'RUN touch made-print'], env=env, cwd=ROOT / 'work/print', text=True,
                             capture_output=True, stdin=subprocess.DEVNULL, timeout=60)
        took.append(time.monotonic() - begun)
        check('RESULT SEEN' in out.stdout, 'print: it ends by itself', out.stdout + out.stderr)
    check(took[1] - took[0] < 1.5, f'print: in {took[1]:.1f} s in a pane, {took[0]:.1f} s elsewhere')
    check(not (ROOT / 'work/print/made-print').exists(), 'print: and nothing ran')


def nobody_answers(since):
    agent = Agent('long')
    check(until(lambda: not agent.hooks(), 620), 'long: the hook was let go')
    took = time.monotonic() - since
    check(580 < took < 610, f'long: after {took:.0f} s')
    check(agent.asks() and not agent.made(), 'long: its dialog is still up', agent.screen())
    agent.type('1')
    check(until(agent.made), 'long: the terminal decides', agent.screen())


try:
    projects = {f'{ROOT}/work/{name}': {'hasTrustDialogAccepted': True, 'hasCompletedProjectOnboarding': True}
                for name in AGENTS}
    (ROOT / 'home/.claude.json').write_text(json.dumps({
        'hasCompletedOnboarding': True, 'theme': 'dark', 'numStartups': 5, 'autoUpdates': False, 'projects': projects}))
    (ROOT / 'home/.claude/settings.json').write_text('{"preferredNotifChannel": "notifications_disabled"}')
    subprocess.run([BINARY, 'hooks', '--install'], env=ENV, capture_output=True, check=True)
    # The client shows a pane without an agent: what it types there is nobody's.
    imkr('new', '--start', '--window', '0', '--dir', str(ROOT), '--', 'cat')
    for i, name in enumerate(AGENTS):
        (ROOT / 'work' / name).mkdir()
        imkr('new', '--window', str(i + 2), '--dir', f'{ROOT}/work/{name}', '--', 'claude', '--permission-mode', 'default')
    for name in AGENTS:
        check(until(lambda: '❯' in Agent(name).screen(), 30), f'{name}: Claude Code is up', Agent(name).screen())
    time.sleep(1.5)
    client.start()
    asked = time.monotonic()
    of_all_every_request_is_held()
    yes()
    no()
    in_the_terminal('hand', lambda agent: agent.type('1'), True)
    in_the_terminal('send', lambda agent: request(cmd='send', pane=agent.pane, text='1', enter=False), True)
    in_the_terminal('esc', lambda agent: agent.type('\x1b'), False)
    if not ARGS.long:
        not_a_changed_file()
    not_a_helper()
    over_the_socket()
    what_hides_something()
    behind_ssh()
    from_another_machine()
    on_a_phone()
    if ARGS.long:
        nobody_answers(asked)
    update()
    without_a_dialog()
    check(not (ROOT / 'notify.log').exists(), 'no desktop notification')
finally:
    subprocess.run([BINARY, '-s', 'one', 'kill-server'], env=ENV, capture_output=True)
    for name in ('tmux', 'far', 'there'):
        subprocess.run(['tmux', '-S', f'{ROOT}/{name}', 'kill-server'], env=ENV, capture_output=True)
    time.sleep(.5)
    for process in Path('/proc').iterdir():
        try:
            if process.name.isdigit() and f'HOME={ROOT}/home\0'.encode() in (process / 'environ').read_bytes():
                os.kill(int(process.name), signal.SIGTERM)
        except OSError:
            pass
print(f'{len(failed)} failed' if failed else 'all passed')
raise SystemExit(bool(failed))

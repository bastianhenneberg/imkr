"""Real Claude Code in a world of its own, for tests/approvals.py and tests/blocked_esc.py.

Claude Code talks to an endpoint in this file: no account, no cost. Made when
it is imported, for the imkr and the `--claude` on the command line; `FLAGS` is
what else stands there.
"""
import argparse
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

ARGS = argparse.ArgumentParser()
ARGS.add_argument('binary')
ARGS.add_argument('--claude', default=shutil.which('claude'))
ARGS, FLAGS = ARGS.parse_known_args()
BINARY = str(Path(ARGS.binary).resolve())
DIALOG = 'Do you want to'
# Each has a window, and there are nine. `begin` fills it.
AGENTS = []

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
    if found := re.search(r'^SLOW (\d+)$', text, re.M):
        time.sleep(int(found[1]))
    if re.search(r'^CHOOSE$', text, re.M):
        options = [{'label': label, 'description': 'one'} for label in ('Red', 'Blue')]
        return [('AskUserQuestion', {'questions': [
            {'question': 'Which colour?', 'header': 'Colour', 'multiSelect': False, 'options': options}]})]
    if found := re.search(r'^SUBS (.+)$', text, re.M):
        return [('Agent', {'description': 'p', 'prompt': 'RUN ' + command.strip(), 'subagent_type': 'general-purpose'})
                for command in found[1].split(';;')]
    if found := re.search(r'^BEHIND (.+)$', text, re.M):
        return [('Agent', {'description': 'p', 'prompt': found[1].strip(), 'subagent_type': 'general-purpose',
                           'run_in_background': True})]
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

    def start(self, *way, columns=130):
        self.tmux('new-session', '-d', '-x', str(columns), '-y', '50', BINARY, *way, '-s', 'one')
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


def begin(names, client, columns=130, options={}, settings={}):
    """Starts a Claude Code for each of `names`, and `client`. By name: more words on
    its command line, and the settings of its project."""
    AGENTS[:] = names
    projects = {f'{ROOT}/work/{name}': {'hasTrustDialogAccepted': True, 'hasCompletedProjectOnboarding': True}
                for name in AGENTS}
    (ROOT / 'home/.claude.json').write_text(json.dumps({
        'hasCompletedOnboarding': True, 'theme': 'dark', 'numStartups': 5, 'autoUpdates': False, 'projects': projects}))
    (ROOT / 'home/.claude/settings.json').write_text('{"preferredNotifChannel": "notifications_disabled"}')
    subprocess.run([BINARY, 'hooks', '--install'], env=ENV, capture_output=True, check=True)
    # The client shows a pane without an agent: what it types there is nobody's.
    imkr('new', '--start', '--window', '0', '--dir', str(ROOT), '--', 'cat')
    for i, name in enumerate(AGENTS):
        (ROOT / 'work' / name / '.claude').mkdir(parents=True)
        (ROOT / 'work' / name / '.claude/settings.json').write_text(json.dumps(settings.get(name, {})))
        imkr('new', '--window', str(i + 2), '--dir', f'{ROOT}/work/{name}', '--', 'claude', '--permission-mode', 'default',
             *options.get(name, []))
    for name in AGENTS:
        check(until(lambda: '❯' in Agent(name).screen(), 30), f'{name}: Claude Code is up', Agent(name).screen())
    time.sleep(1.5)
    client.start(columns=columns)


def end(*clients):
    """Stops the server, the terminals and whatever else has this world's home."""
    subprocess.run([BINARY, '-s', 'one', 'kill-server'], env=ENV, capture_output=True)
    for name in ('tmux', *clients):
        subprocess.run(['tmux', '-S', f'{ROOT}/{name}', 'kill-server'], env=ENV, capture_output=True)
    time.sleep(.5)
    for process in Path('/proc').iterdir():
        try:
            if process.name.isdigit() and f'HOME={ROOT}/home\0'.encode() in (process / 'environ').read_bytes():
                os.kill(int(process.name), signal.SIGTERM)
        except OSError:
            pass

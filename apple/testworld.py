"""A private imkr world for the Apple app's UI tests, on the Mac that runs the simulator.

It starts a session `work` whose pane runs `cat` (it shows `READY`, then echoes what is typed),
a session `keep` whose board holds an open question (it waits for the person: "Needs me"),
a session `spare` to close, a session `wins` of two windows, the first split in two panes
(`ONE`, `TWO`, `THREE`), a session `links` whose pane shows a plain address, an OSC 8 link and
a long link broken over full lines as Claude Code breaks one, redrawn at each size, and a
session `sizes` whose pane says its size (`SIZE rows cols`) twice a second, and a session `notes`
whose pane runs `cat` as an idle agent, so a note handed over is typed in, and a keeper `helm` with one
answer kept, and a session `talk` whose fake Claude Code writes a transcript as Claude Code does, 150 prompts
long to begin with: each line typed to it is a turn (a step, then `CLOSING` and the line's last word),
one with `ASK` in it waits for a yes to a command; serves them with
`imkr remote` on loopback (the simulator shares the Mac's network), opens a pairing code and
prints the link as `LINK <url>`. A new code replaces the last one, so a test that pairs again
gets a fresh link from `LINKS <url>`: each GET there opens a new code and answers with its link.
The machine turns speech into text with a fake speech-to-text service in the form of a FastAPI
Whisper service (as tests/mobile_api.py's): it hears "Der Keeper soll die Pane rebasen." in every
recording. For the notifications' tests it makes events happen on request: each GET of `/notice?kind=K`
(`blocked`, `failed`, `done`, `account`) starts a session `alarmN` whose agent is a fake Claude Code and
makes that happen to it, as Claude Code's hooks report it (an account event: the fake shows Claude Code's
dialog about another account), and answers with the session's name; each GET of `/ask?text=T` adds the
question T to `keep`'s board and answers with its number (`F3`); `/close?session=alarmN` ends such a
session again. It runs until it is sent SIGTERM or SIGINT, then stops its servers through its own socket
and deletes the world.

Run: python3 apple/testworld.py   (apple/build.sh does; IMKR_BIN names another imkr)

Guard (AGENTS.md): notifications off, notify-send, osascript and ssh shims first on PATH,
D-Bus pointed at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, and
no IMKR_* of the session this runs in.
"""
import os
import shutil
import signal
import http.server
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from pathlib import Path

IMKR = shutil.which(os.environ.get('IMKR_BIN', 'imkr'))
if IMKR is None:
    sys.exit('testworld: no imkr on PATH (IMKR_BIN names one)')
MACHINE = 'proofbox'


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


PORT = free_port()
TLS_PORT = free_port()


class FakeSpeech(http.server.BaseHTTPRequestHandler):
    """A speech-to-text service: the same text for every recording."""

    def do_POST(self):
        self.rfile.read(int(self.headers['Content-Length']))
        answer = b'{"text": "Der Keeper soll die Pane rebasen.", "language": "de", "duration": 1.0}'
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, *_):
        pass


speech = http.server.ThreadingHTTPServer(('127.0.0.1', 0), FakeSpeech)
threading.Thread(target=speech.serve_forever, daemon=True).start()
folder = tempfile.mkdtemp(prefix='imkr-apple-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nremote = false\n'
                  f'remote_listen = "127.0.0.1:{PORT}"\nbrain_inbox = false\n'
                  f'remote_tls_listen = "127.0.0.1:{TLS_PORT}"\n'
                  'revive_sessions = false\nrevive_at_boot = false\nhosts = []\n'
                  '[transcribe]\n'
                  f'url = "http://127.0.0.1:{speech.server_port}/transcribe"\n'
                  'api = "whisper-service"\nlanguage = "de"\n')
for shim in ('notify-send', 'osascript', 'ssh'):
    path = root / 'bin' / shim
    path.write_text(f'#!/bin/sh\necho "{shim} $*" >> "{root}/shims.log"\nexit 1\n')
    path.chmod(0o755)
runtime = root / 'run'
runtime.mkdir(mode=0o700)
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
           XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime), TMPDIR=folder + '/',
           IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
           PATH=str(root / 'bin') + ':' + os.environ['PATH'],
           DBUS_SESSION_BUS_ADDRESS='unix:path=' + folder + '/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + folder + '/no-system-bus')
assert 'notifications = "off"' in config.read_text()
for shim in ('notify-send', 'osascript', 'ssh'):
    assert shutil.which(shim, path=env['PATH']) == str(root / 'bin' / shim), shim
subprocess.run(['osascript', '-e', 'self-check'], env=env)
assert (root / 'shims.log').read_text() == 'osascript -e self-check\n'


def cli(*args):
    # In the world's folder: the panes it starts begin there, not where this runs.
    return subprocess.run([IMKR, *args], env=env, cwd=folder, text=True, capture_output=True, timeout=30,
                          stdin=subprocess.DEVNULL)


def start(session, *command):
    """Starts `session` with `command` in window 1, in place of the shell a session starts with: its pane."""
    r = cli('-s', session, 'new', '--start', '--', *command)
    assert r.returncode == 0, r.stderr
    pane = r.stdout.strip()
    if pane != '0':
        r = cli('-s', session, 'close', '--pane', '0')
        assert r.returncode == 0, r.stderr
    return pane


def pair_link():
    """A new pairing code's link: the last one is void from here on."""
    r = cli('remote', 'pair')
    return next(line.split('device: ', 1)[1] for line in r.stdout.splitlines()
                if 'Open on the device' in line)


# A fake Claude Code: named `claude`, so imkr takes it for one (its argv); echoes what is typed.
# With --owner it shows the dialog Claude Code shows when the session belongs to another account.
FAKE_CLAUDE = r'''
import sys
print('This session belongs to another account.' if '--owner' in sys.argv else 'CLAUDE', flush=True)
for line in sys.stdin:
    print(line, end='', flush=True)
'''
# A fake Claude Code that keeps a transcript and reports its hooks as Claude Code does (tests/conversation.py
# has the same, drawn in full): a line typed is a turn.
TALKER = r'''
import datetime, json, os, subprocess, sys, time
imkr, transcript = sys.argv[1:]
last, count = None, 0
def row(kind, **fields):
    global last, count
    count += 1
    at = datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%S.000Z')
    line = {'type': kind, 'uuid': f'row-{count}', 'parentUuid': last, 'timestamp': at, **fields}
    last = line['uuid']
    return json.dumps(line) + '\n'
def write(*rows):
    with open(transcript, 'a') as file:
        file.write(''.join(rows))
def prompt(text):
    return row('user', origin={'kind': 'human'}, message={'content': text})
def block(stop=None, **content):
    return row('assistant', message={'id': f'message-{count}', 'model': 'claude-opus-5-5', 'stop_reason': stop,
                                     'content': [content]})
def dialog(command):
    """As Claude Code draws it: imkr tells a command only when it stands in its dialog."""
    w = os.get_terminal_size(1).columns
    print('─' * w, ' Bash command', '╌' * w, f' {command}', '╌' * w,
          ' Do you want to proceed?', ' ❯ 1. Yes', '   2. No', sep='\n', flush=True)
def input_line():
    """Its input line between its rules: where imkr sees none, nothing is typed from a conversation."""
    rule = '─' * os.get_terminal_size(1).columns
    print(rule, '❯ ', rule, sep='\n', flush=True)
def hook(state, event, **more):
    told = dict(hook_event_name=event, session_id='talk', transcript_path=transcript, **more)
    subprocess.run([imkr, 'status', state], input=json.dumps(told), capture_output=True, text=True)
write(*(prompt(f'old prompt {n}') for n in range(150)))
hook('idle', 'SessionStart')
print('TALKER', flush=True)
input_line()
for line in sys.stdin:
    text = line.strip()
    if not text:
        continue
    write(prompt(text))
    hook('working', 'UserPromptSubmit', prompt=text)
    if 'ASK' in text:
        tool = {'command': 'rm -r build', 'description': 'Clean up'}
        write(block(type='tool_use', id='call-ask', name='Bash', input=tool))
        dialog(tool['command'])
        hook('blocked', 'PermissionRequest', tool_name='Bash', tool_input=tool)
        continue
    word = text.split()[-1]
    call = f'call-{count}'
    write(block(type='tool_use', id=call, name='Bash',
                input={'command': 'make ' + word, 'description': 'Build ' + word}))
    time.sleep(1)
    write(row('user', toolUseResult={'stdout': 'built ' + word}, message={'content': [
        {'type': 'tool_result', 'tool_use_id': call, 'content': 'built ' + word}]}))
    write(block('end_turn', type='text', text=f'**CLOSING {word}**'))
    input_line()
    hook('idle', 'Stop')
'''
alarms = []
alarms_lock = threading.Lock()


def alarm(kind):
    """Starts a session whose fake Claude Code `kind`s (blocked, failed, done, account): its name."""
    with alarms_lock:
        name = f'alarm{len(alarms) + 1}'
        alarms.append(name)
    fake = ['python3', str(root / 'claude')] + (['--owner'] if kind == 'account' else [])
    pane = start(name, *fake)

    def status(state):
        r = cli('-s', name, 'status', state, '--pane', pane, '--agent', 'claude')
        assert r.returncode == 0, r.stderr

    if kind in ('blocked', 'failed'):
        status(kind)
    elif kind == 'done':
        # Done is the end of a turn: something typed reached it, it worked, it went quiet.
        status('idle')
        r = cli('-s', name, 'send', '--pane', pane, '--append', 'go')
        assert r.returncode == 0, r.stderr
        status('working')
        time.sleep(1)
        status('idle')
    return name


def ask(text):
    """Adds `text` to `keep`'s board: its number, e.g. F3."""
    r = cli('-s', 'keep', 'question', 'add', text)
    assert r.returncode == 0, r.stderr
    return r.stdout.strip()


class Links(http.server.BaseHTTPRequestHandler):
    """GET /link: a fresh pairing link, for a UI test that pairs again; /notice and /ask: an event."""

    def do_GET(self):
        path, _, query = self.path.partition('?')
        asked = dict(urllib.parse.parse_qsl(query))
        try:
            if path == '/link':
                body = pair_link()
            elif path == '/notice' and asked.get('kind') in ('blocked', 'failed', 'done', 'account'):
                body = alarm(asked['kind'])
            elif path == '/ask' and asked.get('text'):
                body = ask(asked['text'])
            elif path == '/close' and asked.get('session') in alarms:
                r = cli('-s', asked['session'], 'kill-server')
                assert r.returncode == 0, r.stderr
                body = 'closed'

            else:
                self.send_error(404)
                return
        except AssertionError as e:
            self.send_error(500, str(e).replace('\n', ' '))
            return
        body = body.encode()
        self.send_response(200)
        self.send_header('Content-Type', 'text/plain')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


# The pane of `links`: what a tap opens and a long press marks. The long link is broken where
# the pane's width ends, the lines after it indented by two, as Claude Code breaks one.
LINKS = r'''
import os, signal, sys
URL = ('https://github.com/peppermint-digital/imkr/blob/main/apple/App/Pane/PaneCanvas.swift'
       '?probe=wrapped-link-0123456789abcdefghij-end')
def draw(*_):
    cols = os.get_terminal_size().columns
    lines = ['plain https://imkr.dev/phone here',
             'osc8 \x1b]8;;https://imkr.dev/osc8\x1b\\shown text\x1b]8;;\x1b\\ end']
    first = '* See '
    rest = URL
    lines.append(first + rest[:cols - len(first)])
    rest = rest[cols - len(first):]
    while rest:
        lines.append('  ' + rest[:cols - 2])
        rest = rest[cols - 2:]
    lines.append('-' * cols)
    sys.stdout.write('\x1b[3J\x1b[2J\x1b[H' + '\r\n'.join(lines))
    sys.stdout.flush()
signal.signal(signal.SIGWINCH, draw)
draw()
while True:
    signal.pause()
'''


def stop(*_):
    raise KeyboardInterrupt


signal.signal(signal.SIGTERM, stop)
remote = None
try:
    r = cli('-s', 'work', 'new', '--start', '--', 'sh', '-c', 'echo READY; exec cat')
    assert r.returncode == 0, r.stderr
    for name in ('keep', 'spare'):
        r = cli('-s', name, 'new', '--start', '--', 'sh', '-c', 'exec cat')
        assert r.returncode == 0, r.stderr
    r = cli('-s', 'keep', 'question', 'add', '--recommend', 'Yes, ship it.', 'Ship the release today?')
    assert r.returncode == 0, r.stderr
    start('wins', 'sh', '-c', 'echo ONE; exec cat')
    for args in (('new', '--window', '1', '--', 'sh', '-c', 'echo TWO; exec cat'),
                 ('new', '--window', '0', '--name', 'docs', '--', 'sh', '-c', 'echo THREE; exec cat')):
        r = cli('-s', 'wins', *args)
        assert r.returncode == 0, r.stderr
    (root / 'links.py').write_text(LINKS)
    (root / 'claude').write_text(FAKE_CLAUDE)
    start('links', 'python3', str(root / 'links.py'))
    noted = start('notes', 'sh', '-c', 'echo NOTES; exec cat')
    r = cli('-s', 'notes', 'status', 'idle', '--pane', noted, '--agent', 'claude')
    assert r.returncode == 0, r.stderr
    # A keeper whose agent is idle, with one answer kept: replying types into its pane.
    helm = start('helm', 'sh', '-c', 'echo HELM; exec cat')
    for args in (('status', 'idle', '--pane', helm, '--agent', 'claude'), ('keeper', '--mark', 'helm'),
                 ('answer', 'add', '--q', 'How far is the map?', '## Half done\n\nThe tiles load, **zoom** is missing.')):
        r = cli('-s', 'helm', *args)
        assert r.returncode == 0, r.stderr
    (root / 'talker').mkdir()
    (root / 'talker/claude').write_text(TALKER)
    start('talk', 'python3', str(root / 'talker/claude'), IMKR, str(root / 'talker/transcript.jsonl'))
    start('sizes', 'sh', '-c', 'while :; do printf "\\033[2J\\033[HSIZE %s" "$(stty size)"; sleep 0.5; done')
    remote = subprocess.Popen([IMKR, 'remote'], env=env, cwd=folder, stdin=subprocess.DEVNULL,
                              stdout=open(root / 'remote.out', 'w'),
                              stderr=open(root / 'remote.log', 'w'))
    for _ in range(100):
        try:
            socket.create_connection(('127.0.0.1', PORT), timeout=0.2).close()
            socket.create_connection(('127.0.0.1', TLS_PORT), timeout=0.2).close()
            break
        except OSError:
            time.sleep(0.1)
    else:
        sys.exit('testworld: imkr remote did not open its ports')
    links = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Links)
    threading.Thread(target=links.serve_forever, daemon=True).start()
    print(f'{cli("--version").stdout.strip()}, world {folder}', flush=True)
    print(f'LINKS http://127.0.0.1:{links.server_address[1]}/link', flush=True)
    print(f'LINK {pair_link()}', flush=True)
    while True:
        time.sleep(1)
except KeyboardInterrupt:
    pass
finally:
    if remote:
        remote.terminate()
        remote.wait(timeout=5)
    # Through the world's own sockets (its XDG_RUNTIME_DIR is private): each session has its server.
    for name in ('work', 'keep', 'spare', 'wins', 'links', 'sizes', 'notes', 'helm', 'talk', *alarms):
        cli('-s', name, 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)

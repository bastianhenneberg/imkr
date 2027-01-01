#!/usr/bin/env python3
"""Real Codex with its shared background server: each pane keeps its own hooks.
Usage: cargo build && python3 tests/codex_daemon.py --codex /absolute/path/to/codex

Since 0.175 every Codex of one CODEX_HOME shares an app-server, started by the
first of them. The hooks and the commands a Codex runs are children of that
server and have its environment, so `IMKR_PANE` names the first Codex's pane
whichever pane the turn is in (bugs #2079, #2084). Real Codex against a local dummy Responses provider: no login, no
account, no real ~/.codex. Evidence stays in a fresh temp directory.
"""
import argparse
import collections
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import threading
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--binary', default='target/debug/imkr')
parser.add_argument('--codex', required=True)
args = parser.parse_args()
binary = str(Path(args.binary).resolve())
codex = str(Path(args.codex).resolve())
root = Path(tempfile.mkdtemp(prefix='imkr-cxd-'))
print(f'Evidence: {root}', flush=True)
home = root / 'codex'
dirs = {name: root / 'work' / name for name in ('a', 'b', 'c', 'same')}
for path in [root / 'home', home, root / 'config', root / 'state', root / 'run', root / 'bin',
             *dirs.values()]:
    path.mkdir(parents=True)
(root / 'run').chmod(0o700)

# All shields are up before any application or PTY starts.
(root / 'imkr.toml').write_text('notifications = "off"\n')
notifier = root / 'bin/notify-send'
notifier.write_text(f'#!/bin/sh\necho "$*" >> {root}/notify.log\n')
notifier.chmod(0o755)
(root / 'bin/imkr').symlink_to(binary)
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'OPENAI', 'DBUS_'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY', 'NO_COLOR')}
env.update(HOME=str(root / 'home'), CODEX_HOME=str(home), XDG_CONFIG_HOME=str(root / 'config'),
           XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'),
           IMKR_CONFIG=str(root / 'imkr.toml'), IMKR_HOSTNAME='codex-daemon-test',
           SHELL='/bin/bash', TERM='xterm-256color', PATH=f'{root}/bin:/usr/bin:/bin',
           DBUS_SESSION_BUS_ADDRESS=f'unix:path={root}/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={root}/no-system-bus')
assert Path(shutil.which('notify-send', path=env['PATH'])) == notifier
assert Path(shutil.which('imkr', path=env['PATH'])).resolve() == Path(binary)

# What the model of each directory was told, and turns held until released.
told = collections.defaultdict(str)
held = collections.defaultdict(threading.Event)


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *unused):
        pass

    def do_GET(self):
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length'])).decode()
        where = re.search(r'<cwd>' + re.escape(str(root / 'work')) + r'/(\w+)</cwd>', body)
        last = json.dumps((json.loads(body).get('input') or [{}])[-1])
        if where:
            told[where[1]] += last
            if hold := re.search(r'HOLD_\w+', last):
                held[hold[0]].wait(60)
        item = {'type': 'message', 'id': 'msg', 'role': 'assistant',
                'content': [{'type': 'output_text', 'text': 'ACK', 'annotations': []}]}
        if run := re.search(r'RUN_IT (.+?) END_RUN', last):
            item = {'type': 'function_call', 'id': 'fc', 'call_id': f'call_{time.time_ns()}',
                    'name': 'exec_command', 'arguments': json.dumps({'cmd': run[1]})}
        events = [
            {'type': 'response.created', 'response': {'id': 'r'}},
            {'type': 'response.output_item.added', 'output_index': 0, 'item': item},
            {'type': 'response.output_item.done', 'output_index': 0, 'item': item},
            {'type': 'response.completed', 'response': {'id': 'r', 'usage': {
                'input_tokens': 1, 'output_tokens': 1, 'total_tokens': 2,
                'input_tokens_details': None, 'output_tokens_details': None}}}]
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        for event in events:
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())


provider = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Provider)
threading.Thread(target=provider.serve_forever, daemon=True).start()
config = f'''model = "test"
model_provider = "localtest"
check_for_update_on_startup = false
[model_providers.localtest]
name = "localtest"
base_url = "http://127.0.0.1:{provider.server_port}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
[sandbox_workspace_write]
network_access = true
'''
config += ''.join(f'[projects."{d}"]\ntrust_level = "trusted"\n' for d in dirs.values())
(home / 'config.toml').write_text(config)


def run(session, *cmd, text=None):
    out = subprocess.run([binary, '-s', session, *cmd], env=env, text=True, capture_output=True,
                         input=text, timeout=30, cwd=root)
    assert out.returncode == 0, f'{cmd}: {out.stdout}{out.stderr}'
    return out.stdout


def panes(session):
    return {p['pane']: p for p in json.loads(run(session, 'list', '--json'))}


def screen(place):
    return run(place[0], 'read', '--pane', str(place[1]))


def until(test, label, seconds=20):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if test():
            return
        time.sleep(.2)
    raise AssertionError(label)


def key(place, raw):
    tap = subprocess.Popen([binary, 'tap', f'{place[0]}/{place[1]}'], env=env, text=True,
                           stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    tap.stdout.readline()  # the screen: now it is connected
    tap.stdin.write(json.dumps({'text': raw}) + '\n')
    tap.stdin.flush()
    time.sleep(.6)
    tap.kill()
    tap.wait()


def session_of(name):
    """The id of the one thread Codex itself recorded for that directory."""
    ids = set()
    for file in home.glob('sessions/**/rollout-*.jsonl'):
        meta = json.loads(file.open().readline())['payload']
        if meta['cwd'] == str(dirs[name]):
            ids.add(meta['id'])
    return ids.pop() if len(ids) == 1 else None


def prompt(place, text):
    key(place, text)
    key(place, '\r')


failed = []


def check(ok, label, shown=''):
    print(('PASS: ' if ok else 'FAIL: ') + label + ('' if ok else f'  [{shown}]'), flush=True)
    if not ok:
        failed.append(label)


def own_servers():
    """Codex processes of this world, by the CODEX_HOME they run with."""
    for proc in Path('/proc').iterdir():
        try:
            if proc.name.isdigit() and f'CODEX_HOME={home}\0'.encode() in \
                    (proc / 'environ').read_bytes():
                yield int(proc.name)
        except OSError:
            pass


def start(session, name, *new, sandbox='workspace-write'):
    new = new or ('--window', '0')
    run(session, 'new', *new, '--dir', str(dirs[name]), '--', codex, '-a', 'never', '-s', sandbox)


try:
    out = subprocess.run([binary, 'hooks', '--install'], env=env, text=True, capture_output=True)
    assert out.returncode == 0, out.stderr
    a, b, c = ('one', 0), ('one', 1), ('two', 0)
    start('one', 'a', '--start', '--window', '0')
    until(lambda: 'Hooks need review' in screen(a), 'hook review')
    key(a, '\x1b[B')
    key(a, '\r')
    until(lambda: 'Ask Codex' in screen(a), 'composer of a')
    start('one', 'b')
    start('two', 'c', '--start', '--window', '0', sandbox='danger-full-access')
    for place in (b, c):
        until(lambda: 'Ask Codex' in screen(place), f'composer of {place}')
    shared = [p for p in own_servers()
              if b'--managed-daemon' in Path(f'/proc/{p}/cmdline').read_bytes()]
    assert len(shared) == 1, f'expected the one shared server, found {shared}'

    # A works, and a message waits for its hook.
    prompt(a, 'HOLD_A')
    until(lambda: 'HOLD_A' in told['a'], 'the turn of a')
    run('one', 'msg', '--from', 'keeper/0', 'one/0', 'MARKER_FOR_A')
    # Meanwhile B, in the same session, and C, in another, take a turn each.
    for place, name in ((b, 'b'), (c, 'c')):
        prompt(place, f'hello {name}')
        until(lambda: 'ACK' in screen(place), f'answer to {name}')
    time.sleep(1)
    for name in 'bc':
        check('MARKER_FOR_A' not in told[name], f'mail for a does not go to {name}')
    here, there = panes('one'), panes('two')
    check(here[0].get('session') in (None, session_of('a')), "a keeps its own session",
          here[0].get('session'))
    check(here[1].get('session') == session_of('b'), "b's pane knows b's session",
          here[1].get('session'))
    check(there[0].get('session') == session_of('c'), "c's pane, in another imkr session, too",
          there[0].get('session'))
    check(here[0].get('state') == 'working', 'a still works', here[0].get('state'))

    # What they run: C freely, B in Codex's sandbox with network access (without, no
    # imkr is reached), where no process of the others can be seen.
    for place, name in ((c, 'c'), (b, 'b')):
        prompt(place, f'RUN_IT imkr msg one/0 MARKER_BY_{name.upper()}; echo "exit $?" END_RUN')
        until(lambda: 'exit ' in told[name].split('END_RUN')[-1], f'the command of {name}')
    held['HOLD_A'].set()
    try:
        until(lambda: 'MARKER_FOR_A' in told['a'], '', 25)
    except AssertionError:
        pass
    check('MARKER_FOR_A' in told['a'], 'a gets its mail')
    for name, pane in (('b', 'one/1'), ('c', 'two/0')):
        sent = told['a'].split(f'MARKER_BY_{name.upper()}')[0].rpartition('from ')[2].split(',')[0]
        check(sent == f'codex@codex-daemon-test:{pane}', f"{name}'s message names {name}", sent)

    # Two in one directory: nothing tells them apart, so nothing is claimed.
    start('one', 'same')
    start('one', 'same')
    d, e = sorted(panes('one'))[-2:]
    for pane in (d, e):
        until(lambda: 'Ask Codex' in screen(('one', pane)), f'composer of {pane}')
    prompt(('one', e), 'HOLD_E')
    until(lambda: 'HOLD_E' in told['same'], 'the turn of the second of one directory')
    # Not typed into the silent one either, as it is being written in there.
    key(('one', d), 'a line of the user')
    run('one', 'msg', '--from', 'keeper/0', f'one/{d}', 'MARKER_FOR_D')
    held['HOLD_E'].set()
    until(lambda: 'ACK' in screen(('one', e)), 'answer to the second of one directory')
    time.sleep(1)
    now = panes('one')
    check([now[p].get('session') for p in (d, e)] == [None, None],
          'of two in one directory neither is named', [now[p].get('session') for p in (d, e)])
    check('MARKER_FOR_D' not in told['same'], 'nor does one get the mail of the other')
    check(now[0].get('session') in (None, session_of('a')), 'nor is the first Codex')
    assert not (root / 'notify.log').exists(), 'a notification left the test world'
finally:
    for event in list(held.values()):
        event.set()
    for session in ('one', 'two'):
        subprocess.run([binary, '-s', session, 'kill-server'], env=env, capture_output=True)
    for _ in range(3):
        for pid in own_servers():
            os.kill(pid, signal.SIGTERM)
        time.sleep(.4)
print(f'{len(failed)} failed' if failed else 'all passed')
raise SystemExit(bool(failed))

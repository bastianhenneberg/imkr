"""A private imkr world for the Apple app's UI tests, on the Mac that runs the simulator.

It starts a session `work` whose pane runs `cat` (it shows `READY`, then echoes what is typed),
a session `keep` whose board holds an open question (it waits for the person: "Needs me"), and
a session `spare` to close; serves them with `imkr remote` on loopback (the simulator shares the
Mac's network), opens a pairing code and prints the link as `LINK <url>`. A new code replaces
the last one, so a test that pairs again gets a fresh link from `LINKS <url>`: each GET there
opens a new code and answers with its link. It runs until it is sent SIGTERM or SIGINT, then
stops its servers through its own socket and deletes the world.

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
folder = tempfile.mkdtemp(prefix='imkr-apple-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nremote = false\n'
                  f'remote_listen = "127.0.0.1:{PORT}"\nbrain_inbox = false\n'
                  f'remote_tls_listen = "127.0.0.1:{TLS_PORT}"\n'
                  'revive_sessions = false\nrevive_at_boot = false\nhosts = []\n')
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
    return subprocess.run([IMKR, *args], env=env, cwd=folder, text=True, capture_output=True, timeout=30)


def pair_link():
    """A new pairing code's link: the last one is void from here on."""
    r = cli('remote', 'pair')
    return next(line.split('device: ', 1)[1] for line in r.stdout.splitlines()
                if 'Open on the device' in line)


class Links(http.server.BaseHTTPRequestHandler):
    """GET /link: a fresh pairing link, for a UI test that pairs again."""

    def do_GET(self):
        if self.path != '/link':
            self.send_error(404)
            return
        body = pair_link().encode()
        self.send_response(200)
        self.send_header('Content-Type', 'text/plain')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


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
    # The world's own socket: its XDG_RUNTIME_DIR is private.
    cli('-s', 'work', 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)

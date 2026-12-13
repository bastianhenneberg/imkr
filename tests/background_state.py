#!/usr/bin/env python3
"""End to end (Bug #1804): an agent whose turn is over while a job of its
own still runs is shown waiting in the background, not done; it is done when
the job ends without a turn after it, and working when it takes the job up
by itself, which no hook reports. Run after cargo build; stdlib only:

    python3 tests/background_state.py [path/to/imkr]

Each case prints PASS or FAIL and the run goes on, so that an older binary
shows which cases it fails. Exit status 1 when any failed.

A world of its own: HOME, XDG_* and the runtime directory in a temporary
folder, a config with notifications off and a fixed machine name,
notify-send replaced by a shim, the session and system bus pointed at
sockets that do not exist. The agent is a fake Claude Code (Python): it
draws an input box between two rules with the footer under it, as Claude
Code does, and reports its hooks through `imkr status` the way Claude
Code's hook script does. Orders reach it through a file.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

FAKE = r'''#!/usr/bin/python3
import json, os, select, subprocess, sys, termios, tty, time
from pathlib import Path
root = Path(os.environ['BG_TEST_ROOT'])
imkr = os.environ['BG_TEST_IMKR']
# TCSANOW: setraw's default flushes input typed before it.
tty.setraw(0, termios.TCSANOW)
said = ['● Fake Claude ready']; status = ''; jobs = ''
def hook(state, event):
    payload = dict(hook_event_name=event, session_id='session-bg')
    subprocess.run([imkr, 'status', state], input=json.dumps(payload),
                   capture_output=True, text=True)
def draw():
    h, w = os.get_terminal_size(0).lines, os.get_terminal_size(0).columns
    out = '\x1b[2J\x1b[H'
    for line in said[-4:]:
        out += line[:w] + '\r\n\r\n'
    if status:
        # Whole, as Claude Code writes it: the terminal wraps it.
        rows = -(-len(status) // w)
        out += f'\x1b[{h - 5 - rows};1H' + status
    rule = '─' * w
    out += f'\x1b[{h-4};1H\x1b[38;5;244m{rule}\x1b[39m'
    out += f'\x1b[{h-3};1H❯ '
    out += f'\x1b[{h-2};1H\x1b[38;5;244m{rule}\x1b[39m'
    footer = '  ⏵⏵ bypass permissions on' + (f' · {jobs}' if jobs else ' (shift+tab to cycle)')
    out += f'\x1b[{h-1};1H' + footer[:w - 1]
    out += f'\x1b[{h-3};3H'
    sys.stdout.write(out); sys.stdout.flush()
def order(what):
    global status, jobs
    if what == 'turn-with-job':
        # A prompt: it works, starts the tests in the background and ends
        # its turn while they run.
        hook('working', 'UserPromptSubmit')
        status = '✢ Finagling… (2s)'; draw(); time.sleep(2)
        said.append('● Die Tests laufen im Hintergrund, ich melde mich.')
        jobs = '1 shell'
        status = '✻ Crunched for 2s · done 3:25 PM · 1 shell still running'
        draw(); hook('idle', 'Stop')
    elif what == 'output-says-so':
        # A turn whose answer only quotes the words: no job of its own.
        hook('working', 'UserPromptSubmit')
        status = '✢ Finagling… (2s)'; draw(); time.sleep(2)
        said.append('● The CI log says: 2 shells still running.')
        status = '✻ Crunched for 2s'; draw(); hook('idle', 'Stop')
    elif what == 'job-ends-quiet':
        # The job ended, nothing more to do: no turn, no hook.
        jobs = ''; status = '✻ Crunched for 2s'; draw()
    elif what == 'job-ends-turn':
        # The job ended and the agent takes it up by itself: its spinner
        # runs, no hook says so until it calls a tool.
        jobs = ''; status = '✶ Pondering… (1s)'; draw()
        time.sleep(8)
        hook('working', 'PreToolUse'); time.sleep(1)
        said.append('● Die Tests sind grün.')
        status = '✻ Crunched for 9s'; draw(); hook('idle', 'Stop')
hook('idle', 'SessionStart')
draw()
while True:
    todo = root / 'do'
    if todo.exists():
        what = todo.read_text().strip(); todo.unlink()
        order(what)
        (root / 'done').write_text(what)
    if select.select([0], [], [], 0.1)[0]:
        os.read(0, 65536)
'''

MACHINE = 'testhost'
SESSION = 'bg'
results = []


def check(label, ok, detail=''):
    results.append((label, ok))
    print(('PASS ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'), flush=True)


def run(binary):
    with tempfile.TemporaryDirectory(prefix='imkr-1804-') as folder:
        root = Path(folder)
        fake = root / 'bin' / 'claude'
        fake.parent.mkdir()
        fake.write_text(FAKE)
        fake.chmod(0o755)
        config = root / 'config.toml'
        config.write_text(f'notifications = "off"\nname = "{MACHINE}"\n')
        notify_log = root / 'intercepted-notifications.log'
        notify = root / 'bin' / 'notify-send'
        notify.write_text('#!/bin/sh\nprintf "%s\\n" intercepted >> "$BG_TEST_NOTIFY_LOG"\n')
        notify.chmod(0o755)
        runtime = root / 'run'
        runtime.mkdir(mode=0o700)
        no_session_bus, no_system_bus = root / 'no-session-bus', root / 'no-system-bus'
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
               and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
        env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
                   XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
                   IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
                   BG_TEST_ROOT=folder, BG_TEST_IMKR=binary,
                   BG_TEST_NOTIFY_LOG=str(notify_log),
                   PATH=str(fake.parent) + ':' + os.environ['PATH'],
                   DBUS_SESSION_BUS_ADDRESS='unix:path=' + str(no_session_bus),
                   DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + str(no_system_bus))
        # The guard, checked before any imkr process starts.
        assert tomllib.loads(config.read_text())['notifications'] == 'off'
        assert shutil.which('notify-send', path=env['PATH']) == str(notify)
        assert not no_session_bus.exists() and not no_system_bus.exists()
        subprocess.run(['notify-send', 'guard self-check'], env=env, check=True, timeout=5)
        assert notify_log.read_text() == 'intercepted\n'
        notify_log.unlink()

        def cli(*args, timeout=30):
            return subprocess.run([binary, *args], env=env, text=True,
                                  capture_output=True, timeout=timeout)

        def until(predicate, seconds):
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                if predicate():
                    return True
                time.sleep(.2)
            return predicate()

        def state():
            panes = json.loads(cli('-s', SESSION, 'list', '--json').stdout or '[]')
            return next((p.get('state') for p in panes if p.get('program') == 'claude'), None)

        def do(what):
            (root / 'done').unlink(missing_ok=True)
            (root / 'do.tmp').write_text(what)
            (root / 'do.tmp').replace(root / 'do')
            assert until(lambda: (root / 'done').exists(), 30), what

        def seen(states, seconds):
            # Every state it showed in `seconds`, in order, repeats once.
            out = []
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                now = state()
                if not out or out[-1] != now:
                    out.append(now)
                if out[-1] in states:
                    break
                time.sleep(.2)
            return out

        try:
            done = cli('-s', SESSION, 'new', '--start', '--', str(fake))
            assert done.returncode == 0, done.stderr
            assert until(lambda: state() == 'idle', 15), state()
            # The server that answers is this build, not one on PATH.
            server = subprocess.run(['ss', '-xlp'], capture_output=True, text=True).stdout
            line = next((l for l in server.splitlines() if f'{folder}/run/' in l), '')
            pid = line.split('pid=')[1].split(',')[0] if 'pid=' in line else None
            exe = os.readlink(f'/proc/{pid}/exe') if pid else '?'
            print(f'server {pid}: {exe}', flush=True)
            assert exe == os.path.realpath(binary), exe

            # (a) Its turn is over, its tests still run: waiting in the
            # background, not done.
            do('turn-with-job')
            time.sleep(2)
            shown = [state() for _ in range(10) if time.sleep(.3) is None]
            check('turn over with a job running: background, never done',
                  set(shown) == {'background'}, shown)
            agents = cli('agents').stdout
            check('imkr agents says background', 'background' in agents, agents)
            listed = json.loads(cli('ls', '--json').stdout)
            info = next(s for s in listed if s['name'] == SESSION)
            pane = info['agent_panes'][0]
            check('to other machines and the phone: working with the flag',
                  pane['state'] == 'working' and pane.get('background') is True
                  and info['agents'] == {'working': 1}, json.dumps(info)[:600])
            waited = cli('-s', SESSION, 'wait', '--pane', str(pane['pane']), '--until', 'background',
                         '--timeout', '5')
            check('imkr wait --until background', waited.returncode == 0,
                  waited.stdout + waited.stderr)

            # (b) The job ends, it takes it up by itself: working at once,
            # though no hook said so yet; then done.
            (root / 'done').unlink(missing_ok=True)
            (root / 'do.tmp').write_text('job-ends-turn')
            (root / 'do.tmp').replace(root / 'do')
            path = seen({'working'}, 6)
            check('the job ended, its spinner runs: working without a hook',
                  path[-1:] == ['working'] and 'done' not in path and 'idle' not in path, path)
            assert until(lambda: (root / 'done').exists(), 30)
            check('then its turn ended: done', until(lambda: state() == 'done', 10), state())

            # (c) Again with a job; it ends with nothing more to do: done
            # only then.
            do('turn-with-job')
            check('background again', until(lambda: state() == 'background', 10), state())
            time.sleep(3)
            check('still background while the job runs', state() == 'background', state())
            do('job-ends-quiet')
            check('the job ended without a turn: done',
                  until(lambda: state() == 'done', 10), state())

            # (d) Words in its answer are not its status.
            do('output-says-so')
            time.sleep(2)
            check('an answer that quotes "still running" is no job',
                  state() in ('done', 'idle'), state())
        finally:
            cli('kill-server')


def main():
    binary = sys.argv[1] if len(sys.argv) > 1 else str(
        Path(__file__).resolve().parent.parent / 'target' / 'debug' / 'imkr')
    run(os.path.realpath(binary))
    failed = [label for label, ok in results if not ok]
    print(f'{len(results) - len(failed)} passed, {len(failed)} failed')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()

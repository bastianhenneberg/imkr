#!/usr/bin/env python3
"""`imkr spawn` into an agent that is slow to start. Run after cargo build; stdlib only.

Measured with Claude Code 2.1.341 behind a start that writes nothing for 4 s
(an update check, a version manager asking something): the briefing was typed
in before Claude Code ran, stood unsent in its input line once it did, and the
bee showed "done" all along. The fake here does what the real one did: it is
silent while it starts, keeps what was typed meanwhile, loses the Enter, then
draws its framed input box and reports SessionStart through its hook.

Bug #1814: bees that had drawn their input line and said idle under load took
the briefing's text and lost the Enter after it and the one retry; spawn said
they had started. The 'late' fake loses every Enter for LATE s after it is
ready, keeping the text; its input line wraps like Claude Code's.

Checks: the briefing goes off, N of N, after a slow start and after late
Enters, and spawn only returns once it did; a bee that never takes its
briefing makes spawn exit 1 with "has not begun" and is never "done", neither
in `list` nor to its keeper; one that took it and stopped is told as done.

No login, network endpoint, real config, or existing imkr server is used.
Desktop isolation: notifications off, PATH notify-send shim, private DBus/runtime.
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
import json, os, select, subprocess, sys, termios, time, tty
from pathlib import Path
root = Path(os.environ['SPAWN_TEST_ROOT'])
name = os.environ['SPAWN_TEST_NAME']
mode = (root / 'mode').read_text().strip()
slow = float((root / 'slow').read_text())
# How long after it showed it is ready Enter still goes nowhere ('late').
late = float((root / 'late').read_text())
observed = root / f'{name}.json'
accepted = []; enters_lost = 0; buf = ''
def save():
    observed.write_text(json.dumps({'accepted': accepted, 'lost': enters_lost, 'input': buf}))
def hook(state, event, prompt=None):
    data = {'hook_event_name': event, 'session_id': 'fake-' + name}
    if prompt is not None:
        data['prompt'] = prompt
    subprocess.run(['imkr', 'status', state, '--pane', os.environ['IMKR_PANE']],
                   input=json.dumps(data), text=True, capture_output=True, timeout=10)
save()
# Starting: nothing on the screen, the terminal still as the shell left it.
time.sleep(slow)
tty.setraw(0, termios.TCSANOW)
# What came in meanwhile: the text is kept, the Enter is lost.
while select.select([0], [], [], 0)[0]:
    for ch in os.read(0, 65536).decode(errors='replace'):
        if ch in '\r\n':
            enters_lost += 1
        elif ch >= ' ':
            buf += ch
def draw(note=''):
    # Like Claude Code: the input line wraps, and its box grows with it.
    h, w = os.get_terminal_size(0).lines, os.get_terminal_size(0).columns
    if mode == 'hidden':
        sys.stdout.write('\x1b[2J\x1b[1;1H Showing detailed transcript'); sys.stdout.flush(); return
    rule = '─' * (w - 1)
    width = w - 4
    rows = [buf[i:i + width] for i in range(0, len(buf), width)] or ['']
    top = h - 3 - len(rows)
    out = (f'\x1b[2J\x1b[1;1H Fake Claude Code\x1b[{top-2};1H{note}'
           f'\x1b[{top};1H{rule}')
    for i, row in enumerate(rows):
        out += f'\x1b[{top + 1 + i};1H' + ('❯ ' if i == 0 else '  ') + row
    out += (f'\x1b[{h-2};1H{rule}'
            f'\x1b[{h-1};1H  ? for shortcuts\x1b[{h-3};{3 + len(rows[-1])}H')
    sys.stdout.write(out); sys.stdout.flush()
draw()
hook('idle', 'SessionStart')
ready_at = time.monotonic()
save()
while True:
    if not select.select([0], [], [], 0.1)[0]:
        continue
    data = os.read(0, 65536).decode(errors='replace')
    data = data.replace('\x1b[200~', '').replace('\x1b[201~', '')
    for ch in data:
        if ch == '\r':
            deaf = mode == 'deaf' or (mode == 'late' and time.monotonic() < ready_at + late)
            if deaf or not buf:
                enters_lost += 1
                continue
            prompt, buf = buf, ''
            accepted.append(prompt)
            hook('working', 'UserPromptSubmit', prompt)
            draw('working')
            time.sleep(1)
            draw('● OK')
            hook('idle', 'Stop')
        elif ch >= ' ':
            buf += ch
    draw()
    save()
'''


# Seconds after it showed it is ready that the 'late' fake still loses
# every Enter: past imkr's one retry after 2 s.
LATE = 8


def run(binary, runs):
    with tempfile.TemporaryDirectory(prefix='imkr-spawn-slow-') as folder:
        root = Path(folder)
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        (bin_dir / 'imkr').symlink_to(binary)
        agent_dir = root / 'agent'
        agent_dir.mkdir()
        fake = agent_dir / 'claude'
        fake.write_text(FAKE)
        fake.chmod(0o755)
        work = root / 'work'
        work.mkdir()
        config = root / 'config.toml'
        # The fake is started by its absolute path.
        config.write_text('notifications = "off"\n'
                          f'[agent_commands]\nclaude = "{fake}"\n')
        notify_log = root / 'intercepted-notifications.log'
        notify = bin_dir / 'notify-send'
        notify.write_text('#!/bin/sh\nprintf "%s\\n" intercepted >> "$SPAWN_TEST_NOTIFY_LOG"\n')
        notify.chmod(0o755)
        runtime = root / 'runtime'
        runtime.mkdir(mode=0o700)
        blocked_session = root / 'no-session-bus'
        blocked_system = root / 'no-system-bus'
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_'))
               and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
        env.update(HOME=folder, SHELL='/bin/sh', XDG_STATE_HOME=str(root / 'state'),
                   XDG_CONFIG_HOME=str(root / 'cfg'), XDG_RUNTIME_DIR=str(runtime),
                   IMKR_CONFIG=str(config), SPAWN_TEST_ROOT=folder,
                   SPAWN_TEST_NOTIFY_LOG=str(notify_log),
                   PATH=str(bin_dir) + ':' + os.environ['PATH'],
                   DBUS_SESSION_BUS_ADDRESS='unix:path=' + str(blocked_session),
                   DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + str(blocked_system))
        assert tomllib.loads(config.read_text())['notifications'] == 'off'
        assert shutil.which('notify-send', path=env['PATH']) == str(notify)
        assert shutil.which('imkr', path=env['PATH']) == str(bin_dir / 'imkr')
        assert not blocked_session.exists() and not blocked_system.exists()
        subprocess.run(['notify-send', 'guard self-check'], env=env, check=True, timeout=5)
        assert notify_log.read_text() == 'intercepted\n'
        notify_log.unlink()
        brief = root / 'brief.md'
        brief.write_text('Answer OK.\n')

        def cli(*args, stdin=None, timeout=30):
            return subprocess.run([str(binary), *args], env=env, text=True, input=stdin,
                                  capture_output=True, timeout=timeout)

        def observed(name):
            try:
                return json.loads((root / f'{name}.json').read_text())
            except (FileNotFoundError, json.JSONDecodeError):
                return {'accepted': [], 'lost': 0, 'input': ''}

        def state(name):
            panes = json.loads(cli('-s', name, 'list', '--json').stdout or '[]')
            return next((p.get('state') for p in panes if p.get('pane') == 0), None)

        def told_done(name):
            out = cli('-s', name, 'mail', '--json').stdout or '{}'
            return [n['text'] for n in json.loads(out).get('notes', [])
                    if 'is done' in n.get('text', '')]

        started = []

        def spawn(name, mode, slow, late=0, began=True):
            (root / 'mode').write_text(mode)
            (root / 'slow').write_text(str(slow))
            (root / 'late').write_text(str(late))
            env['SPAWN_TEST_NAME'] = name
            started.append(name)
            result = cli('spawn', name, '--brief', str(brief), '--dir', str(work),
                         '--keeper', 'k', '--by', 'claude@nowhere-test:k/0', timeout=150)
            assert result.returncode == (0 if began else 1), (result.stderr, observed(name),
                                                              cli('-s', name, 'read').stdout)
            return result

        def went_off(name):
            got = observed(name)
            return len(got['accepted']) == 1 and 'Read your briefing' in got['accepted'][0]

        try:
            # A slow start: the briefing has to go off every time.
            went = 0
            for run in range(runs):
                name = f'slow{run}'
                spawn(name, 'normal', 6)
                deadline = time.monotonic() + 20
                while time.monotonic() < deadline and not observed(name)['accepted']:
                    time.sleep(0.2)
                ok = went_off(name)
                went += ok
                print(f'{name}: {"went off" if ok else "NOT sent"} {observed(name)}', flush=True)
            print(f'briefing went off in {went} of {runs} slow starts', flush=True)
            assert went == runs

            # Ready, but Enter goes nowhere for a while after (bug #1814:
            # the briefing stood unsent, spawn said the bee had started).
            # Only said started once the agent took it, and it has to.
            went = 0
            for run in range(runs):
                name = f'late{run}'
                result = spawn(name, 'late', 0.5, late=LATE)
                # The fake notes what it took once its turn is over.
                deadline = time.monotonic() + 5
                while time.monotonic() < deadline and not went_off(name):
                    time.sleep(0.2)
                ok = went_off(name)
                went += ok
                print(f'{name}: {"went off" if ok else "NOT sent"} {observed(name)}', flush=True)
                assert ok, (result.stdout, result.stderr)
            print(f'briefing went off in {went} of {runs} late Enters', flush=True)

            # It took its briefing and stopped: that is done, and its keeper
            # is told (no regression of the stop notes).
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline and not told_done('slow0'):
                time.sleep(0.5)
            assert told_done('slow0'), cli('-s', 'slow0', 'mail', '--json').stdout
            print('PASS: a bee that took its briefing and stopped is told as done', flush=True)

            # Never takes its briefing: never "done", in list or to the keeper.
            result = spawn('deaf', 'deaf', 0.5, began=False)
            assert 'has not begun' in result.stderr, result.stderr
            assert 'send --pane 0 --append' in result.stderr, result.stderr
            print('PASS: spawn says a bee whose briefing stands unsent has not begun '
                  f'(exit 1): {result.stderr.splitlines()[0]}', flush=True)
            seen = set()
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline:
                seen.add(state('deaf'))
                time.sleep(0.5)
            # No input line in sight: nothing is typed in, and spawn says that
            # instead of sending its reader to press Enter there.
            result = spawn('hidden', 'hidden', 0.5, began=False)
            assert 'nothing was typed in' in result.stderr, result.stderr
            assert 'imkr mail' in result.stderr and 'send --pane' not in result.stderr, result.stderr
            assert observed('hidden') == {'accepted': [], 'lost': 0, 'input': ''}, observed('hidden')
            print('PASS: spawn says that a briefing held back was not typed in', flush=True)
            got = observed('deaf')
            assert not got['accepted'], got
            assert 'Read your briefing' in got['input'], got
            assert 'done' not in seen, seen
            assert not told_done('deaf'), told_done('deaf')
            print(f'PASS: a bee that never took its briefing showed {sorted(map(str, seen))}, '
                  'never done, and its keeper was not told done', flush=True)
        finally:
            for name in started:
                cli('-s', name, 'kill-server')
            assert not notify_log.exists(), 'unexpected notification intercepted by the test shim'


if __name__ == '__main__':
    run(str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve()),
        int(sys.argv[2]) if len(sys.argv) > 2 else 5)

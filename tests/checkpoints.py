#!/usr/bin/env python3
"""`imkr checkpoints` against a real server: taken after an agent's turn,
restored only while no agent works in the folder, undone again.

    cargo build && python3 tests/checkpoints.py [target/debug/imkr]

Own world (HOME, config, state, runtime folder, repository), a fake agent, no
account. Takes about ten seconds.
"""
import json
import os
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

# Says by hook what the file `state` tells it to.
FAKE_AGENT = r'''#!/usr/bin/env python3
import os, subprocess, time
from pathlib import Path
world = Path(os.environ['CHECKPOINTS_WORLD']); said = ''
print('fake agent', flush=True)
while True:
    state = (world / 'state').read_text().strip()
    if state != said:
        subprocess.run([os.environ['CHECKPOINTS_IMKR'], 'status', state], stdin=subprocess.DEVNULL)
        said = state
    time.sleep(.05)
'''


def run(binary):
    with tempfile.TemporaryDirectory(prefix='imkr-cp-') as folder:
        world = Path(folder)
        for name in ('bin', 'home', 'config', 'state-dir', 'run', 'repo'):
            (world / name).mkdir()
        (world / 'run').chmod(0o700)
        (world / 'imkr.toml').write_text('notifications = "off"\ncheckpoints = true\n')
        (world / 'state').write_text('idle')
        called = world / 'notify.log'
        for name, text in (('notify-send', f'#!/bin/sh\necho x >> "{called}"\n'), ('claude', FAKE_AGENT)):
            (world / 'bin' / name).write_text(text)
            (world / 'bin' / name).chmod(0o755)
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(('IMKR', 'CLAUDE', 'GIT_', 'DBUS_'))
               and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
        env.update(HOME=str(world / 'home'), XDG_CONFIG_HOME=str(world / 'config'),
                   XDG_STATE_HOME=str(world / 'state-dir'), XDG_RUNTIME_DIR=str(world / 'run'),
                   IMKR_CONFIG=str(world / 'imkr.toml'), SHELL='/bin/sh', TERM='xterm-256color',
                   PATH=f"{world / 'bin'}:{os.environ['PATH']}",
                   DBUS_SESSION_BUS_ADDRESS=f'unix:path={world}/no-session-bus',
                   DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={world}/no-system-bus',
                   CHECKPOINTS_WORLD=str(world), CHECKPOINTS_IMKR=binary)
        assert shutil.which('notify-send', path=env['PATH']) == str(world / 'bin/notify-send')
        repo = world / 'repo'

        def imkr(*args):
            return subprocess.run([binary, *args], cwd=repo, env=env, text=True, timeout=20,
                                  stdin=subprocess.DEVNULL, capture_output=True)

        def git(*args):
            done = subprocess.run(['git', '-c', 'user.name=t', '-c', 'user.email=t@t', *args],
                                  cwd=repo, env=env, text=True, capture_output=True, check=True)
            return done.stdout

        def until(what, label):
            end = time.monotonic() + 15
            while not what():
                assert time.monotonic() < end, f'{label}\n{imkr("checkpoints").stdout}'
                time.sleep(.1)

        def agent(state):
            (world / 'state.new').write_text(state)
            (world / 'state.new').replace(world / 'state')
            shown = ('idle', 'done') if state == 'idle' else (state,)
            def seen():
                panes = json.loads(imkr('-s', 'api', 'list', '--json').stdout or '[]')
                return any(pane['state'] in shown for pane in panes)
            until(seen, state)

        git('init', '-q', '-b', 'main')
        (repo / 'a.txt').write_text('start\n')
        git('add', '.')
        git('commit', '-qm', 'start')
        try:
            started = imkr('-s', 'api', 'new', '--start', '--window', '0', '--dir', str(repo), '--',
                           str(world / 'bin/claude'))
            assert started.returncode == 0, started.stderr
            agent('idle')
            # Two turns, each leaves a checkpoint. An agent nobody asked
            # anything has had no turn.
            asked = imkr('-s', 'api', 'send', '--append', '--pane', '0', 'go on')
            assert asked.returncode == 0, asked.stderr
            for n in (1, 2):
                agent('working')
                time.sleep(.6)  # seen working, by a tick of the server
                (repo / 'a.txt').write_text(f'turn {n}\n')
                agent('idle')
                until(lambda: 'turn done' in imkr('checkpoints').stdout
                      and f'   {n}  ' in imkr('checkpoints').stdout, f'checkpoint {n}')
            shown = imkr('checkpoints', 'diff', '1')
            assert '-turn 1' in shown.stdout and '+turn 2' in shown.stdout, shown
            print('PASS: a checkpoint after each turn, numbered, with its diff', flush=True)

            (repo / 'mine.txt').write_text('never committed\n')
            for state in ('working', 'blocked'):
                agent(state)
                refused = imkr('checkpoints', 'restore', '1', '--yes')
                assert refused.returncode != 0 and f'is {state} in this folder' in refused.stderr, refused
                assert (repo / 'a.txt').read_text() == 'turn 2\n'
            agent('idle')
            print('PASS: no restore while the agent works or asks, not with --yes either', flush=True)

            # A session that takes the question and never answers.
            with socket.socket(socket.AF_UNIX) as mute:
                mute.bind(str(world / 'run/imkr/mute.sock'))
                mute.listen(8)
                start = time.monotonic()
                refused = imkr('checkpoints', 'restore', '1', '--yes')
                assert refused.returncode != 0 and 'mute does not answer' in refused.stderr, refused
                asked = imkr('checkpoints', 'restore', '1')
                assert 'mute does not answer' in asked.stderr and 'Bring the files back?' in asked.stdout, asked
                assert time.monotonic() - start < 15
                assert (repo / 'a.txt').read_text() == 'turn 2\n'
            (world / 'run/imkr/mute.sock').unlink()
            print('PASS: a session that does not answer: refused with --yes, said before the question', flush=True)

            asked = imkr('checkpoints', 'restore', '1')
            assert 'removes      mine.txt' in asked.stdout and 'nothing was touched' in asked.stdout, asked
            assert (repo / 'a.txt').read_text() == 'turn 2\n'
            done = imkr('checkpoints', 'restore', '1', '--yes')
            assert done.returncode == 0, done.stderr
            assert (repo / 'a.txt').read_text() == 'turn 1\n' and not (repo / 'mine.txt').exists()
            undo = done.stdout.strip().splitlines()[-1].split('imkr ', 1)[1].split()
            undone = imkr(*undo, '--yes')
            assert undone.returncode == 0, undone.stderr
            assert (repo / 'a.txt').read_text() == 'turn 2\n'
            assert (repo / 'mine.txt').read_text() == 'never committed\n'
            assert git('log', '--format=%s').split() == ['start']
            (repo / 'b c.txt').write_text('later\n')
            one = imkr('checkpoints', 'restore', '1', '--yes', '--', 'a.txt', 'b c.txt')
            assert one.stdout.strip().endswith("-- a.txt 'b c.txt'"), one
            (repo / 'mine.txt').write_text('changed since\n')
            undone = imkr('checkpoints', 'restore', '--yes', *shlex.split(one.stdout.strip().split('restore ')[-1]))
            assert undone.returncode == 0, undone.stderr
            assert (repo / 'a.txt').read_text() == 'turn 2\n' and (repo / 'b c.txt').read_text() == 'later\n'
            assert (repo / 'mine.txt').read_text() == 'changed since\n'
            print('PASS: asked, restored, undone; a new file came back, no commit on the branch', flush=True)
            assert not called.exists(), 'a desktop notification was sent'
        finally:
            imkr('-s', 'api', 'kill-server')


if __name__ == '__main__':
    run(str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve()))

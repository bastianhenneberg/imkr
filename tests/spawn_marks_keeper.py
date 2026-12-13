#!/usr/bin/env python3
"""A session that starts a bee with `imkr spawn` is a keeper's from then on.
Run after cargo build; stdlib only.

Measured on 13.12.2026: a session that was not begun with `imkr keeper` started
bees and was still listed without `keeper` (no ⚑ in the app, the sidebar or
the bar), as only `imkr keeper` and `--mark` set it.

Checks: `boss`, a plain session, starts a bee from its pane: `ls --json` says
`keeper: true` and its bar shows ⚑ instead of ⬢. A bee (a session started
for another) that starts a bee stays a bee: in the session list (Ctrl+B S) it
sits under its keeper, its own bee nested one step deeper. A session unmarked
by hand stays unmarked when it starts another bee. A session already a
keeper stays one.

No login, network endpoint, real config, or existing imkr server is used.
Desktop isolation: notifications off, PATH notify-send shim, private DBus/runtime.
"""
import fcntl
import json
import os
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import time
import tomllib
from pathlib import Path

# An agent that is ready at once and takes its briefing.
FAKE = r'''#!/usr/bin/python3
import json, os, select, subprocess, sys, termios, tty
tty.setraw(0, termios.TCSANOW)
def hook(state, event):
    data = {'hook_event_name': event, 'session_id': 'fake-' + os.environ['IMKR_PANE']}
    subprocess.run(['imkr', 'status', state, '--pane', os.environ['IMKR_PANE']],
                   input=json.dumps(data), text=True, capture_output=True, timeout=10)
h, w = os.get_terminal_size(0).lines, os.get_terminal_size(0).columns
rule = '─' * (w - 1)
sys.stdout.write(f'\x1b[2J\x1b[1;1H Fake agent\x1b[{h-4};1H{rule}\x1b[{h-3};1H❯ '
                 f'\x1b[{h-2};1H{rule}\x1b[{h-1};1H  ? for shortcuts\x1b[{h-3};3H')
sys.stdout.flush()
hook('idle', 'SessionStart')
while True:
    if select.select([0], [], [], 0.2)[0] and '\r' in os.read(0, 65536).decode(errors='replace'):
        hook('working', 'UserPromptSubmit')
        hook('idle', 'Stop')
'''


def run(binary):
    with tempfile.TemporaryDirectory(prefix='imkr-spawn-keeper-') as folder:
        root = Path(folder)
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        (bin_dir / 'imkr').symlink_to(binary)
        fake = root / 'agent' / 'claude'
        fake.parent.mkdir()
        fake.write_text(FAKE)
        fake.chmod(0o755)
        work = root / 'work'
        work.mkdir()
        config = root / 'config.toml'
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
                   IMKR_CONFIG=str(config), SPAWN_TEST_NOTIFY_LOG=str(notify_log),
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

        def cli(*args, extra=None, timeout=30):
            return subprocess.run([str(binary), *args], env={**env, **(extra or {})},
                                  text=True, capture_output=True, timeout=timeout)

        def sessions():
            out = cli('ls', '--json')
            assert out.returncode == 0, out.stderr
            return {s['name']: s for s in json.loads(out.stdout)}

        def keeper(name):
            return sessions()[name].get('keeper', False)

        started = []

        def start(name):
            result = cli('-s', name, 'new', '--start', '--', 'sh', '-c', 'exec cat')
            assert result.returncode == 0, result.stderr
            started.append(name)

        def spawn(bee, by):
            """`imkr spawn` as typed in pane 0 of session `by`."""
            started.append(bee)
            result = cli('spawn', bee, '--brief', str(brief), '--dir', str(work),
                         extra={'IMKR_SESSION': by, 'IMKR_PANE': '0'}, timeout=120)
            assert result.returncode == 0, result.stderr
            return result

        def screen(raw, rows=30, cols=100):
            """The terminal's lines after `raw`: text placed by cursor moves."""
            grid = [[' '] * cols for _ in range(rows)]
            row = col = 0
            for m in re.finditer(r'\x1b\[([0-9;?]*)([A-Za-z])|\x1b[^\[]|([^\x1b])', raw):
                if m.group(3) is not None:
                    ch = m.group(3)
                    if ch == '\r':
                        col = 0
                    elif ch == '\n':
                        row = min(row + 1, rows - 1)
                    elif ch >= ' ' and col < cols:
                        grid[row][col] = ch
                        col += 1
                elif m.group(2) == 'H':
                    parts = (m.group(1) or '1;1').split(';')
                    row = min(int(parts[0] or 1), rows) - 1
                    col = min(int(parts[1] if len(parts) > 1 and parts[1] else 1), cols) - 1
            return [''.join(line).rstrip() for line in grid]

        def picker(name, wanted):
            """Session `name`'s list of sessions (Ctrl+B S) as a client draws it."""
            pid, fd = pty.fork()
            if pid == 0:
                fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack('HHHH', 30, 100, 0, 0))
                os.execve(str(binary), [str(binary), '-s', name], env)
            seen = b''
            sent = False
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                if select.select([fd], [], [], 0.2)[0]:
                    try:
                        seen += os.read(fd, 65536)
                    except OSError:
                        break
                if not sent and f' {name} '.encode() in seen:
                    time.sleep(0.5)
                    os.write(fd, b'\x02S')
                    sent = True
                lines = screen(seen.decode(errors='replace'))
                if sent and all(any(w in line for line in lines) for w in wanted):
                    break
            os.kill(pid, 9)
            os.waitpid(pid, 0)
            os.close(fd)
            return screen(seen.decode(errors='replace'))

        def badge(name):
            """The bar of session `name` as a client draws it."""
            pid, fd = pty.fork()
            if pid == 0:
                # A real size: a new pty has none, and the bar needs room.
                fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack('HHHH', 30, 100, 0, 0))
                os.execve(str(binary), [str(binary), '-s', name], env)
            seen = b''
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                if select.select([fd], [], [], 0.2)[0]:
                    try:
                        seen += os.read(fd, 65536)
                    except OSError:
                        break
                if f' {name} '.encode() in seen and (b'\xe2\x9a\x91' in seen
                                                     or b'\xe2\xac\xa2' in seen):
                    time.sleep(0.5)
                    break
            os.kill(pid, 9)
            os.waitpid(pid, 0)
            os.close(fd)
            text = seen.decode(errors='replace')
            has_flag, has_hex = f'⚑ {name} ' in text, f'⬢ {name} ' in text
            assert has_flag != has_hex, (has_flag, has_hex, text[-400:])
            return '⚑' if has_flag else '⬢'

        try:
            start('boss')
            assert not keeper('boss')
            assert badge('boss') == '⬢'
            print('before: boss is no keeper, its bar shows ⬢', flush=True)

            spawn('bee1', 'boss')
            assert keeper('boss'), sessions()['boss']
            assert badge('boss') == '⚑'
            assert not keeper('bee1')
            print('PASS: boss started bee1 and is a keeper, its bar shows ⚑', flush=True)

            # A bee that starts a bee stays a bee: under its keeper, its
            # own bee nested below it.
            spawn('bee2', 'bee1')
            now = sessions()
            assert not now['bee1'].get('keeper'), now['bee1']
            assert now['bee1'].get('by', '').endswith(':boss/0'), now['bee1']
            assert now['bee2'].get('by', '').endswith(':bee1/0'), now['bee2']
            lines = picker('boss', ['this session', '↳ bee1', '↳ bee2'])
            row = {n: next((i, line) for i, line in enumerate(lines) if n in line)
                   for n in ('this session', '↳ bee1', '↳ bee2')}
            (r0, boss_line), (r1, line1), (r2, line2) = (row['this session'], row['↳ bee1'],
                                                         row['↳ bee2'])
            assert '⚑ boss' in boss_line, boss_line
            assert '⚑' in boss_line and '⚑' not in line1, (boss_line, line1)
            assert r0 < r1 < r2, (r0, r1, r2)
            assert line2.index('↳') == line1.index('↳') + 2, (line1, line2)
            print('PASS: bee1 started bee2 and stays a bee; the list shows', flush=True)
            for line in (boss_line, line1, line2):
                print('    ' + line.strip(' │'), flush=True)

            # Already a keeper: stays one.
            spawn('bee3', 'boss')
            assert keeper('boss')
            print('PASS: boss, already a keeper, stays one', flush=True)

            # Taken off by hand: another bee does not put it back.
            out = cli('keeper', '--unmark', 'boss')
            assert out.returncode == 0, out.stderr
            spawn('bee4', 'boss')
            assert not keeper('boss'), sessions()['boss']
            print('PASS: boss, unmarked by hand, stays unmarked after bee4', flush=True)
        finally:
            for name in started:
                cli('-s', name, 'kill-server')
            assert not notify_log.exists(), 'unexpected notification intercepted by the test shim'


if __name__ == '__main__':
    run(str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve()))

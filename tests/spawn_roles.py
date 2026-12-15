#!/usr/bin/env python3
"""`imkr spawn --role`: a bee gets its roles' text in front of its briefing.
Run after cargo build; stdlib only.

Checks, in a test world of its own: `imkr roles` lists the built-in roles
and one of the project's (.imkr/roles/) and one of the user's (roles/
beside the config) with the layer each comes from, the project's over a
built-in one. `imkr spawn bee --role builder+android --brief brief.md`
starts a bee whose agent shows (its pane, read with `imkr read`) the
builder text, the project's android text, the skills line and then the
briefing, in that order, and `--role reviewer+android --print` shows those roles
in front of the review briefing imkr writes; the agent the role suggests (rolebot, one of
[agent_commands]) starts it, not the caller's. An
unknown role starts nothing and says which roles there are.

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

# An agent that is ready at once, and when a briefing comes prints the
# file the message names, so the pane shows what the bee got.
FAKE = r'''#!/usr/bin/python3
import json, os, re, select, subprocess, sys, termios, tty
tty.setraw(0, termios.TCSANOW)
def hook(state, event):
    data = {'hook_event_name': event, 'session_id': 'fake-' + os.environ['IMKR_PANE']}
    subprocess.run(['imkr', 'status', state, '--pane', os.environ['IMKR_PANE']],
                   input=json.dumps(data), text=True, capture_output=True, timeout=10)
h, w = os.get_terminal_size(0).lines, os.get_terminal_size(0).columns
rule = '─' * (w - 1)
def prompt():
    sys.stdout.write(f'\x1b[{h-4};1H{rule}\x1b[{h-3};1H❯ \x1b[K'
                     f'\x1b[{h-2};1H{rule}\x1b[{h-1};1H  ? for shortcuts\x1b[{h-3};3H')
    sys.stdout.flush()
sys.stdout.write('\x1b[2J\x1b[1;1H AGENT=' + os.path.basename(sys.argv[0]) + '\r\n')
prompt()
hook('idle', 'SessionStart')
line = ''
while True:
    if not select.select([0], [], [], 0.2)[0]:
        continue
    line += os.read(0, 65536).decode(errors='replace')
    if '\r' not in line:
        continue
    hook('working', 'UserPromptSubmit')
    m = re.search(r'(/\S+\.md)', line)
    line = ''
    text = open(m.group(1)).read() if m else 'NO BRIEFING PATH'
    # The whole briefing, from the top; no input line drawn over it.
    sys.stdout.write('\x1b[2J\x1b[1;1H' + text.replace('\n', '\r\n'))
    sys.stdout.flush()
    hook('idle', 'Stop')
'''


def run(binary):
    with tempfile.TemporaryDirectory(prefix='imkr-spawn-roles-') as folder:
        root = Path(folder)
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        (bin_dir / 'imkr').symlink_to(binary)
        agents = root / 'agent'
        agents.mkdir()
        for name in ('claude', 'rolebot'):
            fake = agents / name
            fake.write_text(FAKE)
            fake.chmod(0o755)
        work = root / 'work'
        (work / '.imkr' / 'roles').mkdir(parents=True)
        subprocess.run(['git', 'init', '-q', str(work)], check=True)
        (work / '.imkr' / 'roles' / 'android.md').write_text(
            '---\ndescription: the Android app\ninherits: builder\n'
            'skills: android-app-setup, android-security\nagent: rolebot\n---\n'
            'ANDROID-RULES: run android/build.sh.\n')
        (work / '.imkr' / 'roles' / 'writer.md').write_text('PROJECT-WRITER\n')
        cfg = root / 'cfg' / 'imkr'
        (cfg / 'roles').mkdir(parents=True)
        (cfg / 'roles' / 'mine.md').write_text('USER-ROLE\n')
        config = cfg / 'config.toml'
        config.write_text('notifications = "off"\n'
                          f'[agent_commands]\nclaude = "{agents / "claude"}"\n'
                          f'rolebot = "{agents / "rolebot"}"\n')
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
        brief.write_text('# Task\n\nBRIEF-TEXT: answer OK.\n')

        def cli(*args, timeout=30):
            return subprocess.run([str(binary), *args], env=env, cwd=work,
                                  text=True, capture_output=True, timeout=timeout)

        started = []
        try:
            out = cli('roles', '--json')
            assert out.returncode == 0, out.stderr
            listed = {r['name']: r for r in json.loads(out.stdout)}
            assert sorted(listed) == ['android', 'builder', 'mine', 'pentester',
                                      'reviewer', 'writer'], sorted(listed)
            assert listed['builder']['layer'] == 'built-in'
            assert listed['mine']['layer'] == 'user'
            assert listed['android']['layer'] == 'project'
            assert listed['android']['agent'] == 'rolebot'
            assert listed['writer']['layer'] == 'project'
            assert listed['writer']['hides'] == ['built-in'], listed['writer']
            out = cli('roles')
            print('imkr roles:\n' + out.stdout, flush=True)
            print('PASS: imkr roles lists each role with its layer', flush=True)

            out = cli('spawn', 'nobee', '--role', 'builder+andriod', '--brief', str(brief))
            assert out.returncode != 0
            assert 'no role "andriod"' in out.stderr and 'android, builder' in out.stderr, \
                out.stderr
            assert cli('ls', '--json').stdout.strip() in ('', '[]'), cli('ls', '--json').stdout
            print('PASS: an unknown role starts nothing: ' + out.stderr.strip(), flush=True)

            started.append('bee')
            out = cli('spawn', 'bee', '--role', 'builder+android', '--brief', str(brief),
                      '--dir', str(work), '--json', timeout=120)
            assert out.returncode == 0, out.stderr
            spawned = json.loads(out.stdout)
            assert spawned['agent_from'] == 'role', spawned
            text = ''
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                read = cli('read', 'bee/0', '--lines', '60')
                text = read.stdout
                if 'BRIEF-TEXT' in text:
                    break
                time.sleep(0.3)
            print('the bee\'s pane:\n' + text, flush=True)
            assert 'AGENT=rolebot' in text, text
            marks = ['# Role: builder', 'ANDROID-RULES', 'Skills to load: android-app-setup, '
                     'android-security.', '# Task', 'BRIEF-TEXT']
            places = [text.find(m) for m in marks]
            assert all(p >= 0 for p in places), list(zip(marks, places))
            assert places == sorted(places), list(zip(marks, places))
            assert text.count('# Role: builder') == 1, text
            print('PASS: the bee got builder, android, the skills and then its briefing,'
                  ' in rolebot, the agent the role suggests', flush=True)

            out = cli('spawn', 'rev0', '--role', 'reviewer')
            assert out.returncode != 0 and 'needs --commits' in out.stderr, out.stderr
            print('PASS: a reviewer without --commits or --brief is told what it needs',
                  flush=True)

            # A reviewer's briefing, written by imkr: its roles in front.
            git = ['git', '-C', str(work), '-c', 'user.name=t', '-c', 'user.email=t@t']
            (work / 'a.txt').write_text('a\n')
            subprocess.run([*git, 'add', '.'], check=True)
            subprocess.run([*git, 'commit', '-qm', 'a'], check=True)
            out = cli('spawn', 'rev', '--role', 'reviewer+android', '--commits', 'HEAD',
                      '--dir', str(work), '--print')
            assert out.returncode == 0, out.stderr
            marks = ['# Role: reviewer', '# Role: builder', 'ANDROID-RULES', 'Skills to load',
                     'Prüfauftrag']
            places = [out.stdout.find(m) for m in marks]
            assert all(p >= 0 for p in places) and places == sorted(places), \
                list(zip(marks, places))
            print('PASS: a review bee\'s briefing has reviewer and android in front', flush=True)
        finally:
            for name in started:
                cli('-s', name, 'kill-server')
            assert not notify_log.exists(), 'unexpected notification intercepted by the test shim'


if __name__ == '__main__':
    run(str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve()))

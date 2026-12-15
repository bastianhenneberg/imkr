#!/usr/bin/env python3
"""`imkr spawn`, and a session brought back, where the shell asks something
before its prompt.
Run after cargo build; stdlib only; needs zsh.

Bug #1857: oh-my-zsh asked "Would you like to update? [Y/n]" as the new
shell started. spawn typed the agent's command line in at once, the
question took its first character as the answer, the shell said
"command not found: d", and spawn waited out its limit; the briefing
never arrived. The shell here asks the same way (`read -r -k 1` in its
.zshrc, as oh-my-zsh does) and notes the key it got.

A session brought back after its server died typed its agents' resume
commands into the new shells at once the same way; the restore case kills a
bee's server, lets its shell ask, and starts the session again.

Checks: nothing imkr types answers the question; spawn says within
seconds that the shell asks (exit 1, with what to send afterwards)
instead of waiting; once the question is answered the agent starts by
itself and takes the briefing sent as told. A shell whose rc file is
slow but asks nothing still gets its bee started and briefed (exit 0), in
zsh, bash, sh and bash without its line editor (as dash). Restored, the
resume command waits for the answer and then brings the agent back.

No login, network endpoint, real config, or existing imkr server is used.
Desktop isolation: notifications off, PATH notify-send shim, private DBus/runtime.
"""
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

from spawn_slow_start import FAKE

ZSHRC = r'''
sleep "$(cat "$SPAWN_TEST_ROOT/rc-sleep")"
if [[ -e "$SPAWN_TEST_ROOT/ask" ]]; then
  print -n "[oh-my-zsh] Would you like to update? [Y/n] "
  read -r -k 1 option
  print -r -- "$option" > "$SPAWN_TEST_ROOT/answer-$SPAWN_TEST_NAME"
  print
fi
PS1='probe%# '
'''

# The same for bash: `read -n 1` reads one key, as zsh's `read -k`.
BASHRC = r'''
sleep "$(cat "$SPAWN_TEST_ROOT/rc-sleep")"
if [ -e "$SPAWN_TEST_ROOT/ask" ]; then
  read -r -n 1 -p "Would you like to update? [Y/n] " option
  printf '%s\n' "$option" > "$SPAWN_TEST_ROOT/answer-$SPAWN_TEST_NAME"
  echo
fi
PS1='probe$ '
'''


def run(binary):
    zsh = shutil.which('zsh')
    assert zsh, 'zsh is needed for this test'
    with tempfile.TemporaryDirectory(prefix='imkr-spawn-asks-') as folder:
        root = Path(folder)
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        (bin_dir / 'imkr').symlink_to(binary)
        agent_dir = root / 'agent'
        agent_dir.mkdir()
        fake = agent_dir / 'claude'
        fake.write_text(FAKE)
        fake.chmod(0o755)
        for name, value in (('mode', 'normal'), ('slow', '0.5'), ('late', '0')):
            (root / name).write_text(value)
        zdot = root / 'zdot'
        zdot.mkdir()
        (zdot / '.zshrc').write_text(ZSHRC)
        (root / '.bashrc').write_text(BASHRC)
        # The first shell is a login shell: bash reads this, as usual setups.
        (root / '.bash_profile').write_text('. ~/.bashrc\n')
        bash = shutil.which('bash')
        # bash without its line editor: a shell that never shows its
        # prompt (no bracketed paste, a terminal that reads lines), as dash.
        noediting = bin_dir / 'bash-noediting'
        noediting.write_text(f'#!/bin/sh\nexec {bash} --noediting -i "$@"\n')
        noediting.chmod(0o755)
        shells = {'zsh': zsh, 'bash': bash, 'noediting': str(noediting), 'sh': '/bin/sh'}
        work = root / 'work'
        work.mkdir()
        config = root / 'config.toml'
        config.write_text('notifications = "off"\n'
                          f'[agent_commands]\nclaude = "{fake}"\n'
                          f'[resume_commands]\nclaude = "{fake} --resume {{session}}"\n')
        notify_log = root / 'intercepted-notifications.log'
        notify = bin_dir / 'notify-send'
        notify.write_text('#!/bin/sh\nprintf "%s\\n" intercepted >> "$SPAWN_TEST_NOTIFY_LOG"\n')
        notify.chmod(0o755)
        runtime = root / 'runtime'
        runtime.mkdir(mode=0o700)
        blocked_session = root / 'no-session-bus'
        blocked_system = root / 'no-system-bus'
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'ZSH'))
               and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY', 'ZDOTDIR')}
        env.update(HOME=folder, SHELL=zsh, ZDOTDIR=str(zdot),
                   XDG_STATE_HOME=str(root / 'state'),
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

        def cli(*args, timeout=30):
            return subprocess.run([str(binary), *args], env=env, text=True,
                                  capture_output=True, timeout=timeout)

        def observed(name):
            try:
                return json.loads((root / f'{name}.json').read_text())
            except (FileNotFoundError, json.JSONDecodeError):
                return {'accepted': [], 'lost': 0, 'input': ''}

        def answer(name):
            path = root / f'answer-{name}'
            return path.read_text().strip() if path.exists() else None

        def wait(what, within):
            deadline = time.monotonic() + within
            while time.monotonic() < deadline:
                if what():
                    return True
                time.sleep(0.2)
            return what()

        started = []

        def spawn(name, asks, rc_sleep, shell='zsh'):
            env['SHELL'] = shells[shell]
            (root / 'rc-sleep').write_text(str(rc_sleep))
            (root / 'ask').unlink(missing_ok=True)
            if asks:
                (root / 'ask').write_text('')
            env['SPAWN_TEST_NAME'] = name
            started.append(name)
            began = time.monotonic()
            result = cli('spawn', name, '--brief', str(brief), '--dir', str(work),
                         '--keeper', 'k', '--by', 'claude@nowhere-test:k/0', timeout=150)
            return result, time.monotonic() - began

        def screen_of(name):
            return cli('-s', name, 'read', '--pane', '0').stdout

        def asks(name, shell):
            # The shell asks and nobody answers yet.
            result, took = spawn(name, True, 0.5, shell)
            screen = screen_of(name)
            print(f'{name}: exit {result.returncode} after {took:.1f}s\n{result.stderr}'
                  f'--- its pane ---\n{screen}', flush=True)
            assert result.returncode == 1, (result.stdout, result.stderr)
            assert 'asks something first' in result.stderr, result.stderr
            assert took < 60, f'waited {took:.0f}s instead of saying the shell asks'
            assert answer(name) is None, f'imkr answered the question: {answer(name)!r}'
            assert 'command not found' not in screen, screen
            assert not observed(name)['accepted'], observed(name)
            print('PASS: nothing typed answered the question, spawn said the shell asks '
                  f'after {took:.1f}s', flush=True)

            # Answered by hand: the agent starts by itself, and the briefing
            # sent as spawn said goes off.
            sent = cli('-s', name, 'send', '--pane', '0', '--no-enter', '--append', 'n')
            assert sent.returncode == 0, sent.stderr
            assert wait(lambda: answer(name) == 'n', 10), answer(name)
            assert wait(lambda: (root / f'{name}.json').exists()
                        and 'Fake Claude Code' in screen_of(name), 20), \
                screen_of(name)
            then = next(line.split('then:', 1)[1].strip()
                        for line in result.stderr.splitlines() if 'then:' in line)
            words = shlex.split(then)
            assert words[:2] == ['imkr', 'msg'], then
            # The message goes from the keeper's side; nobody is the sender here.
            msg = cli(*words[1:])
            assert msg.returncode == 0, msg.stderr
            assert wait(lambda: any('Read your briefing' in a
                                    for a in observed(name)['accepted']), 30), observed(name)
            print(f'PASS: answered "n", the agent started and took its briefing '
                  f'{observed(name)["accepted"]}', flush=True)
            print('--- its pane after ---\n' + screen_of(name), flush=True)

        def server_of(name):
            """The PID of this world's server of session `name`, by its
            environment: never a server outside the world."""
            for proc in Path('/proc').iterdir():
                if not proc.name.isdigit():
                    continue
                try:
                    argv = (proc / 'cmdline').read_bytes().split(b'\0')
                    environ = (proc / 'environ').read_bytes().split(b'\0')
                except OSError:
                    continue
                if (argv[1:2] == [b'server']
                        and f'SPAWN_TEST_ROOT={folder}'.encode() in environ
                        and f'IMKR_SESSION={name}'.encode() in environ):
                    return int(proc.name)
            return None

        def restored(shell):
            # A bee that runs, with its conversation's id saved.
            name = f'restore-{shell}'
            result, _ = spawn(name, False, 0.5, shell)
            assert result.returncode == 0, (result.stderr, screen_of(name))
            assert wait(lambda: any('Read your briefing' in a
                                    for a in observed(name)['accepted']), 10), observed(name)
            state = root / 'state' / 'imkr' / f'{name}.json'
            assert wait(lambda: state.exists() and 'fake-' + name in state.read_text(), 15), \
                (state, state.exists() and state.read_text()[:400])
            # Its server dies; as it comes back, its shell asks first.
            pid = server_of(name)
            assert pid, f'no server of {name} in this world'
            os.kill(pid, 9)
            assert wait(lambda: server_of(name) is None, 10)
            (root / 'ask').write_text('')
            (root / f'{name}.json').unlink()
            back = cli('-s', name, 'new', '--start', '--resume', '--window', '9', '--',
                       'sleep', '600')
            assert back.returncode == 0, back.stderr
            assert wait(lambda: '[Y/n]' in screen_of(name), 15), screen_of(name)
            time.sleep(5)
            screen = screen_of(name)
            print(f'{name}: restored, its pane ---\n{screen}', flush=True)
            assert answer(name) is None, f'the resume command answered: {answer(name)!r}'
            assert 'command not found' not in screen and 'no such file' not in screen, screen
            assert not (root / f'{name}.json').exists(), 'the agent ran before the answer'
            # Answered: the agent comes back by itself, in its conversation.
            sent = cli('-s', name, 'send', '--pane', '0', '--no-enter', '--append', 'n')
            assert sent.returncode == 0, sent.stderr
            assert wait(lambda: answer(name) == 'n', 10), answer(name)
            assert wait(lambda: (root / f'{name}.json').exists()
                        and 'Fake Claude Code' in screen_of(name), 30), screen_of(name)
            print(f'PASS: {shell} restored behind a question: the resume command waited for '
                  'the answer, then the agent came back', flush=True)

        try:
            for shell in ('zsh', 'bash'):
                restored(shell)

            for shell in ('zsh', 'bash', 'noediting'):
                asks(f'asks-{shell}', shell)

            # A slow rc file that asks nothing: started and briefed as ever.
            result, took = spawn('slowrc', False, 4)
            assert result.returncode == 0, (result.stderr, screen_of('slowrc'))
            # The fake notes what it took once its turn is over.
            assert wait(lambda: any('Read your briefing' in a
                                    for a in observed('slowrc')['accepted']), 10), \
                observed('slowrc')
            print(f'PASS: a slow rc file without a question: started and briefed '
                  f'in {took:.1f}s', flush=True)

            # Every shell that asks nothing starts its bee: at once where its
            # line editor shows the prompt, within the fallback where none does.
            for shell in ('bash', 'sh', 'noediting'):
                name = f'plain-{shell}'
                result, took = spawn(name, False, 0.5, shell)
                assert result.returncode == 0, (shell, result.stderr, screen_of(name))
                assert wait(lambda: any('Read your briefing' in a
                                        for a in observed(name)['accepted']), 10), observed(name)
                print(f'PASS: {shell} without a question: started and briefed in {took:.1f}s',
                      flush=True)
        finally:
            for name in started:
                cli('-s', name, 'kill-server')
            assert not notify_log.exists(), 'unexpected notification intercepted by the test shim'


if __name__ == '__main__':
    run(str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve()))

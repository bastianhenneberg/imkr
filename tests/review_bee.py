#!/usr/bin/env python3
"""End to end: a keeper starts a review bee with one command, and imkr
writes its briefing, makes its review tree and starts it there. Run after
cargo build; stdlib only:

    python3 tests/review_bee.py [path/to/imkr]

Each case prints PASS or FAIL and the run goes on. Exit status 1 when any
failed.

Two worlds of their own (here and `server`, reached through a fake ssh): HOME,
XDG_* and the runtime directory in a temporary folder, no IMKR_SOCKET
(sessions find each other by name), a config with notifications off,
notify-send replaced by a shim, the session and system bus pointed at sockets
that do not exist. The agent is a fake Claude Code (Python) that reports its
hooks through `imkr status`, and writes down what it was sent, where it runs
and its CARGO_TARGET_DIR.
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
import json, os, re, select, subprocess, sys, tty
from pathlib import Path
name = os.environ.get('IMKR_SESSION', 'agent')
root = Path(os.environ['REVIEW_TEST_ROOT']) / 'agents' / name
root.mkdir(parents=True, exist_ok=True)
imkr = os.environ['REVIEW_TEST_IMKR']
tty.setraw(0)
buf = ''; accepted = []
def save():
    # Written beside and renamed over: the test reads it while this runs.
    tmp = root/'observed.json.tmp'
    tmp.write_text(json.dumps({
        'accepted': accepted, 'cwd': os.getcwd(),
        'target': os.environ.get('CARGO_TARGET_DIR')}))
    os.replace(tmp, root/'observed.json')
def hook(state, event, **more):
    payload = dict(hook_event_name=event, session_id='session-'+name, **more)
    subprocess.run([imkr, 'status', state], input=json.dumps(payload),
                   capture_output=True, text=True)
def draw():
    h = os.get_terminal_size(0).lines
    rule = '─' * 30
    out = '\x1b[2J\x1b[H' + 'Fake Claude ready'
    out += f'\x1b[{h-4};1H{rule}\x1b[{h-3};1H❯ {buf}\x1b[{h-2};1H{rule}'
    sys.stdout.write(out); sys.stdout.flush()
draw(); save(); hook('idle', 'SessionStart')
while True:
    if select.select([0], [], [], 0.2)[0]:
        data = re.sub(r'\x1b\[[0-9;?]*[A-Za-z~]', '', os.read(0, 65536).decode(errors='replace'))
        for ch in data:
            if ch == '\r' and buf:
                accepted.append(buf)
                hook('working', 'UserPromptSubmit', prompt=buf)
                buf = ''
                save(); draw()
                hook('idle', 'Stop')
            elif ch >= ' ':
                buf += ch
        draw(); save()
'''

AGENTS = '''# Test app

## Commands

- Run tests: `cargo test`
- Lint: `cargo clippy --all-targets`
- Format: `cargo fmt`
- Serve: `npm run dev`

## Skills

- `testing-things` — tests in this app.
- `not-installed` — a skill nobody has.
'''

FAKE_SSH = r'''#!/bin/sh
# -G asks what a name stands for: as it is.
for a in "$@"; do [ "$a" = "-G" ] && { echo "hostname $(eval echo \${$#})"; exit 0; }; done
for last; do :; done
exec env HOME="$SERVER_HOME" XDG_STATE_HOME="$SERVER_HOME/state" \
  XDG_CONFIG_HOME="$SERVER_HOME/config" XDG_RUNTIME_DIR="$SERVER_RUNTIME" \
  IMKR_CONFIG="$SERVER_HOME/config.toml" IMKR_HOSTNAME=server \
  PATH="$SERVER_HOME/bin:$PATH" SHELL=/bin/sh sh -c "$last"
'''

MACHINE = 'testhost'
results = []


def check(label, ok, detail=''):
    results.append((label, ok))
    print(('PASS ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'), flush=True)


def section(text, start, end):
    """The part of `text` between headings `start` and `end`; '' without `start`."""
    _, found, rest = text.partition(start)
    return rest.partition(end)[0] if found else ''


def git(repo, *args):
    env = dict(os.environ, GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@t',
               GIT_COMMITTER_NAME='t', GIT_COMMITTER_EMAIL='t@t')
    return subprocess.run(['git', '-C', str(repo), *args], env=env, check=True,
                          capture_output=True, text=True).stdout.strip()


def run(binary):
    with tempfile.TemporaryDirectory(prefix='imkr-10628-') as folder:
        root = Path(folder)
        bin_dir = root / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'claude'
        fake.write_text(FAKE)
        fake.chmod(0o755)
        (bin_dir / 'ssh').write_text(FAKE_SSH)
        (bin_dir / 'ssh').chmod(0o755)
        notify_log = root / 'intercepted-notifications.log'
        notify = bin_dir / 'notify-send'
        notify.write_text('#!/bin/sh\nprintf "%s\\n" intercepted >> "$REVIEW_TEST_NOTIFY_LOG"\n')
        notify.chmod(0o755)
        config = root / 'config.toml'
        config.write_text(f'notifications = "off"\nname = "{MACHINE}"\n')
        runtime = root / 'run'
        runtime.mkdir(mode=0o700)
        # The other machine: its own home, runtime, state and config.
        server = root / 'server'
        (server / 'bin').mkdir(parents=True)
        (server / 'config.toml').write_text('notifications = "off"\nname = "server"\n')
        os.symlink(binary, server / 'bin' / 'imkr')
        os.symlink(fake, server / 'bin' / 'claude')
        server_runtime = root / 'srun'
        server_runtime.mkdir(mode=0o700)
        no_session_bus, no_system_bus = root / 'no-session-bus', root / 'no-system-bus'
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX',
                                    'CARGO_TARGET_DIR'))
               and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
        env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
                   XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
                   IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
                   REVIEW_TEST_ROOT=folder, REVIEW_TEST_IMKR=binary,
                   REVIEW_TEST_NOTIFY_LOG=str(notify_log),
                   SERVER_HOME=str(server), SERVER_RUNTIME=str(server_runtime),
                   PATH=str(bin_dir) + ':' + os.environ['PATH'],
                   DBUS_SESSION_BUS_ADDRESS='unix:path=' + str(no_session_bus),
                   DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + str(no_system_bus))
        # The guard, checked before any imkr process starts.
        assert tomllib.loads(config.read_text())['notifications'] == 'off'
        assert tomllib.loads((server / 'config.toml').read_text())['notifications'] == 'off'
        assert shutil.which('notify-send', path=env['PATH']) == str(notify)
        assert shutil.which('claude', path=env['PATH']) == str(fake)
        assert not no_session_bus.exists() and not no_system_bus.exists()
        subprocess.run(['notify-send', 'guard self-check'], env=env, check=True, timeout=5)
        assert notify_log.read_text() == 'intercepted\n'
        notify_log.unlink()

        def cli(*args, extra=None, stdin=None, timeout=60):
            return subprocess.run([binary, *args], env=dict(env, **(extra or {})), text=True,
                                  input=stdin, capture_output=True, timeout=timeout)

        def observed(name):
            try:
                return json.loads((root / 'agents' / name / 'observed.json').read_text())
            except (FileNotFoundError, json.JSONDecodeError):
                return {'accepted': []}

        def until(predicate, seconds):
            """Polls `predicate` up to `seconds`; returns its first true value, else its last."""
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                value = predicate()
                if value:
                    return value
                time.sleep(.3)
            return predicate()

        # The repository: three commits, a skill of its own, and another
        # bee's open change in the shared tree.
        repo = root / 'dev' / 'app'
        repo.mkdir(parents=True)
        git(repo, 'init', '-q', '-b', 'main')
        (repo / 'AGENTS.md').write_text(AGENTS)
        (repo / 'CLAUDE.md').write_text('@AGENTS.md\n')
        (repo / 'Cargo.toml').write_text('[package]\nname = "app"\nversion = "0.1.0"\n')
        (repo / 'package.json').write_text(
            '{"devDependencies":{"vite":"8"},'
            '"scripts":{"lint":"eslint . --fix","test":"vitest run"}}')
        skill = repo / '.claude' / 'skills' / 'testing-things'
        skill.mkdir(parents=True)
        (skill / 'SKILL.md').write_text('---\nname: testing-things\n---\n')
        (repo / 'lib.rs').write_text('one\n')
        git(repo, 'add', '-A')
        git(repo, 'commit', '-qm', 'base')
        base = git(repo, 'rev-parse', 'HEAD')
        (repo / 'lib.rs').write_text('two\n')
        git(repo, 'commit', '-qam', 'feature part one')
        (repo / 'lib.rs').write_text('three\n')
        git(repo, 'commit', '-qam', 'feature part two')
        last = git(repo, 'rev-parse', 'HEAD')
        (repo / 'lib.rs').write_text('OPEN CHANGE OF ANOTHER BEE\n')
        # Another bee's open change to the rules: not the reviewed commit's.
        (repo / 'AGENTS.md').write_text(AGENTS + '- Uncommitted: `make secret-check`\n')
        (repo / 'target').mkdir()
        (repo / 'target' / 'marker').write_text('main build')

        # The keeper: a session with a plain shell, its pane calls spawn.
        made = cli('-s', 'keeper', 'new', '--start')
        assert made.returncode == 0, made.stderr
        as_keeper = {'IMKR_SESSION': 'keeper', 'IMKR_PANE': '0'}
        try:
            # (1) Only the briefing: nothing made, nothing recorded.
            shown = cli('spawn', 'look', '--role', 'pruefer', '--commits', last, '--level', 'kurz',
                        '--dir', str(repo), '--print', extra=as_keeper)
            check('(1) --print shows the briefing, exit 0', shown.returncode == 0, shown.stderr)
            check('(1) a single commit is that one',
                  f'{base}' not in shown.stdout and last in shown.stdout
                  and 'feature part two' in shown.stdout, shown.stdout[:600])
            check('(1) short level, no full steps', 'Stufe kurz' in shown.stdout
                  and 'Abdeckung' not in shown.stdout, shown.stdout)
            check('(1) the missing skill is said on stderr',
                  'not-installed' in shown.stderr, shown.stderr)
            check('(1) nothing made', not (root / 'dev' / '.worktrees').exists()
                  and cli('ls').stdout.count('look') == 0)

            # (2) A wrong range starts nothing.
            wrong = cli('spawn', 'wrong', '--role', 'reviewer', '--commits', 'nope..HEAD',
                        '--dir', str(repo), extra=as_keeper)
            check('(2) a wrong range is refused before anything starts',
                  wrong.returncode != 0 and 'no commit' in wrong.stderr
                  and not (root / 'dev' / '.worktrees').exists(), wrong.stderr)
            no_commits = cli('spawn', 'wrong', '--role', 'reviewer', '--dir', str(repo),
                             extra=as_keeper)
            check('(2) a reviewer without --commits is refused',
                  no_commits.returncode != 0 and '--commits' in no_commits.stderr, no_commits.stderr)

            # (3) The real start.
            started = cli('spawn', 'rev', '--role', 'reviewer', '--commits', f'{base}..HEAD',
                          '--dir', str(repo), '--task', '10628', '--brief', '-',
                          stdin='Look closely at lib.rs.', extra=as_keeper, timeout=180)
            check('(3) spawn starts the review bee', started.returncode == 0
                  and started.stdout.strip() == f'{MACHINE}:rev/0',
                  f'{started.returncode} {started.stdout} {started.stderr}')
            tree = root / 'dev' / '.worktrees' / 'app' / 'review-rev'
            check('(3) the review tree stands detached on the last commit',
                  tree.is_dir() and git(tree, 'rev-parse', 'HEAD') == last
                  and git(tree, 'branch', '--show-current') == '')
            check("(3) another bee's open change is not in it",
                  (tree / 'lib.rs').read_text() == 'three\n')
            # The snapshot that showed a prompt is the one checked: a second
            # read could meet the fake writing again (the server sends Enter
            # again for a while).
            def took_a_prompt():
                now = observed('rev')
                return now if now['accepted'] else None

            waited = 30
            seen = until(took_a_prompt, waited) or observed('rev')
            first = seen['accepted'][0] if seen['accepted'] else ''
            check('(3) the bee got the briefing as its first message',
                  'Read your briefing and work through it (task #10628):' in first,
                  seen if first else f'waited {waited} s for the fake agent to take a prompt '
                  f"(accepted in {root / 'agents' / 'rev' / 'observed.json'}), none came: {seen}")
            check('(3) the bee runs in the review tree',
                  Path(seen.get('cwd', '')).resolve() == tree.resolve(), seen.get('cwd'))
            target = root / 'dev' / '.worktrees' / 'app' / '.review-target'
            check('(3) Rust builds beside, not in the main target',
                  seen.get('target') == str(target) and target.is_dir(), seen.get('target'))
            brief_path = Path(first.rsplit(': ', 1)[1]) if ': ' in first else None
            brief = brief_path.read_text() if brief_path and brief_path.exists() else ''
            check('(3) the briefing is kept for its owner only',
                  brief_path is not None and brief_path.exists()
                  and (brief_path.stat().st_mode & 0o777) == 0o600,
                  f'no briefing path after ": " in the first prompt: {first!r}' if brief_path is None
                  else f'{brief_path} missing or not 0600: {seen["accepted"]}')
            commands = section(brief, '## Prüfbefehle', '## Ablauf')
            check('(3) range fixed to ids, rules and commands named',
                  f'{base}..{last}' in brief and 'AGENTS.md' in brief
                  and '`CI=1 cargo test` — aus AGENTS.md:5' in brief
                  and '`CI=1 cargo fmt --check`' in brief
                  and commands != '' and 'npm run dev' not in commands,
                  brief[:3000] if brief else f'no briefing read (path {brief_path})')
            check("(3) read from the reviewed commit, not the shared tree's open change",
                  'secret-check' not in brief
                  and f'`{tree / "AGENTS.md"}`' in brief, commands)
            check('(3) a script that fixes is left out, one that checks is in',
                  'npm run lint' not in commands and '`CI=1 npm test` — aus package.json' in commands,
                  commands)
            check('(3) every command is followed by git status, warnings are findings',
                  'git status --short' in commands and 'Warnungen sind Funde' in commands,
                  commands)
            check('(3) skills: the repo one found, the missing one said',
                  '`testing-things` — genannt in AGENTS.md:12; da: Repo' in brief
                  and '`not-installed` — genannt in AGENTS.md:13; **fehlt**' in brief, brief)
            check("(3) the keeper's address and own words are in it",
                  f'{MACHINE}:keeper/0 --stdin' in brief
                  and 'Look closely at lib.rs.' in brief, brief[-1500:])
            check('(3) web app: the shared-tree warning',
                  f'merge-base --is-ancestor {last} HEAD' in brief, brief)
            bees = json.loads((root / 'state' / 'imkr' / 'keeper' / 'keeper' / 'bees.json').read_text())
            check("(3) noted in the keeper's bees.json",
                  any(b['name'] == 'rev' and b['task'] == 10628 for b in bees), bees)

            # (4) A second review of the same name starts nothing.
            again = cli('spawn', 'rev', '--role', 'reviewer', '--commits', last,
                        '--dir', str(repo), extra=as_keeper)
            check('(4) the same name again is refused', again.returncode != 0, again.stderr)

            # (5) The bee commits a test on its branch; the tree is found by
            # its folder's name and removed.
            git(tree, 'switch', '-qc', 'review/rev')
            (tree / 'test.rs').write_text('test\n')
            git(tree, 'add', 'test.rs')
            git(tree, 'commit', '-qm', 'test', '--only', 'test.rs')
            cli('-s', 'rev', 'kill-server')
            removed = subprocess.run([binary, 'worktree', 'rm', 'review-rev', '--force'],
                                     cwd=repo, env=env, text=True, capture_output=True, timeout=30)
            check('(5) imkr worktree rm review-NAME removes the tree',
                  removed.returncode == 0 and not tree.exists(),
                  f'{removed.stdout} {removed.stderr}')
            check('(5) the main target was not touched',
                  (repo / 'target' / 'marker').read_text() == 'main build'
                  and (repo / 'lib.rs').read_text() == 'OPEN CHANGE OF ANOTHER BEE\n')

            # (5b) The caller's CARGO_TARGET_DIR on the main target is not taken over.
            main_target = cli('spawn', 'look2', '--role', 'reviewer', '--commits', last,
                              '--dir', str(repo), '--print',
                              extra=dict(as_keeper, CARGO_TARGET_DIR=str(repo / 'target')))
            check("(5b) the main checkout's target is not the review's",
                  '.review-target' in main_target.stdout, main_target.stdout[-2500:])

            # (6) Through another machine: the briefing is made there.
            far = cli('--host', 'server', 'spawn', 'far', '--role', 'reviewer', '--commits',
                      f'{base}..{last}', '--dir', str(repo), '--print', extra=as_keeper)
            check('(6) --host: the briefing comes from the other machine',
                  far.returncode == 0 and f'{base}..{last}' in far.stdout
                  and f'{MACHINE}:keeper/0 --stdin' in far.stdout,
                  f'{far.returncode} {far.stdout[:300]} {far.stderr}')
        finally:
            for session in ('keeper', 'rev'):
                cli('-s', session, 'kill-server')
            subprocess.run(['sh', '-c', f'XDG_RUNTIME_DIR={server_runtime} HOME={server} '
                            f'XDG_STATE_HOME={server}/state IMKR_CONFIG={server}/config.toml '
                            f'{binary} kill-server'], env=env, capture_output=True)
            check('notifications stayed in the test world', not notify_log.exists()
                  or notify_log.read_text() == '')


if __name__ == '__main__':
    binary = str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve())
    run(binary)
    failed = [label for label, ok in results if not ok]
    print(f'{len(results) - len(failed)} of {len(results)} passed')
    sys.exit(1 if failed else 0)

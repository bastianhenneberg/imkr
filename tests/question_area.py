#!/usr/bin/env python3
"""End to end (`cargo build && python3 tests/question_area.py target/debug/imkr [OUT_DIR]`):
the questions to the user belong to the session, one board each, not to two panes.

(1) `imkr keeper` opens the agent and its message pane, no question panes.
(2) A new question shows as ?1 at the keeper in the sidebar and as a line in
    the session (the notification, with notifications off only that line).
(3) Ctrl+B K opens the list as a dialog over the window, Enter the question,
    an answer typed there lands on the board with where it was given, the
    keeper's agent is told, and the list comes back; Tab shows the answer.
(4) Esc closes the dialog, and with nothing open the ?1 goes.
(5) After a restart of the session (server stopped, `imkr revive`) the ?N
    and the questions are there again, the message pane runs again.
(6) Panes asked for with `imkr question pane` (or kept from before) run and
    show the board again after a restart, as the message pane does (#1780);
    a session that is no keeper's gets its ?N as well.
(7) A session that is no keeper's gets its ?N as well.
(8) The ?N is a button (` ?2 `, with `nerd_font` the speech bubble): a
    click on another session's opens its questions over this window, on
    the own session's or on the line `Ctrl+B K answers` under it the own.

OUT_DIR, when given, keeps the screens (with colours, `.ansi`, and plain).
Guard as in tests/keeper_board.py: notifications off, notify-send shim,
buses pointed at sockets that do not exist, own HOME/XDG/runtime.
"""
import json
import re
import os
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from keeper_report import FAKE  # noqa: E402

NEW = str(Path(sys.argv[1]).resolve())
OUT = Path(sys.argv[2]) if len(sys.argv) > 2 else None
MACHINE = 'testhost'

folder = tempfile.mkdtemp(prefix='imkr-11334-')
root = Path(folder)
(root / 'bin').mkdir()
# The fake Claude Code of tests/keeper_report.py, named after its session and
# saying it is idle once it started, as Claude Code's SessionStart hook does.
fake = FAKE.replace("name = sys.argv[1]", "name = os.environ.get('IMKR_SESSION', 'keeper')")
fake = fake.replace("draw(); save()\nwhile True:",
                    "draw(); save()\nhook('idle', 'SessionStart')\nwhile True:")
assert fake.count("hook('idle', 'SessionStart')") == 1
(root / 'bin' / 'claude').write_text(fake)
(root / 'bin' / 'claude').chmod(0o755)
config = root / 'config.toml'
BASE = f'notifications = "off"\nname = "{MACHINE}"\n'
config.write_text(BASE)
notify_log = root / 'notify.log'
notify = root / 'bin' / 'notify-send'
notify.write_text('#!/bin/sh\necho intercepted >> "$PROOF_NOTIFY_LOG"\n')
notify.chmod(0o755)
runtime = root / 'run'
runtime.mkdir(mode=0o700)
(root / 'work').mkdir()
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
           XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
           IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
           KEEPER_TEST_ROOT=folder, KEEPER_TEST_IMKR=NEW,
           PROOF_NOTIFY_LOG=str(notify_log), PATH=str(root / 'bin') + ':' + os.environ['PATH'],
           DBUS_SESSION_BUS_ADDRESS='unix:path=' + folder + '/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + folder + '/no-system-bus')
assert tomllib.loads(config.read_text())['notifications'] == 'off'
assert shutil.which('notify-send', path=env['PATH']) == str(notify)
assert shutil.which('claude', path=env['PATH']) == str(root / 'bin' / 'claude')
subprocess.run(['notify-send', 'self-check'], env=env, check=True)
assert notify_log.read_text() == 'intercepted\n'
notify_log.unlink()

results = []


def check(label, ok, detail=''):
    ok = bool(ok)
    results.append(ok)
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'), flush=True)


def cli(*args, stdin=None):
    return subprocess.run([NEW, *args], env=env, text=True, input=stdin,
                          capture_output=True, timeout=60)


def until(predicate, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(.3)
    return predicate()


def panes(session):
    r = cli('-s', session, 'list', '--json')
    return json.loads(r.stdout) if r.returncode == 0 and r.stdout.strip() else []


def named(session, name):
    return next((p for p in panes(session) if p.get('name') == name), None)


def board(session):
    try:
        return json.loads((root / 'state' / 'imkr' / 'questions' / f'{session}.json').read_text())
    except FileNotFoundError:
        return {}


def got(session):
    try:
        seen = json.loads((root / session / 'observed.json').read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return []
    return seen['accepted'] + seen['hooked']


tmux = ['tmux', '-L', 'imkr-11334-proof', '-f', '/dev/null']


def attach(session):
    subprocess.run(tmux + ['kill-session', '-t', session], capture_output=True)
    wrapper = root / f'attach-{session}.sh'
    wrapper.write_text('#!/bin/sh\n' + ''.join(
        f"export {k}='{v}'\n" for k, v in env.items() if "'" not in v)
        + f'exec {NEW} -s {session}\n')
    wrapper.chmod(0o755)
    subprocess.run(tmux + ['new-session', '-d', '-s', session, '-x', '150', '-y', '40',
                           str(wrapper)], check=True)
    time.sleep(2.5)


def capture(session, keep_as=None):
    plain = subprocess.run(tmux + ['capture-pane', '-p', '-t', session],
                           text=True, capture_output=True).stdout
    if OUT and keep_as:
        colours = subprocess.run(tmux + ['capture-pane', '-p', '-e', '-t', session],
                                 text=True, capture_output=True).stdout
        (OUT / f'{keep_as}.txt').write_text(plain)
        (OUT / f'{keep_as}.ansi').write_text(colours)
    return plain


def keys(session, *what, literal=False):
    args = ['-l'] if literal else []
    subprocess.run(tmux + ['send-keys', '-t', session, *args, *what], check=True)
    time.sleep(1.2)


def servers():
    """The server processes of this world, by the HOME they run with."""
    found = []
    for p in Path('/proc').iterdir():
        if not p.name.isdigit():
            continue
        try:
            environ = (p / 'environ').read_bytes().split(b'\0')
            argv = (p / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if f'HOME={folder}'.encode() in environ and argv[1:2] == [b'server']:
            found.append(int(p.name))
    return found


def server_of(session):
    for pid in servers():
        try:
            environ = (Path('/proc') / str(pid) / 'environ').read_bytes().split(b'\0')
        except OSError:  # gone meanwhile
            continue
        if f'IMKR_SESSION={session}'.encode() in environ:
            return pid
    return None


def saved(session):
    try:
        return json.loads((root / 'state' / 'imkr' / f'{session}.json').read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return {}


def restart(session):
    """Stops the session's server as a shutdown does, once it has saved
    every pane it has now (at most once a second), and brings it back."""
    running = {str(p['pane']) for p in panes(session)}
    t = time.monotonic()
    assert until(lambda: set(saved(session).get('panes', {})) == running
                 and saved(session).get('keeper'), 10), (running, saved(session))
    print(f'     ({session} saved {time.monotonic() - t:.1f} s after asked)')
    pid = server_of(session)
    assert pid, f'no server for {session}: {servers()}'
    os.kill(pid, 15)
    assert until(lambda: server_of(session) is None, 10), 'server did not stop'
    r = cli('revive', session)
    assert r.returncode == 0, (r.stdout, r.stderr)
    time.sleep(3)


def keeper(session):
    r = cli('keeper', session, '--dir', str(root / 'work'))
    assert r.returncode == 0, (r.stdout, r.stderr)


try:
    r = cli('skill', 'keeper', '--install')
    assert r.returncode == 0, r.stderr
    q = lambda *a, s='kp': cli('-s', s, 'question', *a)  # noqa: E731

    # (1) A keeper without question panes.
    keeper('kp')
    names = [p.get('name') for p in panes('kp')]
    check('(1) imkr keeper: agent and message pane, no question panes',
          'mail' in names and 'questions' not in names and 'answers' not in names, names)

    # (2) A question: ?1 at the keeper, a line in the session.
    attach('kp')
    r = q('add', '--from', 'bee api-fix', '--recommend', 'push, no merge',
          'May the bee push the branch before the release?')
    check('(2) question add prints F1 as before', r.stdout.strip() == 'F1', (r.stdout, r.stderr))
    time.sleep(.8)
    flash = capture('kp', 'kp-1-new-question')
    check('(2) the session says it: kp asks F1', 'kp asks F1' in flash, flash)
    check('(2) ?1 at the keeper in the sidebar, and the key under it',
          until(lambda: re.search(r' \?1  ⚑ kp ', capture('kp'))
                and 'Ctrl+B K answers' in capture('kp'), 8),
          capture('kp'))
    capture('kp', 'kp-2-sidebar')

    # (3) Ctrl+B K: the list as a dialog; Enter, answer, back to the list.
    keys('kp', 'C-b', 'K')
    shown = capture('kp', 'kp-3-dialog-list')
    check('(3) Ctrl+B K opens the list over the window',
          '[questions] yours' in shown and 'F1' in shown and 'May the bee push' in shown, shown)
    keys('kp', 'Enter')
    shown = capture('kp', 'kp-4-question-open')
    check('(3) Enter opens F1 whole, with the answer field',
          'F1 · open' in shown and 'Enter send' in shown, shown)
    keys('kp', 'Yes, push, but do not merge.', literal=True)
    capture('kp', 'kp-5-answer-typed')
    keys('kp', 'Enter')
    answered = until(lambda: any(x.get('state') == 'answered'
                                 for x in board('kp').get('questions', [])), 10)
    f1 = (board('kp').get('questions') or [{}])[0]
    check('(3) the answer is on the board, word for word, with where and when',
          answered and f1.get('answer') == 'Yes, push, but do not merge.'
          and f1.get('answered_by') == f'terminal on {MACHINE}' and f1.get('closed_at'), f1)
    told = until(lambda: any(f'F1 answered (dialog in the terminal on {MACHINE})' in t
                             for t in got('kp')), 20)
    check('(3) the keeper\'s agent is told, without a question pane', told, got('kp'))
    shown = capture('kp', 'kp-6-back-to-list')
    check('(3) the list is back over the window', '[questions] yours' in shown
          and 'none open' in shown, shown)
    keys('kp', 'Tab')
    shown = capture('kp', 'kp-7-your-answers')
    check('(3) Tab shows your answers', '[yours]' in shown and 'Yes, push' in shown, shown)

    # (4) Esc closes; nothing open, no mark.
    keys('kp', 'Escape')
    gone = until(lambda: '[yours]' not in capture('kp') and '?1' not in capture('kp'), 8)
    check('(4) Esc closes the dialog and the ?1 goes', gone, capture('kp'))
    capture('kp', 'kp-8-answered')
    check('(4) the Android API reads the board as before',
          (json.loads(q('ls', '--answers', '--json').stdout or '[]') or [{}])[0]
          .get('answered_by') == f'terminal on {MACHINE}')

    # (5) A restart: the question and its mark come back, the message pane runs.
    q('add', 'Which account for the next bee?')
    q('add', 'Release today or tomorrow?')
    restart('kp')
    attach('kp')
    mail = named('kp', 'mail')
    check('(5) after a restart the message pane runs again',
          mail is not None and mail.get('program') == 'imkr', panes('kp'))
    check('(5) after a restart ?2 stands at the keeper again',
          until(lambda: '?2' in capture('kp'), 8), capture('kp'))
    capture('kp', 'kp-9-after-restart')
    keys('kp', 'C-b', 'K')
    shown = capture('kp', 'kp-10-after-restart-dialog')
    check('(5) and the dialog shows both questions',
          'F2' in shown and 'F3' in shown and 'Release today' in shown, shown)
    keys('kp', 'Escape')

    # (6) Panes asked for: after a restart they still show the board.
    keeper('kp2')
    r = q('pane', s='kp2')
    names = [p.get('name') for p in panes('kp2')]
    check('(6) imkr question pane still adds the board panes when asked',
          r.returncode == 0 and 'questions' in names and 'answers' in names, (r.stderr, names))
    q('add', 'Panes question for the restart?', s='kp2')
    board_pane = (named('kp2', 'questions') or {}).get('pane')
    read = lambda: cli('read', f'{MACHINE}:kp2/{board_pane}').stdout  # noqa: E731
    filled = lambda: 'F1' in read() and re.search(r'1\s+open', read())  # noqa: E731
    # Seen as a user sees it: attached, the board has room. Without a
    # client the server is 80 columns wide and the board's column four.
    attach('kp2')
    check('(6) the question pane shows it', until(filled, 8), read())
    restart('kp2')
    attach('kp2')
    after = {p.get('name'): p for p in panes('kp2')}
    check('(6) after a restart questions, answers and mail run imkr again',
          all(after.get(n, {}).get('program') == 'imkr' for n in ('questions', 'answers', 'mail')),
          after)
    check('(6) and the question pane is filled', until(filled, 8), read())
    capture('kp2', 'kp2-panes-after-restart')

    # (7) Per session, not per keeper: a plain session asks, ?1 at it.
    r = cli('-s', 'plain', 'new', '--start', '--', 'sh')
    assert r.returncode == 0, r.stderr
    q('add', 'A question from a session that is no keeper?', s='plain')
    attach('plain')
    check('(7) a session that is no keeper\'s shows ?1 too',
          until(lambda: '?1' in capture('plain'), 8), capture('plain'))
    capture('plain', 'plain-session-asks')

    # (8) The ?N is a button. A left click as the terminal sends it (SGR).
    def at(session, pattern):
        # Where `pattern` (group 1) stands on the screen of `session`.
        for y, line in enumerate(capture(session).splitlines()):
            found = re.search(pattern, line)
            if found:
                return found.start(1), y
        return None

    def click(session, place, keep_as):
        x, y = place
        keys(session, f'\x1b[<0;{x + 1};{y + 1}M\x1b[<0;{x + 1};{y + 1}m', literal=True)
        return capture(session, keep_as)

    def opens(session, pattern, whose, text, keep_as, label):
        where = None
        check(label + ': it is there',
              until(lambda: at(session, pattern) is not None, 8), capture(session))
        where = at(session, pattern)
        shown = click(session, where, keep_as) if where else ''
        check(label + ': a click opens ' + whose + "'s questions over this window",
              f'questions of {whose}' in shown and text in shown
              and '[questions] yours' in shown, shown)
        keys(session, 'Escape')
        check(label + ': and Esc closes them', until(
            lambda: '[questions] yours' not in capture(session), 8), capture(session))

    attach('kp')
    opens('kp', r'(\?1)  plain', 'plain', 'A question from a session', 'kp-11-click-other',
          '(8) the button of another session')
    opens('kp', r' (\?2)  ⚑ kp ', 'kp', 'Release today', 'kp-12-click-own',
          '(8) the button of this session')
    opens('kp', r'(Ctrl\+B K answers)', 'kp', 'Release today', 'kp-13-click-key',
          '(8) the line Ctrl+B K answers')

    # (9) The same with nerd_font: the speech bubble. The config is read when
    # a server starts, so a new session shows it; plain and kp keep theirs.
    config.write_text(BASE + 'nerd_font = true\n')
    r = cli('-s', 'nf', 'new', '--start', '--', 'sh')
    assert r.returncode == 0, r.stderr
    q('add', 'A question with a Nerd Font?', s='nf')
    attach('nf')
    bubble = '\U000F0817'
    # With a Nerd Font the session's own icon stands before its name.
    opens('nf', '(' + bubble + r') 1  \S+ plain', 'plain', 'A question from a session',
          'nf-1-click-other', '(9) nerd_font: the button of another session')
    opens('nf', '(' + bubble + r') 1  \S+ nf ', 'nf', 'A question with a Nerd Font',
          'nf-2-click-own', '(9) nerd_font: the button of this session')
    opens('nf', r'(Ctrl\+B K answers)', 'nf', 'A question with a Nerd Font',
          'nf-3-click-key', '(9) nerd_font: the line Ctrl+B K answers')
    check('notifications never reached the desktop', not notify_log.exists())
finally:
    subprocess.run(tmux + ['kill-server'], capture_output=True)
    for s in ('kp', 'kp2', 'plain', 'nf'):
        cli('-s', s, 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)
print(f'{sum(results)} passed, {len(results) - sum(results)} failed')
sys.exit(0 if results and all(results) else 1)

"""End to end (`cargo build && python3 tests/keeper_answers.py target/debug/imkr [OLD_IMKR [OUT_DIR]]`):
the keeper notes its answers to the user's questions (`imkr answer`), the
bottom pane of the keeper window shows them, Tab there the user's answers to
the keeper's questions; `imkr question pane` opens the answers pane anew in a
window that has one. Without OLD_IMKR the first window is made by this build;
with one (e.g. v0.21.120) by that, to check an old window gets the new pane.
OUT_DIR, when given, keeps the screens. Guard as in tests/keeper_board.py: notifications
off, notify-send shim, buses pointed at sockets that do not exist, own
HOME/XDG/runtime."""
import json, os, shutil, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

# Absolute: the tmux shim below links to NEW.
NEW = str(Path(sys.argv[1]).resolve())
OLD = str(Path(sys.argv[2]).resolve()) if len(sys.argv) > 2 else NEW
OUT = Path(sys.argv[3]) if len(sys.argv) > 3 else None
MACHINE = 'proofbox'

folder = tempfile.mkdtemp(prefix='imkr-10603-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\n[sidebar]\nenabled = false\n')
notify_log = root / 'notify.log'
notify = root / 'bin' / 'notify-send'
notify.write_text('#!/bin/sh\necho intercepted >> "$PROOF_NOTIFY_LOG"\n')
notify.chmod(0o755)
(root / 'bin' / 'tmux-shim').mkdir()
os.symlink(NEW, root / 'bin' / 'tmux-shim' / 'tmux')
runtime = root / 'run'
runtime.mkdir(mode=0o700)
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
           XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
           IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh',
           PROOF_NOTIFY_LOG=str(notify_log), PATH=str(root / 'bin') + ':' + os.environ['PATH'],
           DBUS_SESSION_BUS_ADDRESS='unix:path=' + folder + '/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + folder + '/no-system-bus')
assert tomllib.loads(config.read_text())['notifications'] == 'off'
assert shutil.which('notify-send', path=env['PATH']) == str(notify)
subprocess.run(['notify-send', 'self-check'], env=env, check=True)
assert notify_log.read_text() == 'intercepted\n'
notify_log.unlink()

results = []
def check(label, ok, detail=''):
    results.append(ok)
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'))

def cli(binary, *args, stdin=None, extra=None):
    e = dict(env, **(extra or {}))
    return subprocess.run([binary, *args], env=e, text=True, input=stdin,
                          capture_output=True, timeout=30)

def keep(name, text):
    if OUT:
        (OUT / name).write_text(text)

def panes(session):
    return json.loads(cli(NEW, '-s', session, 'list', '--json').stdout)

def named(session, name):
    return next((p['pane'] for p in panes(session) if p.get('name') == name), None)

def keeper_like(session, question_binary):
    """agent | mail, then the board as that binary opens it."""
    r = cli(NEW, '-s', session, 'new', '--start', '--', 'sh', '-c', 'echo AGENT; exec cat')
    assert r.returncode == 0, r.stderr
    shim = str(root / 'bin' / 'tmux-shim' / 'tmux')
    s = dict(IMKR_SESSION=session)
    r = cli(shim, 'split-window', '-t', '%0', NEW, 'mail', '--follow', '0', extra=s)
    assert r.returncode == 0, r.stderr
    mail = max(p['pane'] for p in panes(session))
    cli(shim, 'select-pane', '-t', f'%{mail}', '-T', 'mail', extra=s)
    r = cli(question_binary, '-s', session, 'question', 'pane')
    assert r.returncode == 0, r.stderr
    return r

tmux = ['tmux', '-L', 'imkr-10603-proof', '-f', '/dev/null']
def attach(session):
    wrapper = root / f'attach-{session}.sh'
    wrapper.write_text('#!/bin/sh\n' + ''.join(
        f"export {k}='{v}'\n" for k, v in env.items() if "'" not in v)
        + f'exec {NEW} -s {session}\n')
    wrapper.chmod(0o755)
    subprocess.run(tmux + ['new-session', '-d', '-s', session, '-x', '150', '-y', '70',
                           str(wrapper)], check=True)

def capture(session):
    return subprocess.run(tmux + ['capture-pane', '-p', '-t', session],
                          text=True, capture_output=True).stdout

try:
    q = lambda s, *a, stdin=None: cli(NEW, '-s', s, 'question', *a, stdin=stdin)
    ans = lambda s, *a, stdin=None: cli(NEW, '-s', s, 'answer', *a, stdin=stdin)
    # (1) A keeper window, by OLD when given: its answers pane runs that code.
    keeper_like('keeper', OLD)
    old_answers = named('keeper', 'answers')
    check('(1) first window has questions and an answers pane',
          named('keeper', 'questions') is not None and old_answers is not None, panes('keeper'))
    q('keeper', 'add', 'May the bee push?')
    q('keeper', 'answer', 'F1', 'Yes, push, but do not merge.')
    # (2) The keeper notes its answers, quotes and all.
    long = ' '.join(f'Sentence{i} with some text.' for i in range(40))
    ans('keeper', 'add', '--q', 'What did the bee report?', long)
    r = ans('keeper', 'add', '--q', 'Can the client export now?',
            'Yes, on staging since v0.21.120; live after your go.')
    check('(2) add --q prints A2', r.stdout.strip() == 'A2', (r.stdout, r.stderr))
    r = ans('keeper', 'add', '--stdin', stdin='how far along is "connect"?\n'
            "3 of 5 bees done, F4 open; the client's export is running.\n")
    check('(2) add --stdin: first line the question', r.stdout.strip() == 'A3', (r.stdout, r.stderr))
    ans('keeper', 'add', '--q', 'Typo', 'wrong')
    r = ans('keeper', 'drop', 'A4')
    check('(2) drop A4', 'A4 dropped' in r.stdout, (r.stdout, r.stderr))
    listed = json.loads(ans('keeper', 'ls', '--json').stdout)
    check('(2) ls --json: three standing, latest first, quotes kept',
          [x['id'] for x in listed] == [3, 2, 1]
          and listed[0]['question'] == 'how far along is "connect"?'
          and "client's" in listed[0]['text'] and listed[2]['text'] == long, listed)
    all_ids = [x['id'] for x in json.loads(ans('keeper', 'ls', '--all', '--json').stdout)]
    check('(2) dropped answer kept for ls --all', 4 in all_ids, all_ids)
    # (3) question pane opens the answers pane anew, nothing else changes.
    before = sorted(p['pane'] for p in panes('keeper'))
    r = q('keeper', 'pane')
    after = sorted(p['pane'] for p in panes('keeper'))
    new_answers = named('keeper', 'answers')
    check('(3) question pane replaces the answers pane',
          'opened anew' in r.stdout and len(after) == len(before)
          and new_answers not in (None, old_answers) and old_answers not in after,
          (r.stdout, r.stderr, before, after))
    attach('keeper')
    time.sleep(2.5)
    screen = capture('keeper')
    lines = screen.splitlines()
    def row(text):
        return next((i for i, l in enumerate(lines) if text in l), None)
    rq, rk, rm = row('questions of keeper'), row('keeper answers of keeper'), row('messages of')
    check('(3) on screen: questions over keeper answers over mail',
          None not in (rq, rk, rm) and rq < rk < rm, screen)
    pane_part = '\n'.join(lines[rk - 1:rm]) if None not in (rk, rm) else ''
    check('(3) keeper tab first, latest first, dropped left out',
          "[keeper's]" in screen and pane_part.find('A3') < pane_part.find('A2') < pane_part.find('A1')
          and 'A4' not in pane_part and 'Typo' not in pane_part, screen)
    check('(3) a long answer is cut to its one row', '…' in pane_part and 'Sentence39' not in pane_part, screen)
    keep('old-window-keeper-tab.txt', screen)
    # (4) Tab switches to the user's answers and back.
    def read_pane():
        return cli(NEW, 'read', f'{MACHINE}:keeper/{new_answers}').stdout
    def key(k):
        return cli(NEW, '-s', 'keeper', 'send', '--pane', str(new_answers), '--no-enter', '--append', k)
    key('\t')
    time.sleep(1.5)
    shown = read_pane()
    check('(4) Tab shows your answers', '[yours]' in shown and 'answers of keeper: 1' in shown
          and 'F1 ' in shown and 'May the bee push' in shown and 'A1 ' not in shown, shown)
    keep('your-answers-tab.txt', shown)
    key('\t')
    time.sleep(1.5)
    shown = read_pane()
    check('(4) Tab again: keeper answers', "[keeper's]" in shown and 'A1' in shown, shown)
    # (5) A fresh keeper window gets the new pane right away.
    keeper_like('fresh', NEW)
    ans('fresh', 'add', '--q', 'Does it run?', 'Yes.')
    attach('fresh')
    time.sleep(2.5)
    screen = capture('fresh')
    check('(5) fresh window shows the keeper tab with its answer',
          "[keeper's]" in screen and 'keeper answers of fresh: 1' in screen
          and 'Does it run?' in screen, screen)
    keep('fresh-window.txt', screen)
    r = q('fresh', 'ls', '--answers')
    check('(5) question ls --answers still lists the user answers', 'answers of fresh: none yet' in r.stdout, r.stdout)
finally:
    subprocess.run(tmux + ['kill-server'], capture_output=True)
    for s in ('keeper', 'fresh'):
        cli(NEW, '-s', s, 'kill-server')
    print('notifications reached the shim:', notify_log.exists())
    shutil.rmtree(folder, ignore_errors=True)
print(f'{sum(results)} passed, {len(results) - sum(results)} failed')
sys.exit(0 if all(results) else 1)

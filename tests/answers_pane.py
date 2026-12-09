"""#10599 end to end (`cargo build && python3 tests/answers_pane.py target/debug/imkr OLD_IMKR OUT_DIR`,
OLD_IMKR = a build from before, e.g. v0.21.119):  in a test world: an old keeper window (agent | questions
over mail, made with the old binary) gets the answers pane under its
questions by `imkr question pane` of the new binary; a fresh one gets both.
Guard as in tests/keeper_board.py: notifications off, notify-send shim,
buses pointed at sockets that do not exist, own HOME/XDG/runtime."""
import json, os, shutil, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

NEW, OLD, OUT = sys.argv[1], sys.argv[2], Path(sys.argv[3])
MACHINE = 'proofbox'

folder = tempfile.mkdtemp(prefix='imkr-10599-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nsidebar = false\n')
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

tmux = ['tmux', '-L', 'imkr-10599-proof', '-f', '/dev/null']
def attach(session):
    wrapper = root / f'attach-{session}.sh'
    wrapper.write_text('#!/bin/sh\n' + ''.join(
        f"export {k}='{v}'\n" for k, v in env.items() if "'" not in v)
        + f'exec {NEW} -s {session}\n')
    wrapper.chmod(0o755)
    subprocess.run(tmux + ['new-session', '-d', '-s', session, '-x', '150', '-y', '44',
                           str(wrapper)], check=True)

def capture(session):
    return subprocess.run(tmux + ['capture-pane', '-p', '-t', session],
                          text=True, capture_output=True).stdout

try:
    q = lambda *a, stdin=None: cli(NEW, '-s', 'keeper', 'question', *a, stdin=stdin)
    # (1) An old keeper window: board by the old binary, then the new command.
    keeper_like('keeper', OLD)
    check('(1) old window has questions, no answers',
          named('keeper', 'questions') is not None and named('keeper', 'answers') is None,
          panes('keeper'))
    q('add', '--from', 'bee api-fix', '--recommend', 'behalten',
      'Soll die Biene den alten Zweig loeschen oder behalten, bevor das Release am Freitag rausgeht?')
    q('add', 'Darf die Biene pushen?')
    q('add', 'Noch offen: welches Konto fuer die naechste Biene?')
    for i in range(1, 13):
        q('add', f'Testfrage {i}: kurze Rueckfrage zur Umsetzung von Teil {i}?')
    q('answer', 'F1', 'Behalten, nach dem Release loeschen.')
    q('answer', 'F2', 'Ja, pushen, aber nicht mergen.')
    for i in range(4, 16):
        q('answer', f'F{i}', f'Antwort {i - 3}: ja, so machen.')
    q('drop', 'F15', '--by', 'F3')
    before = [p['pane'] for p in panes('keeper')]
    r = q('pane')
    check('(1) question pane adds only the answers pane',
          'answers pane added' in r.stdout and named('keeper', 'answers') is not None
          and len(panes('keeper')) == len(before) + 1, (r.stdout, r.stderr, panes('keeper')))
    r = q('pane')
    check('(1) a second time changes nothing', 'already' in r.stdout
          and len(panes('keeper')) == len(before) + 1, (r.stdout, r.stderr))
    attach('keeper')
    time.sleep(2.5)
    screen = capture('keeper')
    lines = screen.splitlines()
    def row(text):
        return next((i for i, l in enumerate(lines) if text in l), None)
    rq, ra, rm = row('questions of keeper'), row('answers of keeper'), row('messages of')
    check('(1) on screen: questions over answers over mail',
          None not in (rq, ra, rm) and rq < ra < rm, screen)
    check('(1) answers: the latest first, last ten, dropped left out',
          'F14' in screen and 'F2 ' not in screen.split('answers of keeper')[1]
          .split('messages of')[0] and 'F15' not in screen, screen)
    check('(1) open question F3 still in the questions pane', 'F3' in screen, screen)
    (OUT / 'old-window.txt').write_text(screen)

    # (2) `a` shows all of them, word for word.
    answers = named('keeper', 'answers')
    def read_answers():
        return cli(NEW, 'read', f'{MACHINE}:keeper/{answers}').stdout
    def key(k):
        return cli(NEW, '-s', 'keeper', 'send', '--pane', str(answers), '--no-enter', '--append', k)
    r = key('a')
    time.sleep(1.5)
    shown = read_answers()
    check('(2) a switches to all answers', '13, all' in shown, shown)
    key('G')
    time.sleep(1.5)
    shown = read_answers()
    check('(2) scrolled down, the oldest answer word for word',
          'F1 ' in shown and 'Release loeschen.' in shown, shown)
    (OUT / 'all-answers.txt').write_text(shown)

    # (3) A fresh keeper window gets both at once.
    keeper_like('fresh', NEW)
    attach('fresh')
    time.sleep(2.5)
    screen = capture('fresh')
    lines = screen.splitlines()
    rq, ra, rm = row('questions of fresh'), row('answers of fresh'), row('messages of')
    check('(3) fresh window: questions over answers over mail',
          None not in (rq, ra, rm) and rq < ra < rm, screen)
    (OUT / 'fresh-window.txt').write_text(screen)

    # (4) The answers are kept and listed by command.
    listed = q('ls', '--answers').stdout
    check('(4) ls --answers lists all 13, the latest first',
          listed.startswith('answers of keeper: 13') and listed.index('F14') < listed.index('F1 '),
          listed)
finally:
    subprocess.run(tmux + ['kill-server'], capture_output=True)
    for s in ('keeper', 'fresh'):
        cli(NEW, '-s', s, 'kill-server')
    print('notifications reached the shim:', notify_log.exists())
    shutil.rmtree(folder, ignore_errors=True)
print(f'{sum(results)} passed, {len(results) - sum(results)} failed')
sys.exit(0 if all(results) else 1)

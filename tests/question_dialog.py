"""End to end (`cargo build && python3 tests/question_dialog.py target/debug/imkr [OUT_DIR]`):
in a test world, a keeper window (agent | questions over answers over mail)
shows each question on one row however long; ↓ moves the selection, Enter
opens the selected question whole in a popup over the window; an answer typed
there over two lines (Alt+Enter) is sent with Enter and lands on the board
word for word, as `imkr question answer` would; the answers pane opens an
answer read-only, Esc closes it. OUT_DIR, when given, keeps each screen as
text and, with chromium, as a PNG.
Guard as in tests/answers_pane.py: notifications off, notify-send shim,
buses pointed at sockets that do not exist, own HOME/XDG/runtime."""
import html, json, os, re, shutil, subprocess, sys, tempfile, time, tomllib
from pathlib import Path

NEW = str(Path(sys.argv[1]).resolve())
OUT = Path(sys.argv[2]) if len(sys.argv) > 2 else None
MACHINE = 'proofbox'

folder = tempfile.mkdtemp(prefix='imkr-11324-')
root = Path(folder)
(root / 'bin').mkdir()
config = root / 'config.toml'
# `cat` counts as an agent: the keeper beside the board, who is told of an answer.
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nextra_agents = ["cat"]\n'
                  '[sidebar]\nenabled = false\n')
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

SHIM = str(root / 'bin' / 'tmux-shim' / 'tmux')

def keeper_like(session):
    """agent | mail, then the board as `imkr keeper` opens it."""
    r = cli(NEW, '-s', session, 'new', '--start', '--', 'sh', '-c', 'stty -echo; echo AGENT; exec cat')
    assert r.returncode == 0, r.stderr
    s = dict(IMKR_SESSION=session)
    r = cli(SHIM, 'split-window', '-t', '%0', NEW, 'mail', '--follow', '0', extra=s)
    assert r.returncode == 0, r.stderr
    mail = max(p['pane'] for p in panes(session))
    cli(SHIM, 'select-pane', '-t', f'%{mail}', '-T', 'mail', extra=s)
    r = cli(NEW, '-s', session, 'question', 'pane')
    assert r.returncode == 0, r.stderr

def focus(session, text):
    """Clicks the first row showing `text`, as the user focuses a pane."""
    for y, line in enumerate(capture(session).splitlines()):
        x = line.find(text)
        if x >= 0:
            for end in 'Mm':
                subprocess.run(tmux + ['send-keys', '-t', session, '-l',
                                       f'\x1b[<0;{x + 1};{y + 1}{end}'], check=True)
            time.sleep(0.8)
            return
    raise AssertionError(f'{text!r} not on screen')

tmux = ['tmux', '-L', 'imkr-11324-proof', '-f', '/dev/null']
WIDTH, HEIGHT = 150, 44
def attach(session):
    wrapper = root / f'attach-{session}.sh'
    wrapper.write_text('#!/bin/sh\n' + ''.join(
        f"export {k}='{v}'\n" for k, v in env.items() if "'" not in v)
        + f'exec {NEW} -s {session}\n')
    wrapper.chmod(0o755)
    subprocess.run(tmux + ['new-session', '-d', '-s', session, '-x', str(WIDTH), '-y',
                           str(HEIGHT), str(wrapper)], check=True)

def capture(session, colours=False):
    return subprocess.run(tmux + ['capture-pane', '-p', '-t', session] + (['-e'] if colours else []),
                          text=True, capture_output=True).stdout

def keys(session, *k):
    subprocess.run(tmux + ['send-keys', '-t', session, *k], check=True)
    time.sleep(0.8)

def typed(session, text):
    subprocess.run(tmux + ['send-keys', '-t', session, '-l', text], check=True)
    time.sleep(0.8)

PALETTE = ['#1e1e1e', '#cd3131', '#0dbc79', '#e5e510', '#2472c8', '#bc3fbc', '#11a8cd', '#e5e5e5']
def to_html(ansi):
    """The few SGR codes imkr draws with, as HTML."""
    out, state = [], dict(bold=False, dim=False, rev=False, fg=None, bg=None)
    def span(text):
        fg, bg = state['fg'] or '#d4d4d4', state['bg'] or '#1e1e1e'
        if state['rev']:
            fg, bg = bg, fg
        style = f'color:{fg};background:{bg};' + ('font-weight:bold;' if state['bold'] else '') \
            + ('opacity:.6;' if state['dim'] else '')
        return f'<span style="{style}">{html.escape(text)}</span>'
    for part in re.split(r'(\x1b\[[0-9;]*m)', ansi):
        m = re.fullmatch(r'\x1b\[([0-9;]*)m', part)
        if not m:
            if part:
                out.append(span(part))
            continue
        codes = [int(c) if c else 0 for c in m.group(1).split(';')]
        i = 0
        while i < len(codes):
            c = codes[i]
            if c == 0:
                state.update(bold=False, dim=False, rev=False, fg=None, bg=None)
            elif c == 1: state['bold'] = True
            elif c == 2: state['dim'] = True
            elif c == 7: state['rev'] = True
            elif c == 22: state.update(bold=False, dim=False)
            elif c == 27: state['rev'] = False
            elif 30 <= c <= 37: state['fg'] = PALETTE[c - 30]
            elif 40 <= c <= 47: state['bg'] = PALETTE[c - 40]
            elif 90 <= c <= 97: state['fg'] = PALETTE[c - 90]
            elif c == 39: state['fg'] = None
            elif c == 49: state['bg'] = None
            elif c in (38, 48) and i + 1 < len(codes):
                key = 'fg' if c == 38 else 'bg'
                if codes[i + 1] == 5 and i + 2 < len(codes):
                    n = codes[i + 2]
                    state[key] = PALETTE[n % 8]
                    i += 2
                elif codes[i + 1] == 2 and i + 4 < len(codes):
                    state[key] = '#%02x%02x%02x' % tuple(codes[i + 2:i + 5])
                    i += 4
            i += 1
    return ('<html><body style="margin:0;background:#1e1e1e"><pre style="margin:8px;'
            'font:14px/1.25 \'DejaVu Sans Mono\',monospace;color:#d4d4d4">'
            + ''.join(out) + '</pre></body></html>')

def keep(name, session):
    if not OUT:
        return
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / f'{name}.txt').write_text(capture(session))
    chromium = shutil.which('chromium')
    if chromium:
        page = OUT / f'{name}.html'
        page.write_text(to_html(capture(session, colours=True)))
        subprocess.run([chromium, '--headless', '--disable-gpu', '--no-sandbox',
                        f'--user-data-dir={root}/chromium', '--hide-scrollbars',
                        f'--screenshot={OUT / (name + ".png")}', '--window-size=1400,780',
                        page.as_uri()], capture_output=True, timeout=60, env=env)
        page.unlink()

LONG = ('Should the bee delete the old branch kunden-x before the release, or keep it '
        'until Volker has checked the export on staging, which he said he would do on '
        'Friday morning, unless the customer wants the new layout first?')
try:
    q = lambda *a, stdin=None: cli(NEW, '-s', 'keeper', 'question', *a, stdin=stdin)
    keeper_like('keeper')
    q('add', '--from', 'bee api-fix', '--recommend', 'keep it until Volker checked', LONG)
    q('add', 'May the bee push?')
    q('add', '--ref', 'F1', 'Which account for the next bee?')
    q('answer', 'F2', 'Yes, push,\nbut do not merge.')
    cli(NEW, '-s', 'keeper', 'answer', 'add', '--q', 'how far are we?',
        'Three of five bees done, F1 still open, the rest waits for the release.')
    attach('keeper')
    time.sleep(2.5)
    focus('keeper', 'questions of keeper')
    time.sleep(1)
    screen = capture('keeper')
    f1 = [l for l in screen.splitlines() if 'F1 ' in l and 'bee api-fix' in l]
    check('(1) the long question stands on one row, cut with …',
          len(f1) == 1 and '…' in f1[0] and 'Friday' not in screen, screen)
    check('(1) the board shows F1 and F3, not the answered F2',
          'F3 ' in screen and 'Which account' in screen
          and 'May the bee push' not in screen.split('answers of')[0], screen)
    keep('1-one-row', 'keeper')

    keys('keeper', 'Down')
    keep('2-selected', 'keeper')
    keys('keeper', 'Up', 'Enter')
    time.sleep(1)
    screen = capture('keeper')
    check('(2) Enter opens F1 whole in a popup: question, origin, recommendation',
          'F1 · open · from bee api-fix' in screen and 'Friday' in screen
          and 'keep it until Volker checked' in screen and 'Enter send' in screen, screen)
    keep('3-dialog', 'keeper')

    # Not ending in ";": tmux would take that for a command separator.
    typed('keeper', 'Keep it; "until" Friday,')
    keys('keeper', 'M-Enter')
    typed('keeper', 'then delete it.')
    screen = capture('keeper')
    check('(3) the answer is typed over two lines in the dialog',
          'Keep it; "until" Friday,' in screen and 'then delete it.' in screen, screen)
    keep('4-typed', 'keeper')
    keys('keeper', 'Enter')
    time.sleep(1)
    board = json.loads(q('ls', '--all', '--json').stdout)
    f1 = next(x for x in board if x['id'] == 1)
    check('(3) Enter sent it: F1 answered word for word, as question answer does',
          f1['state'] == 'answered'
          and f1.get('answer') == 'Keep it; "until" Friday,\nthen delete it.', f1)
    def keeper_got():
        cat = next(p['pane'] for p in panes('keeper') if p.get('program') == 'cat')
        return cli(NEW, 'read', f'{MACHINE}:keeper/{cat}').stdout
    def arrived(text):
        for _ in range(40):
            if text in keeper_got():
                return True
            time.sleep(0.5)
        return False

    def told_nothing(about):
        # The keeper's line goes into the server's mailbox before the dialog
        # shows its answer: by then it is on the screen or waiting there.
        waiting = cli(NEW, '-s', 'keeper', 'mail').stdout
        return about not in keeper_got() and about not in waiting, waiting

    arrived('F1 answered')
    got = keeper_got()
    check('(3) the keeper is told once: where from, the answer word for word, the board as source',
          got.count('F1 answered (dialog in the terminal on proofbox): Keep it; "until" Friday,') == 1
          and 'then delete it.' in got and 'imkr question ls --answers' in got, got)
    screen = capture('keeper')
    check('(3) the dialog closed and F1 left the board',
          'Enter send' not in screen and 'bee api-fix' not in screen.split('answers of')[0],
          screen)
    keep('5-answered', 'keeper')

    # (4) Answers pane: Tab to yours, Enter opens F1 read-only, Esc closes.
    focus('keeper', 'keeper answers of')
    time.sleep(0.5)
    keys('keeper', 'Enter')
    time.sleep(1)
    screen = capture('keeper')
    check('(4) the keeper\'s answer opens whole, read-only',
          'The keeper\'s answer:' in screen and 'waits for the release' in screen
          and 'Enter send' not in screen, screen)
    keys('keeper', 'Escape')
    time.sleep(1)
    keys('keeper', 'Tab')
    screen = capture('keeper')
    rows = [l for l in screen.splitlines() if 'Should the bee' in l]
    check('(4) yours: F1 on one row', '[yours]' in screen and len(rows) == 1 and 'F1 ' in rows[0],
          screen)
    keys('keeper', 'Enter')
    time.sleep(1)
    screen = capture('keeper')
    check('(4) an answered question opens with the answer, no field',
          'F1 · answered' in screen and 'then delete it.' in screen
          and 'Enter send' not in screen, screen)
    keep('6-answered-dialog', 'keeper')
    keys('keeper', 'Escape')
    time.sleep(1)
    check('(4) Esc closed it', 'F1 · answered' not in capture('keeper'), capture('keeper'))

    # (5) Esc with a typed answer asks again; the question stays open.
    focus('keeper', 'questions of keeper')
    keys('keeper', 'g', 'Enter')
    time.sleep(1)
    typed('keeper', 'half')
    keys('keeper', 'Escape')
    screen = capture('keeper')
    check('(5) Esc with text typed asks for a second Esc', 'Esc again' in screen, screen)
    keys('keeper', 'Escape')
    time.sleep(1)
    board = json.loads(q('ls', '--json').stdout)
    check('(5) nothing sent: F3 still open', [x['id'] for x in board] == [3], board)
    check('(5) and the keeper was told nothing of it', *told_nothing('F3 answered'))
    # Answered elsewhere while the dialog is open: Enter is refused, the keeper hears nothing.
    keys('keeper', 'Enter')
    time.sleep(1)
    typed('keeper', 'too late')
    q('answer', 'F3', 'given by command')
    keys('keeper', 'Enter')
    time.sleep(1)
    screen = capture('keeper')
    check('(6) a question answered meanwhile is not overwritten from the dialog',
          'answered meanwhile' in screen
          and json.loads(q('ls', '--answers', '--json').stdout)[0].get('answer') == 'given by command',
          screen)
    keep('7-refused', 'keeper')
    check('(6) a refused answer tells the keeper nothing', *told_nothing('F3 answered'))
    keys('keeper', 'Escape', 'Escape')
    out = q('show', 'F3').stdout
    check('(5) question show without a terminal prints it whole',
          out.startswith('F3 · answered') and 'About:' in out and 'F1 Should the bee' in out
          and 'given by command' in out, out)
finally:
    subprocess.run(tmux + ['kill-server'], capture_output=True)
    cli(NEW, '-s', 'keeper', 'kill-server')
    print('notifications reached the shim:', notify_log.exists())
    shutil.rmtree(folder, ignore_errors=True)
print(f'{sum(results)} passed, {len(results) - sum(results)} failed')
sys.exit(0 if all(results) else 1)

#!/usr/bin/env python3
"""A question that ends with Esc is over everywhere, and an open one nowhere.

    cargo build && python3 tests/blocked_esc.py target/debug/imkr [--claude /path/to/claude]

No hook of Claude Code or Codex says that Esc took a dialog away. First a stand-in
for both: it shows screens that the real ones drew (src/fixtures) at the moments
measured with Claude Code 2.1.233 and 2.1.358 and Codex 0.175. With `--claude`
then the real one, in the world of tests/claude_world.py. Needs tmux. Takes
about a minute, and another with `--claude`.
"""
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time

from conversation import world

BINARY = str(Path(sys.argv[1]).resolve())
SCREENS = Path(__file__).resolve().parent.parent / 'src/fixtures'
# An agent is at its input line this long before its question is over, and the
# server looks twice a second.
OVER_WITHIN = 4
# Then 5 s of quiet, before anything is typed in.
MAIL_WITHIN = 14

failed = []


def check(ok, label, shown=''):
    print(('PASS: ' if ok else 'FAIL: ') + label + ('' if ok else f'\n{str(shown)[-3000:]}'), flush=True)
    if not ok:
        failed.append(label)


def until(holds, within=10):
    end = time.monotonic() + within
    while time.monotonic() < end:
        if holds():
            return True
        time.sleep(.1)
    return False


# Shows what the test tells it to, and keeps what is typed into it.
STAND_IN = r'''#!/usr/bin/python3
import json, os, select, subprocess, sys, tty
from pathlib import Path
root, agent, imkr = Path(sys.argv[1]), Path(sys.argv[0]).name, os.environ['TALK_TEST_IMKR']
tty.setraw(0)
def draw(text):
    rows = text.rstrip('\n').split('\n')[-os.get_terminal_size(0).lines:]
    marks = [i for i, row in enumerate(rows) if row[:1] in ('❯', '›')]
    at = marks[-1] if marks else 0
    hint = 'Ask Codex to do anything'
    column = 3 if not marks or hint in rows[at] else len(rows[at].rstrip()) + 1 + (len(rows[at].rstrip()) < 2)
    shown = '\r\n'.join(rows).replace(hint, f'\x1b[2m{hint}\x1b[22m')
    sys.stdout.write(f'\x1b[?2004h\x1b[2J\x1b[H{shown}\x1b[{at + 1};{column}H')
    sys.stdout.flush()
done, after = 0, None
(root / 'ready').touch()
while True:
    steps = sorted(root.glob('*.step'))[done:]
    for step in steps:
        told, done = json.loads(step.read_text()), done + 1
        after = told.get('after_esc')
        if told.get('screen') is not None:
            draw(told['screen'])
        if state := told.get('state'):
            said = {'hook_event_name': told['event'], 'session_id': 'session-' + root.name, **told['more']}
            subprocess.run([imkr, 'status', state, '--agent', agent], input=json.dumps(said), text=True,
                           stdout=subprocess.DEVNULL)
        (root / f'{step.stem}.done').touch()
    if select.select([0], [], [], .05)[0]:
        raw = os.read(0, 65536)
        with (root / 'typed').open('ab') as file:
            file.write(raw)
        if b'\x1b' in raw and after is not None:
            draw(after)
            after = None
'''


def box(written='', above='● Ready', name=''):
    """Claude Code's input line; the name of its session stands in the upper end."""
    # A pane that nobody looks at is 42 wide; a line that wraps there is no frame.
    line = '─' * 36
    upper = f' {name} ─'.rjust(36, '─') if name else line
    return f'{above}\n\n{upper}\n❯ {written}\n{line}\n  ? for shortcuts'


def screen(name):
    return (SCREENS / name).read_text()


class Stand:
    """One stand-in in a session of its own."""

    def __init__(self, name, agent, root, env):
        self.name, self.dir, self.env, self.steps = name, root / name, env, 0
        self.dir.mkdir()
        self.cli('new', '--start', '--window', '0', '--dir', str(self.dir), '--', str(root / 'bin' / agent), str(self.dir))
        assert until((self.dir / 'ready').exists), name

    def cli(self, *command):
        out = subprocess.run([BINARY, '-s', self.name, *command], env=self.env, text=True, capture_output=True,
                             stdin=subprocess.DEVNULL, timeout=30)
        assert out.returncode == 0, f'{command}: {out.stdout}{out.stderr}'
        return out.stdout

    def shows(self, screen=None, state=None, event='', after_esc=None, **more):
        """Shows `screen`, then reports `state` by a hook."""
        self.steps += 1
        step = self.dir / f'{self.steps:03}'
        new = self.dir / 'new'
        new.write_text(json.dumps(dict(screen=screen, state=state, event=event, after_esc=after_esc, more=more)))
        new.rename(step.with_suffix('.step'))
        assert until(step.with_suffix('.done').exists), (self.name, self.steps)

    def asks(self, command, screen=None, **more):
        self.shows(screen, 'blocked', 'PermissionRequest', tool_name='Bash',
                   tool_input={'command': command, 'description': 'Helps'}, **more)

    def type(self, text):
        """By hand, in a terminal that shows this pane."""
        before = self.typed()
        tap = subprocess.Popen([BINARY, 'tap', f'{self.name}/0'], env=self.env, text=True, stdin=subprocess.PIPE,
                               stdout=subprocess.DEVNULL)
        tap.stdin.write(json.dumps({'text': text}) + '\n')
        tap.stdin.flush()
        # `tap` is a moment from it still where the machine is busy.
        assert until(lambda: len(self.typed()) > len(before)), f'{self.name} never got {text!r}'
        tap.kill()
        tap.wait()

    def typed(self):
        file = self.dir / 'typed'
        return file.read_bytes().decode(errors='replace') if file.exists() else ''

    def mail(self, text):
        self.cli('msg', f'{self.name}/0', text)

    def held(self):
        return [waits['why'] for waits in json.loads(self.cli('mail', '--json'))['waiting']]

    def state(self):
        """In the list every other display has it from: the phone, other machines."""
        # Two looks, and it may change between them.
        for _ in range(5):
            listed = json.loads(self.cli('list', '--json'))[0]['state']
            line = next(line for line in self.cli('agents').splitlines() if f'{self.name}/0' in line)
            if re.search(rf'\b{listed}\b', line):
                return listed
        raise AssertionError((listed, line))

    def stays(self, state, seconds):
        """Whether it has `state` all that time; what else it had."""
        other, end = set(), time.monotonic() + seconds
        while time.monotonic() < end:
            other |= {self.state()} - {state}
            time.sleep(.2)
        return not other, other


class Terminal:
    """A user's, with its sidebar and its inbox."""

    def __init__(self, root, env, session):
        self.tmux = ['tmux', '-S', f'{root}/tmux', '-f', '/dev/null']
        self.env = env
        subprocess.run([*self.tmux, 'new-session', '-d', '-x', '150', '-y', '50', BINARY, '-s', session], env=env, check=True)
        assert until(lambda: session in self.screen())

    def screen(self):
        return subprocess.run([*self.tmux, 'capture-pane', '-p'], env=self.env, text=True, capture_output=True).stdout

    def press(self, *keys):
        subprocess.run([*self.tmux, 'send-keys', *keys], env=self.env, check=True)
        time.sleep(.5)

    def waits(self, session):
        """Whether the sidebar and the inbox have a question of `session` open."""
        self.press('C-b', 'i')
        inbox = self.screen()
        self.press('Escape')
        side = self.screen()
        return ['◆' in inbox, '◆' in side], inbox + side


def esc(stand, terminal):
    """Claude Code 2.1.358."""
    stand.asks('touch sub-one.txt', screen('claude-2.1.357/helpers-narrow.txt'), after_esc=box(above='● Interrupted', name='fix-auth'))
    check(until(lambda: stand.state() == 'blocked', 3), 'esc: it asks', stand.state())
    waits, shown = terminal.waits('esc')
    check(all(waits), 'esc: the sidebar and the inbox say so', shown)
    stand.mail('MAIL-ESC')
    time.sleep(1)
    check(stand.held() == ['asking something'], 'esc: a message waits', stand.held())
    began = time.monotonic()
    stand.type('\x1b')
    check(until(lambda: stand.state() != 'blocked', OVER_WITHIN), 'esc: over in the lists', stand.state())
    print(f'      after {time.monotonic() - began:.1f} s')
    waits, shown = terminal.waits('esc')
    check(not any(waits), 'esc: in the sidebar and the inbox', shown)
    check(until(lambda: 'MAIL-ESC' in stand.typed(), MAIL_WITHIN), 'esc: the message arrives', stand.held())
    print(f'      after {time.monotonic() - began:.1f} s')


def codex_esc(stand):
    """Codex 0.175: its composer is empty again."""
    stand.asks('touch made', screen('codex-0.163.0/approval.txt'), after_esc=screen('codex-0.175.0/interrupted-30.txt'))
    check(until(lambda: stand.state() == 'blocked', 3), 'codex: it asks', stand.state())
    stand.mail('MAIL-CODEX')
    time.sleep(1)
    check('MAIL-CODEX' not in stand.typed(), 'codex: a message waits', stand.typed())
    stand.type('\x1b')
    check(until(lambda: stand.state() != 'blocked', OVER_WITHIN), 'codex: over after Esc', stand.state())
    check(until(lambda: 'MAIL-CODEX' in stand.typed(), MAIL_WITHIN), 'codex: the message arrives', stand.held())


def late(stand, name, begun, emptied, dialog):
    """A dialog that is held back while the user types, as long as that takes."""
    stand.shows(begun, 'working', 'UserPromptSubmit', prompt='go on')
    stand.type('x')
    stand.asks('touch sub-one.txt')
    stand.mail('MAIL-LATE')
    ok, other = stand.stays('blocked', 5)
    check(ok, f'{name}: blocked while a line is begun', other)
    stand.type('\x7f')
    stand.shows(emptied)
    # 1.7 s after the last key in Claude Code 2.1.233.
    ok, other = stand.stays('blocked', 1.3)
    check(ok, f'{name}: and once it is empty again', other)
    stand.shows(dialog)
    ok, other = stand.stays('blocked', 5)
    check(ok, f'{name}: and when its dialog is up', other)
    check('MAIL' not in stand.typed(), f'{name}: no message got in', stand.typed())


def helpers(stand, name, command, dialog):
    """One helper asks, and the agent itself stops."""
    stand.asks(command, screen(dialog))
    stand.shows(None, 'idle', 'Stop')
    time.sleep(1)
    stand.mail('MAIL-HELPERS')
    ok, other = stand.stays('blocked', 5)
    check(ok, f'{name}: blocked as long as the dialog is there', other)
    check('MAIL' not in stand.typed(), f'{name}: no message got in', stand.typed())


def menu(stand):
    """#2115: `/model` took the message, and its Enter."""
    stand.shows(box(), 'idle', 'Stop')
    stand.shows(screen('claude-2.1.357/model.txt'))
    stand.mail('MAIL-MENU')
    # A message is typed in after ten seconds if no hook fetches it.
    time.sleep(13)
    check('MAIL' not in stand.typed(), 'menu: no message got in', stand.typed())
    check(stand.held() == ['a menu or dialog is open there'], 'menu: it says why it waits', stand.held())
    check(stand.state() != 'blocked', 'menu: the agent asks nothing', stand.state())
    stand.shows(box())
    check(until(lambda: 'MAIL-MENU' in stand.typed(), MAIL_WITHIN), 'menu: it arrives once that is closed', stand.held())


def too_low(stand):
    """An MCP server asks in 30 columns and 8 rows, and no hook has said so yet."""
    stand.shows(box(), 'idle', 'Stop')
    stand.shows(screen('claude-2.1.357/mcp-30x8.txt'))
    stand.mail('MAIL-LOW')
    # A message is typed in after ten seconds if no hook fetches it.
    time.sleep(13)
    check('MAIL' not in stand.typed(), 'too low: no message got in', stand.typed())
    check(stand.held() == ['its input line is not in sight'], 'too low: it says why it waits', stand.held())
    stand.shows(box())
    check(until(lambda: 'MAIL-LOW' in stand.typed(), MAIL_WITHIN), 'too low: it arrives with the input line', stand.held())


def side_by_side(cases):
    """Runs them at once: each waits most of its time."""
    def run(case, *what):
        try:
            case(*what)
        except Exception as error:  # Lost in a thread otherwise.
            check(False, f'{case.__name__} {what[0].name}: {error!r}')

    threads = [threading.Thread(target=run, args=case) for case in cases]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()


class World:
    """A guarded world with both stand-ins in it, and a session for each of `agents`."""

    def __init__(self, folder, agents):
        self.root = Path(folder)
        self.root.mkdir()
        self.env = world(self.root, BINARY)
        for agent in ('claude', 'codex'):
            (self.root / 'bin' / agent).write_text(STAND_IN)
            (self.root / 'bin' / agent).chmod(0o755)
        self.agents = agents

    def __enter__(self):
        try:
            return [Stand(name, agent, self.root, self.env) for name, agent in self.agents.items()]
        except BaseException:
            self.__exit__()
            raise

    def __exit__(self, *_):
        for name in self.agents:
            subprocess.run([BINARY, '-s', name, 'kill-server'], env=self.env, capture_output=True)
        subprocess.run(['tmux', '-S', f'{self.root}/tmux', 'kill-server'], env=self.env, capture_output=True)
        check(not (self.root / 'notified').exists(), 'no desktop notification')


def stand_ins():
    dialog, codex_dialog = screen('claude-2.1.357/helpers-narrow.txt'), screen('codex-0.163.0/approval.txt')
    others = {'codexesc': 'codex', 'late233': 'claude', 'late358': 'claude', 'latecodex': 'codex', 'helpers': 'claude',
              'helpers233': 'claude', 'menu': 'claude', 'low': 'claude'}
    with tempfile.TemporaryDirectory(prefix='imkr-esc-') as folder:
        # The first alone: what its terminal shows is then its own.
        with World(f'{folder}/a', {'esc': 'claude'}) as [asks], World(f'{folder}/b', others) as stands:
            codex, old, new, late_codex, helped, helped_old, chooses, low = stands
            side_by_side([
                (esc, asks, Terminal(f'{folder}/a', asks.env, 'esc')),
                (codex_esc, codex),
                (late, old, 'late 2.1.233', box('xxxx'), box(), dialog),
                (late, new, 'late 2.1.358', screen('claude-2.1.358/held-command.txt'), box(), dialog),
                (late, late_codex, 'late codex', screen('codex-0.175.0/draft-30.txt'),
                 screen('codex-0.175.0/thinking-30.txt'), codex_dialog),
                (helpers, helped, 'helpers', 'touch sub-one.txt', 'claude-2.1.357/helpers-narrow.txt'),
                (helpers, helped_old, 'helpers 2.1.233', 'touch h2', 'claude-2.1.233/helper-narrow.txt'),
                (menu, chooses),
                (too_low, low),
            ])


def real_ones():
    """The same with Claude Code itself."""
    import claude_world as real

    def state(agent):
        return next(pane['state'] for pane in json.loads(real.imkr('list', '--json')) if pane['pane'] == agent.pane)

    def over(agent, name):
        check(until(lambda: state(agent) != 'blocked', OVER_WITHIN), f'real {name}: over after Esc', agent.screen())
        check(until(lambda: f'MAIL-{name}' in agent.screen(), MAIL_WITHIN), f'real {name}: the message arrives', agent.screen())

    def mail(agent, name):
        real.imkr('msg', f'one/{agent.pane}', f'MAIL-{name}')
        time.sleep(1)

    def waits():
        client.press('C-b', 'i')
        time.sleep(.7)
        inbox = client.screen()
        client.press('Escape')
        time.sleep(.7)
        return ['◆' in inbox, '◆' in client.screen()], inbox + client.screen()

    def esc(agent):
        agent.ask('RUN touch made-esc')
        check(until(agent.asks, 20) and until(lambda: state(agent) == 'blocked', 3), 'real esc: it asks', agent.screen())
        check(all(waits()[0]), 'real esc: the sidebar and the inbox say so', waits()[1])
        mail(agent, 'esc')
        agent.type('\x1b')
        over(agent, 'esc')
        check(not any(waits()[0]), 'real esc: nor in the sidebar and the inbox', waits()[1])

    def question(agent):
        agent.ask('CHOOSE')
        check(until(lambda: 'Which colour' in agent.screen(), 20) and until(lambda: state(agent) == 'blocked', 3),
              'real question: it asks', agent.screen())
        mail(agent, 'question')
        agent.type('\x1b')
        over(agent, 'question')

    def late(agent):
        """Typed on while the model thinks: the dialog comes over a begun line."""
        agent.type('\x1b[200~SLOW 3\nRUN touch made-late\x1b[201~')
        agent.type('\r')
        for _ in range(8):
            agent.type('x')
        check(until(lambda: state(agent) == 'blocked', 10), 'real late: blocked though a line is begun', agent.screen())
        mail(agent, 'late')
        seen = set()
        for _ in range(20):
            seen.add(state(agent))
            time.sleep(.25)
        agent.type('\x7f' * 20)
        for _ in range(20):
            seen.add(state(agent))
            time.sleep(.25)
        check(agent.asks() and seen == {'blocked'}, 'real late: and stays so, until the dialog is up', (seen, agent.screen()))
        check('MAIL' not in agent.screen() and not agent.made(), 'real late: no message got in', agent.screen())

    def helpers(agent):
        agent.ask('SUBS touch h1 ;; touch h2')
        check(until(agent.asks, 20), 'real helpers: one asks', agent.screen())
        time.sleep(1)
        mail(agent, 'helpers')
        seen = set()
        for _ in range(40):
            seen.add(state(agent))
            time.sleep(.25)
        check(agent.asks() and seen == {'blocked'}, 'real helpers: blocked as long as it does', (seen, agent.screen()))
        check(not agent.made('h1') and not agent.made('h2'), 'real helpers: no message answered it', agent.screen())

    def menu(agent):
        # Its end: the title is off a small pane.
        up = lambda: 'esc to cancel' in ' '.join(agent.screen().lower().split())
        agent.ask('/model')
        check(until(up), 'real menu: it is open', agent.screen())
        mail(agent, 'menu')
        time.sleep(13)
        check(up() and 'MAIL' not in agent.screen(), 'real menu: and stays so', agent.screen())
        agent.type('\x1b')
        check(until(lambda: 'MAIL-menu' in agent.screen(), MAIL_WITHIN), 'real menu: then the message arrives', agent.screen())

    def dressed(agent):
        """A name in the upper end of its input line, or lines drawn under it."""
        if agent.name == 'renamed':
            agent.ask('/rename my-task')
            check(until(lambda: ' my-task ─' in agent.screen()), 'real renamed: its name is there', agent.screen())
        mail(agent, f'{agent.name}-rests')
        check(until(lambda: f'MAIL-{agent.name}-rests' in agent.screen(), MAIL_WITHIN),
              f'real {agent.name}: a message arrives at rest', agent.screen())
        time.sleep(2)
        sent = subprocess.run([real.BINARY, '-s', 'one', 'send', '--pane', str(agent.pane), 'hello'], env=real.ENV, text=True,
                              capture_output=True)
        check(sent.returncode == 0, f'real {agent.name}: imkr send sees the input line', sent.stderr)
        time.sleep(3)
        agent.ask(f'RUN touch made-{agent.name}')
        check(until(agent.asks, 20) and until(lambda: state(agent) == 'blocked', 3), f'real {agent.name}: it asks', agent.screen())
        mail(agent, agent.name)
        time.sleep(4)
        check(state(agent) == 'blocked' and agent.asks(), f'real {agent.name}: and is blocked as long as it does', agent.screen())
        agent.type('\x1b')
        over(agent, agent.name)

    def view(agent):
        """A helper is looked at: what is typed there goes to it."""
        agent.ask('BEHIND SLOW 25')
        check(until(lambda: '◯ general-purpose' in agent.screen(), 20), 'real view: it has a helper', agent.screen())
        for key in ('\x1b[B', '\x1b[B', '\r'):
            time.sleep(.5)
            agent.type(key)
        check(until(lambda: '◯ main' in agent.screen()), 'real view: the helper is looked at', agent.screen())
        mail(agent, 'view')
        send = subprocess.run([real.BINARY, '-s', 'one', 'send', '--pane', str(agent.pane), 'hello'], env=real.ENV,
                              text=True, capture_output=True)
        check(send.returncode, 'real view: imkr send types nothing there', agent.screen())
        time.sleep(14)
        check('◯ main' in agent.screen() and 'MAIL' not in agent.screen(), 'real view: no message went to the helper', agent.screen())
        # Its list is the way back: an Esc stops the helper and stays there.
        for key in ('\x1b[B', '\x1b[A', '\r'):
            agent.type(key)
            time.sleep(.5)
        # By the agent's own record: a hook that fetches it shows nothing.
        record = lambda of: ''.join(path.read_text() for path in (real.ROOT/'home/.claude/projects').glob(f'*-work-view/{of}'))
        check(until(lambda: 'MAIL-view' in record('*.jsonl'), 40), 'real view: back at the agent it arrives', agent.screen())
        check('SLOW 25' in record('*/subagents/*.jsonl') and 'MAIL' not in record('*/subagents/*.jsonl'),
              'real view: and the helper never got it', record('*/subagents/*.jsonl')[-600:])

    drawn = "printf '────────────────\\n❯ main\\n────────────────\\n'"
    status = {'statusLine': {'type': 'command', 'command': drawn}}
    client = real.Client()
    try:
        real.begin(['esc', 'question', 'late', 'helpers', 'menu', 'named', 'renamed', 'view'], client, columns=150,
                   options={'named': ['--name', 'fix-auth']}, settings={'named': status})
        esc(real.Agent('esc'))
        side_by_side([(question, real.Agent('question')), (late, real.Agent('late')), (helpers, real.Agent('helpers')),
                      (menu, real.Agent('menu')), (dressed, real.Agent('named')), (dressed, real.Agent('renamed')),
                      (view, real.Agent('view'))])
        check(not (real.ROOT / 'notify.log').exists(), 'no desktop notification')
    finally:
        real.end()
    return real.failed


if __name__ == '__main__':
    stand_ins()
    if '--claude' in sys.argv:
        failed += real_ones()
    print(f'{len(failed)} failed' if failed else 'all passed')
    raise SystemExit(bool(failed))

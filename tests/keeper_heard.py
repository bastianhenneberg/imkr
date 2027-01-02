"""End to end (`cargo build && python3 tests/keeper_heard.py target/debug/imkr`): at the end of a
keeper's turn its answers to the user go onto the answers board by themselves, a bee's messages do
not, a session that is no keeper keeps none, and `imkr answer reply` reaches the keeper whole.
The agent is a script named `claude` that logs what is typed; its hooks are run by hand, as Claude Code runs them.
More arguments are transcripts to read as well: prints what would be kept, checks nothing.
Guard as in tests/keeper_answers.py."""
import json, os, shutil, subprocess, sys, tempfile, time
from pathlib import Path

IMKR = str(Path(sys.argv[1]).resolve())
folder = tempfile.mkdtemp(prefix='imkr-heard-')
root = Path(folder)
(root / 'bin').mkdir()
(root / 'run').mkdir(mode=0o700)
config = root / 'config.toml'
config.write_text('notifications = "off"\nname = "proofbox"\n')
notify = root / 'bin' / 'notify-send'
notify.write_text('#!/bin/sh\nexit 0\n')
notify.chmod(0o755)
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
           XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=folder + '/run',
           IMKR_CONFIG=str(config), IMKR_HOSTNAME='proofbox', SHELL='/bin/sh',
           PATH=str(root / 'bin') + ':' + os.environ['PATH'],
           DBUS_SESSION_BUS_ADDRESS='unix:path=' + folder + '/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + folder + '/no-system-bus')
assert shutil.which('notify-send', path=env['PATH']) == str(notify)
results = []


def check(label, ok, detail=''):
    results.append(ok)
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'))


def cli(session, *args, stdin=''):
    return subprocess.run([IMKR, '-s', session, *args], env=env, text=True, input=stdin,
                          capture_output=True, timeout=30)


def prompt(key, text):
    return {'type': 'user', 'uuid': key, 'timestamp': '2026-12-24T11:00:00.000Z',
            'origin': {'kind': 'human'}, 'message': {'content': text}}


def said(text):
    return {'type': 'assistant', 'timestamp': '2026-12-24T11:02:00.000Z',
            'message': {'stop_reason': 'end_turn', 'content': [{'type': 'text', 'text': text}]}}


def stop(session, transcript):
    pane = json.loads(cli(session, 'list', '--json').stdout)[0]['pane']
    hook = {'hook_event_name': 'Stop', 'session_id': 's', 'transcript_path': str(transcript)}
    started = time.monotonic()
    done = cli(session, 'status', 'idle', '--pane', str(pane), stdin=json.dumps(hook))
    assert done.returncode == 0 and not done.stderr, done
    return time.monotonic() - started


def kept(session):
    return json.loads(cli(session, 'answer', 'ls', '--json').stdout)


try:
    log = root / 'typed.log'
    agent = root / 'bin' / 'claude'
    agent.write_text(f"""#!{sys.executable}
import sys
# imkr types into Claude Code only where it sees its input line; its pane is 21 wide.
print('─' * 16 + '\\n❯ \\n' + '─' * 16, flush=True)
for line in sys.stdin:
    with open({str(log)!r}, 'a') as log:
        log.write(line)
""")
    agent.chmod(0o755)
    for session in ('queen', 'plain'):
        made = cli(session, 'new', '--start', '--', str(agent))
        assert made.returncode == 0, made
    assert cli('queen', 'keeper', '--mark').returncode == 0
    talk = root / 'talk.jsonl'
    entries = [prompt('a', '[imkr message from box:bee/0] done'), said('Good, bee.'),
               prompt('b', 'Which map tool?'), said('**Leaflet**.')]
    write = lambda: talk.write_text('\n'.join(map(json.dumps, entries)) + '\n')
    write()
    stop('queen', talk)
    stop('plain', talk)
    got = kept('queen')
    check('the answer to the user is kept, the one to the bee is not',
          [(r['question'], r['text']) for r in got] == [('Which map tool?', '**Leaflet**.')], got)
    check('a session that is no keeper keeps none', kept('plain') == [], kept('plain'))
    entries += [prompt('c', '[imkr] bees that stopped and have not written to you: bee done'),
                said('Fine.')]
    write()
    stop('queen', talk)
    check('a bee\'s turn after it adds nothing', kept('queen') == got, kept('queen'))
    words = 'Take it, "please"; ' + 'and more ' * 100 + 'END'
    replied = cli('queen', 'answer', 'reply', 'A1', '--by', 'Pixel', '--stdin', stdin=words)
    check('a reply is taken', replied.returncode == 0, replied)
    until = time.monotonic() + 15
    typed = ''
    while time.monotonic() < until and 'END' not in typed:
        time.sleep(0.2)
        typed = log.read_text() if log.exists() else ''
    header = '[imkr message from the user on Pixel] About your answer A1 ("Which map tool?"): Take it'
    check('it reaches the keeper whole, with the answer it is about',
          header in typed and 'END' in typed, typed)
    entries += [prompt('d', typed.strip()), said('Taken.')]
    write()
    stop('queen', talk)
    check('what the keeper says to it is kept too',
          len(kept('queen')) == 2 and kept('queen')[0]['text'] == 'Taken.', kept('queen'))
    missing = cli('queen', 'answer', 'reply', 'A99', 'x')
    check('no such answer: refused', missing.returncode != 0 and 'no A99' in missing.stderr, missing)
    for i, path in enumerate(sys.argv[2:]):
        name = f'real{i}'
        cli(name, 'new', '--start', '--', str(agent))
        cli(name, 'keeper', '--mark')
        took = stop(name, path)
        found = kept(name)
        print(f'\n== {path[-60:]}: {len(found)} kept in {took:.2f}s')
        for r in found[:6]:
            print(f"  Q {r.get('question', '')[:110]!r}\n  A ({len(r['text'])}) {r['text'][:110]!r}")
finally:
    # Only the servers of this world: its own runtime directory names them.
    for session in ['queen', 'plain'] + [f'real{i}' for i in range(len(sys.argv) - 2)]:
        cli(session, 'kill-server')
    shutil.rmtree(folder, ignore_errors=True)
print(f'{sum(results)}/{len(results)}')
sys.exit(0 if all(results) else 1)

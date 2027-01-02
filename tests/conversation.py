#!/usr/bin/env python3
"""End to end: what an agent and its user said, read from the agent's
transcript. Run after cargo build; stdlib only:

    python3 tests/conversation.py [path/to/imkr]

Each case prints PASS or FAIL and the run goes on, so that an older binary
shows which cases it fails. Exit status 1 when any failed.

A world of its own, as in tests/keeper_report.py: HOME, XDG_* and the runtime
directory in a temporary folder, no IMKR_SOCKET, notifications off,
notify-send replaced by a shim, no session or system bus. The agent is a fake
Claude Code (Python): it draws an input box, writes a made-up transcript the
way Claude Code does, and reports its hooks through `imkr status`.
"""
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

FAKE = r'''#!/usr/bin/python3
import datetime, json, os, re, select, subprocess, sys, time, tty
from pathlib import Path
name = sys.argv[1]
root = Path(os.environ['TALK_TEST_ROOT']) / name
root.mkdir(exist_ok=True)
imkr = os.environ['TALK_TEST_IMKR']
transcript = None if 'mute' in name else root / 'transcript.jsonl'
tty.setraw(0)
# TALK_TEST_AFTER: the last row of a conversation the test wrote before.
buf, screen, asked, asks_for, latest, lines = '', ['Fake Claude ready'], [], None, os.environ.get('TALK_TEST_AFTER'), 0
def row(kind, after=None, **fields):
    """Adds a line to the transcript and returns its id."""
    global latest, lines
    lines += 1
    row = {'type': kind, 'uuid': f'row-{lines}', 'parentUuid': after or latest,
           'timestamp': datetime.datetime.now(datetime.UTC).strftime('%Y-%m-%dT%H:%M:%S.000Z'), **fields}
    latest = row['uuid']
    if transcript:
        with transcript.open('a') as file:
            file.write(json.dumps(row) + '\n')
    return latest
def block(stop=None, **content):
    row('assistant', message={'id': f'message-{lines}', 'model': 'claude-opus-5-5', 'stop_reason': stop,
        'usage': {'input_tokens': 12000}, 'content': [content]})
def hook(state, event, **more):
    payload = dict(hook_event_name=event, session_id='session-' + name, **more)
    if transcript:
        payload['transcript_path'] = str(transcript)
    told = subprocess.run([imkr, 'status', state], input=json.dumps(payload), capture_output=True, text=True).stdout
    # Messages come this way too, past the terminal: as JSON for the agent.
    if told.strip():
        told = json.loads(told)
        told = told.get('reason') or told['hookSpecificOutput']['additionalContext']
        with (root / 'raw').open('ab') as file:
            file.write(told.encode())
def dialog():
    """As Claude Code draws it; it stays until something is typed."""
    w = os.get_terminal_size(0).columns
    line, dashes = '─' * w, '╌' * w
    sys.stdout.write(f'\x1b[2J\x1b[H{line} Bash command\r\n{dashes} {asks_for}\r\n{dashes}'
                     ' Do you want to proceed?\r\n ❯ 1. Yes\r\n   2. No\r\n')
    sys.stdout.flush()
def draw():
    if asks_for:
        return dialog()
    h, w = os.get_terminal_size(0).lines, os.get_terminal_size(0).columns
    out = '\x1b[2J\x1b[H'
    for line in screen[-3:]:
        out += line[:w] + '\r\n\r\n'
    # A status row the program itself broke: its rest looks like something said.
    out += f'\x1b[{h - 8};1H✻ Cooked for 3s · done\x1b[{h - 6};1Hrest of the status row'
    rule = '─' * min(40, w)
    out += f'\x1b[{h-4};1H{rule}\x1b[{h-3};1H❯ {buf}\x1b[{h-2};1H{rule}'
    out += f'\x1b[{h-3};{3 + len(buf)}H'
    sys.stdout.write(out); sys.stdout.flush()
def turn(text):
    global asks_for
    asks_for = after = None
    if 'REWIND' in text:
        after = asked.pop()
    before = after or latest
    row('user', after=after, origin={'kind': 'human'}, message={'content': text})
    asked.append(before)
    hook('working', 'UserPromptSubmit', prompt=text)
    word = text.split()[-1]
    if 'ASK' in text:
        tool = {'command': 'rm -r build', 'description': 'Clean up'}
        block(type='tool_use', id='call-ask', name='Bash', input=tool)
        asks_for = tool['command']
        draw()
        # Two helper agents ask at once: the dialog has the first, the last hook is the second's.
        if 'TWO' in text:
            hook('blocked', 'PermissionRequest', tool_name='Bash', tool_input=tool)
            tool = {'command': 'mkdir second', 'description': 'Second helper'}
            hook('working', 'PreToolUse', tool_name='Bash', tool_input=tool)
        hook('blocked', 'PermissionRequest', tool_name='Bash', tool_input=tool)
        return
    call = f'call-{lines}'
    block(type='tool_use', id=call, name='Bash', input={'command': 'make ' + word, 'description': 'Build ' + word})
    time.sleep(1)
    row('user', toolUseResult={'stdout': 'built ' + word},
        message={'content': [{'type': 'tool_result', 'tool_use_id': call, 'content': 'built ' + word}]})
    # The end of a paste, Ctrl+C and a title: whoever is told this must not be steered.
    steers = '\x1b[201~\x03\x1b]0;owned\x07' if 'STEER' in text else ''
    block('end_turn', type='text', text=f'First {word}.\n\nCLOSING-{word} said\nin two lines.{steers}')
    screen.append('● something else on the screen')
    draw()
    hook('idle', 'Stop')
draw()
(root / 'ready').touch()
while True:
    if select.select([0], [], [], 0.05)[0]:
        raw = os.read(0, 65536)
        with (root / 'raw').open('ab') as file:
            file.write(raw)
        data = re.sub(r'\x1b\[[0-9;?]*[A-Za-z~]', '', raw.decode(errors='replace'))
        for ch in data:
            if ch == '\r' and buf:
                text, buf = buf, ''
                turn(text)
            elif ch >= ' ':
                buf += ch
            elif ch == '\x1b' and asks_for:
                asks_for = None  # No hook tells of it, as with Claude Code.
        draw()
'''

MACHINE = 'testhost'
results = []


def check(label, ok, detail=''):
    results.append(bool(ok))
    print(('PASS ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'), flush=True)


def world(root, binary):
    """The environment of a guarded world in `root`; checked before use."""
    tools = root / 'bin'
    tools.mkdir()
    for name, text in (('claude', FAKE),
                       ('notify-send', '#!/bin/sh\necho intercepted >> "$TALK_TEST_NOTIFY_LOG"\n')):
        (tools / name).write_text(text)
        (tools / name).chmod(0o755)
    config = root / 'config.toml'
    config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nkeeper_pings_in_chat = true\n')
    runtime = root / 'run'
    runtime.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
           and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
    env.update(HOME=str(root), XDG_STATE_HOME=f'{root}/state', XDG_CONFIG_HOME=f'{root}/config',
               XDG_CACHE_HOME=f'{root}/cache', XDG_RUNTIME_DIR=str(runtime), SHELL='/bin/sh',
               IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, PATH=f'{tools}:{os.environ["PATH"]}',
               TALK_TEST_ROOT=str(root), TALK_TEST_IMKR=binary,
               TALK_TEST_NOTIFY_LOG=str(root / 'notified'),
               DBUS_SESSION_BUS_ADDRESS=f'unix:path={root}/no-session-bus',
               DBUS_SYSTEM_BUS_ADDRESS=f'unix:path={root}/no-system-bus')
    assert tomllib.loads(config.read_text())['notifications'] == 'off'
    assert shutil.which('notify-send', path=env['PATH']) == str(tools / 'notify-send')
    return env


def run(binary):
    with tempfile.TemporaryDirectory(prefix='imkr-talk-') as folder:
        root = Path(folder)
        env = world(root, binary)

        def cli(*args, stdin=None):
            return subprocess.run([binary, *args], env=env, text=True, input=stdin,
                                  capture_output=True, timeout=30)

        def until(predicate, seconds):
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                if found := predicate():
                    return found
                time.sleep(.2)
            return predicate()

        def start(session, *more):
            done = cli('-s', session, 'new', '--start', *more, '--', str(root / 'bin' / 'claude'), session)
            assert done.returncode == 0, done.stderr
            assert until((root / session / 'ready').exists, 10), session
            panes = json.loads(cli('-s', session, 'list', '--json').stdout)
            return f'{session}/' + str(next(p['pane'] for p in panes if p.get('program') == 'claude'))

        def talk(address, *more):
            out = cli('conversation', address, '--json', *more)
            return json.loads(out.stdout) if out.returncode == 0 else {'error': out.stderr}

        def said(shown, kind='said'):
            return [e['text'] for e in shown.get('entries', []) if e['kind'] == kind and not e.get('gone')]

        def closed(address, word, *more):
            """The conversation once its latest turn ended with `word`."""
            def ended():
                shown = talk(address, *more)
                done = (shown.get('answer') or {}).get('text', '').startswith(f'First {word}.')
                return shown if done and shown['state'] in ('done', 'idle') else None
            return until(ended, 10) or talk(address, *more)

        def tell(address, text):
            session, pane = address.split('/')
            sent = cli('-s', session, 'send', '--pane', pane, text)
            assert sent.returncode == 0, sent.stderr

        followers = []
        try:
            keeper = start('keeper')
            bee = start('bee', '--by', f'{MACHINE}:{keeper}')
            start_mute = start('mute')
            steering = start('steering', '--by', f'{MACHINE}:{keeper}')
            tell(steering, 'STEER: please build six')

            follow = root / 'followed'
            followers.append(subprocess.Popen(
                [binary, 'conversation', bee, '--json', '--follow'], env=env,
                stdout=follow.open('w'), stderr=(root / 'follow-error').open('w'), stdin=subprocess.DEVNULL))

            tell(bee, 'please build one')
            one = closed(bee, 'one')
            calls = [e for e in one.get('entries', []) if e['kind'] == 'call']
            check('the turn is told: the prompt, the call with its result, the answer',
                  said(one, 'prompt') == ['please build one'] and len(calls) == 1
                  and calls[0]['title'] == 'Build one' and calls[0]['state'] == 'done'
                  and calls[0]['result'] == 'built one' and len(said(one)) == 1
                  and one['answer']['text'].endswith('CLOSING-one said\nin two lines.')
                  and one['answer']['done'] and one['source'] == 'transcript', one)
            check('with the model and context', (one.get('meta') or {}).get('context') == 12000, one.get('meta'))

            tail = until(lambda: next((p['tail'] for p in json.loads(cli('-s', 'bee', 'list', '--json').stdout)
                                       if 'CLOSING-one' in (p.get('tail') or '')), None), 5)
            check('the inbox has what a finished agent said, not its screen',
                  tail and tail.endswith('CLOSING-one said\nin two lines.'), tail)

            def note():
                notes = json.loads(cli('mail', '--json', keeper).stdout or '{}').get('notes', [])
                return next((n['text'] for n in notes if '[imkr] bee bee ' in n.get('text', '')), None)
            told = until(note, 40) or ''
            check('the keeper is told the end of the answer, whatever the screen shows',
                  'CLOSING-one said in two lines.' in told and 'rest of the status' not in told, told)

            def typed():
                raw = root / 'keeper' / 'raw'
                raw = raw.read_bytes() if raw.exists() else b''
                return raw if b'CLOSING-six' in raw else None
            typed = until(typed, 40) or b''
            check('no control characters of the bee reach the keeper, typed or by its hook',
                  typed and not any(c in typed for c in (b'\x03', b'\x07', b'\x1b')), typed[-300:])

            tell(bee, 'please build two')
            two = closed(bee, 'two', '--since', one.get('cursor', ''))
            check('since a cursor only what is new', not two.get('fresh', True)
                  and said(two, 'prompt') == ['please build two'], two)

            before = json.loads(cli('-s', 'bee', 'list', '--json').stdout)
            updated = cli('-s', 'bee', 'update')
            same = until(lambda: talk(bee, '--since', two.get('cursor', '')).get('cursor') and
                         talk(bee, '--since', two['cursor']), 15) or {}
            check('a cursor holds across an update of the server', updated.returncode == 0 and before
                  and same.get('fresh') is False and same.get('entries') == [], (updated.stderr, same))

            tell(bee, 'REWIND and build three')
            three = closed(bee, 'three', '--since', two.get('cursor', ''))
            gone = [e.get('text') for e in three.get('entries', []) if e.get('gone')]
            check('what the user went back over is told gone', 'please build two' in gone
                  and said(three, 'prompt') == ['REWIND and build three'], three)
            whole = talk(bee)
            check('and is not in the conversation any more',
                  said(whole, 'prompt') == ['please build one', 'REWIND and build three'], whole)

            tell(bee, 'ASK TWO about four')
            asks = until(lambda: talk(bee).get('asks'), 10)
            check('of two that ask at once it is the one in the dialog', asks == {
                'kind': 'permission', 'tool': 'Bash', 'title': 'Clean up', 'input': 'rm -r build', 'command_at': 0,
                'cut': 0}, asks)

            def keeper_heard():
                raw = (root / 'keeper' / 'raw')
                return raw.exists() and 'may it use Bash: `rm -r build` (Clean up)' in raw.read_text(errors='replace')
            # Ten seconds blocked, then the keeper's own hook or its quiet: up to half a minute.
            check('the keeper hears the command, which is not on the screen', until(keeper_heard, 45),
                  cli('-s', 'keeper', 'mail').stdout)

            updated = cli('-s', 'bee', 'update')
            asks = until(lambda: talk(bee).get('asks'), 5)
            check('and still after an update of the server', updated.returncode == 0
                  and asks and asks['tool'] == 'Bash', (updated.stderr, talk(bee)))

            # The second helper goes on, then the agent itself stops: the first still waits (#2099).
            for state, event in (('working', 'PreToolUse'), ('idle', 'Stop')):
                cli('-s', 'bee', 'status', state, '--pane', bee.split('/')[1], stdin=json.dumps({
                    'hook_event_name': event, 'session_id': 'session-bee', 'tool_name': 'Bash',
                    'tool_input': {'command': 'make more'}}))
                shown = talk(bee)
                check(f'a dialog that stands there outweighs a later {event}', shown.get('state') == 'blocked'
                      and (shown.get('asks') or {}).get('input') == 'rm -r build', shown)

            text = cli('conversation', bee, '--last', '40').stdout
            check('for people it is printed as text', '▸ the user:' in text and '✓ Bash Build one' in text
                  and '? may it use Bash: Clean up' in text, text)

            def followed():
                shown = [json.loads(line) for line in follow.read_text().splitlines()]
                return [shown for shown in shown if shown['source'] == 'transcript']
            def prompts():
                return [e['order'] for shown in followed() for e in shown['entries']
                        if e['kind'] == 'prompt' and not e.get('gone')]
            until(lambda: len(prompts()) >= 4, 5)
            check('a follower got each prompt once, in order, across the update',
                  len(prompts()) == 4 and prompts() == sorted(prompts())
                  and [shown['fresh'] for shown in followed()].count(True) == 1,
                  (prompts(), [shown['fresh'] for shown in followed()],
                   followers[0].poll(), (root / 'follow-error').read_text()))

            tell(start_mute, 'please build five')
            mute = until(lambda: (talk(start_mute).get('answer') or {}).get('text'), 10)
            shown = talk(start_mute)
            check('without a transcript there is what the screen shows',
                  mute and shown['source'] == 'screen' and shown['entries'] == [], shown)

            # Esc ends a question and no hook says so.
            session, pane = start_mute.split('/')
            until(lambda: 'something else on' in cli('-s', session, 'read', '--pane', pane).stdout, 10)
            tell(start_mute, 'ASK about six')
            asked = until(lambda: talk(start_mute).get('state') == 'blocked', 10)
            cli('-s', session, 'send', '--for-the-user', '--pane', pane, '--key', 'esc')
            # As after any turn: done until its pane was looked at.
            check('a question ended with Esc waits no more', asked
                  and until(lambda: talk(start_mute).get('state') in ('idle', 'done'), 10), talk(start_mute))
            typed = cli('-s', session, 'send', '--for-the-user', '--no-dialog', '--pane', pane, '--key', 'end')
            check('and a key from its conversation goes there again', typed.returncode == 0, typed.stderr)

            # Codex: its hook names the file before anything stands in it.
            rollout = root / 'rollout.jsonl'
            rollout.touch()
            cli('-s', session, 'status', 'working', '--pane', pane, stdin=json.dumps({
                'hook_event_name': 'SessionStart', 'session_id': 'x', 'transcript_path': str(rollout)}))
            until(lambda: talk(start_mute).get('source') == 'transcript', 5)
            prompt = {'type': 'UserMessage', 'id': 'u', 'content': [{'type': 'text', 'text': 'go'}]}
            rows = [('session_meta', {'id': 'x'}), ('event_msg', {'type': 'task_started'}),
                    ('event_msg', {'type': 'item_completed', 'item': prompt})]
            rollout.write_text(''.join(json.dumps({'timestamp': '2026-12-24T11:00:00.000Z', 'type': kind,
                                                   'payload': payload}) + '\n' for kind, payload in rows))
            codex = until(lambda: said(talk(start_mute), 'prompt'), 5)
            check('a transcript of Codex that was empty at first is read', codex == ['go'], talk(start_mute))

            missing = cli('conversation', 'bee/99', '--json')
            check('a pane that is not there is an error', missing.returncode != 0
                  and 'no pane' in missing.stderr, missing.stderr)
        finally:
            for follower in followers:
                follower.kill()
                follower.wait()
            for session in ('mute', 'steering', 'bee', 'keeper'):
                cli('-s', session, 'kill-server')
            assert not (root / 'notified').exists(), 'a notification reached the shim'
    print(f'{results.count(True)} passed, {results.count(False)} failed')
    return 0 if all(results) else 1


if __name__ == '__main__':
    # Ended from outside it still stops its servers.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    sys.exit(run(str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve())))

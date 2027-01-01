#!/usr/bin/env python3
"""End to end: a conversation as the phone apps read it, through their core
and a real `imkr remote`. Run after

    cargo build && cargo build -p imkr-mobile --example talk
    python3 tests/conversation_device.py [path/to/imkr [path/to/talk]]

The world and the fake agent are those of tests/conversation.py. Each case
prints PASS or FAIL; exit status 1 when any failed.
"""
import base64
import json
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from conversation import check, results, world


def free_port():
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


def until(predicate, seconds=10):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if found := predicate():
            return found
        time.sleep(.2)
    return predicate()


def run(binary, core):
    with tempfile.TemporaryDirectory(prefix='imkr-device-') as folder:
        root = Path(folder)
        env = world(root, binary)
        page, tls = free_port(), free_port()
        config = root / 'config.toml'
        config.write_text(config.read_text() + f'remote = false\nbrain_inbox = false\nrevive_sessions = false\n'
                          f'revive_at_boot = false\nremote_listen = "127.0.0.1:{page}"\n'
                          f'remote_tls_listen = "127.0.0.1:{tls}"\n')

        def cli(*args):
            return subprocess.run([binary, *args], env=env, text=True, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=30)

        def answers(port):
            try:
                socket.create_connection(('127.0.0.1', port), timeout=.2).close()
                return True
            except OSError:
                return False

        children = []
        env['TALK_TEST_AFTER'] = 'old-149'
        try:
            done = cli('-s', 'bee', 'new', '--start', '--', str(root / 'bin' / 'claude'), 'bee')
            assert done.returncode == 0, done.stderr
            assert until((root / 'bee' / 'ready').exists)
            panes = json.loads(cli('-s', 'bee', 'list', '--json').stdout)
            pane = str(next(p['pane'] for p in panes if p.get('program') == 'claude'))
            # A long conversation, from before: more than a device gets at once.
            transcript = root / 'bee' / 'transcript.jsonl'
            old = [{'type': 'user', 'uuid': f'old-{n}', 'parentUuid': f'old-{n - 1}' if n else None,
                    'timestamp': '2026-12-31T10:00:00.000Z', 'origin': {'kind': 'human'},
                    'message': {'content': f'old prompt {n}'}} for n in range(150)]
            transcript.write_text(''.join(json.dumps(row) + '\n' for row in old))

            remote = subprocess.Popen([binary, 'remote'], env=env, stdin=subprocess.DEVNULL,
                                      stdout=subprocess.DEVNULL, stderr=(root / 'remote.log').open('w'))
            children.append(remote)
            assert until(lambda: answers(page) and answers(tls)), (root / 'remote.log').read_text()
            paired = cli('remote', 'pair').stdout
            link = next(l.split('device: ', 1)[1] for l in paired.splitlines() if 'Open on the device' in l)
            app = subprocess.Popen([core, link, 'bee', pane], env=env, text=True, stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE, stderr=(root / 'core.log').open('w'))
            children.append(app)

            def ask(line='talk'):
                app.stdin.write(line + '\n')
                app.stdin.flush()
                return json.loads(app.stdout.readline() or 'null') or {}

            def tell(text):
                sent = cli('-s', 'bee', 'send', '--pane', pane, text)
                assert sent.returncode == 0, sent.stderr

            def texts(shown, kind):
                return [row['text'] for row in shown.get('rows', []) if row['kind'] == kind]

            def shows(word):
                shown = ask()
                return shown if any(f'CLOSING-{word}' in text for text in texts(shown, 'said')) else None

            tell('please build one')
            one = until(lambda: shows('one')) or ask()
            steps = [row for row in one.get('rows', []) if row['kind'] == 'steps']
            check('a turn arrives: the prompt, the step, the words', len(steps) == 1
                  and 'Build one' in steps[0]['text'] and 'state: Done' in steps[0]['text']
                  and texts(one, 'prompt')[-1] == 'please build one', one)
            whole = ask(f'entry {steps[0]["order"]}') if steps else {}
            check('a step is there whole when asked for',
                  whole == {'input': 'make one', 'result': 'built one'}, whole)

            counts = [len(one.get('rows', []))]
            while ask('older').get('older') and len(counts) < 10:
                counts.append(len(ask('older').get('rows', [])))
            every = ask('older')
            prompts = texts(every, 'prompt')
            check('what came before is had page by page, each once, to the first', one.get('older')
                  and prompts == [f'old prompt {n}' for n in range(150)] + ['please build one'],
                  (counts, len(prompts), prompts[:2]))

            tell('ASK about two')
            asks = until(lambda: ask().get('asks'))
            check('a question arrives with its command', asks == {'tool': 'Bash', 'input': 'rm -r build'}, asks)
            # Another helper goes on (#2099): the app is told that the first waits still.
            bee = ('-s', 'bee', 'status', 'working', '--pane', pane)
            subprocess.run([binary, *bee], env=env, text=True, capture_output=True, timeout=30, input=json.dumps(
                {'hook_event_name': 'PreToolUse', 'session_id': 'session-bee', 'tool_name': 'Bash',
                 'tool_input': {'command': 'make more'}}))
            refused = [ask(line).get('error', '') for line in ('type yes', 'enter')]
            time.sleep(1)
            check('what is typed in the conversation does not get into the dialog',
                  all('waits for an answer' in why for why in refused)
                  and (ask().get('asks') or {}).get('input') == 'rm -r build', (refused, ask().get('asks')))
            # Nothing but the user's own keys gets past a question for rights.
            tap = subprocess.Popen([binary, 'tap', f'bee/{pane}'], env=env, text=True,
                                   stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
            children.append(tap)
            keys = base64.b64encode(b'please build three\r').decode()
            tap.stdin.write(json.dumps({'input': keys}) + '\n')
            tap.stdin.flush()
            three = until(lambda: shows('three')) or ask()
            check('and goes when it is answered', three.get('asks') is None
                  and texts(three, 'prompt')[:1] == ['old prompt 0'], three.get('asks'))

            ask('lost')
            again = until(lambda: shows('three')) or ask()
            check('a new watch has the latest again, not everything',
                  0 < len(again.get('rows', [])) <= 60 and again.get('older'), len(again.get('rows', [])))

            updated = cli('-s', 'bee', 'update')
            tell('please build four')
            four = until(lambda: shows('four')) or ask()
            check('it goes on over an update of the server', updated.returncode == 0
                  and len(texts(four, 'prompt')) == len(set(texts(four, 'prompt')))
                  and 'please build four' in texts(four, 'prompt'), (updated.stderr, four))
            typed = [ask('type yes'), ask('enter')]
            yes = until(lambda: 'yes' in texts(ask(), 'prompt'))
            check('with nothing asked it is typed', typed == ['typed'] * 2 and yes, (typed, ask()))
        finally:
            for child in reversed(children):
                child.kill()
                child.wait()
            cli('-s', 'bee', 'kill-server')
            assert not (root / 'notified').exists(), 'a notification reached the shim'
    print(f'{results.count(True)} passed, {results.count(False)} failed')
    return 0 if all(results) else 1


if __name__ == '__main__':
    # Ended from outside it still stops its servers.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    given = sys.argv[1:] + ['target/debug/imkr', 'target/debug/examples/talk'][len(sys.argv) - 1:]
    sys.exit(run(*(str(Path(path).resolve()) for path in given)))

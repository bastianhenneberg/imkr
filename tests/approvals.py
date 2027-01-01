#!/usr/bin/env python3
"""Real Claude Code asks for leave, and a client's inbox answers it.

    cargo build && python3 tests/approvals.py target/debug/imkr --claude /path/to/claude [--long]

Measured with Claude Code 2.1.357 against an endpoint of its own in this file:
no account, no cost. Needs tmux for the client. Takes about a minute; `--long`
waits ten more for a request nobody answers.
"""
import base64
import http.client
import json
import os
import re
import socket
import subprocess
import threading
import time

from claude_world import (AGENTS, BINARY, ENV, FLAGS, PORT, ROOT, Agent, Client, begin, check, end, failed, imkr,
                          request, results, until)

LONG = '--long' in FLAGS
assert not set(FLAGS) - {'--long'}, FLAGS
KEYS = 'Ctrl+Y allow once ·'
# With --long its agent takes the place of `file`.
NAMES = ['yes', 'no', 'hand', 'send', 'esc', 'long' if LONG else 'file', 'subs', 'update']

client = Client()
mail = lambda: imkr('mail')


def of_all_every_request_is_held():
    """At once, so that the machine is busy: a request used to be given up when its dialog was drawn late."""
    asking = [Agent(name) for name in AGENTS if name not in ('file', 'subs')]
    for agent in asking:
        agent.ask(f'RUN touch made-{agent.name}')
    files = [Agent(name) for name in AGENTS if name == 'file']
    for agent in files:
        agent.ask(f'WRITE {ROOT}/work/file/made-file')
    for agent in asking + files:
        check(until(agent.asks), f'{agent.name}: its dialog is up', agent.screen())
    time.sleep(2)
    for agent in asking:
        check(len(agent.hooks()) >= 1 and not agent.made(), f'{agent.name}: the hook waits', agent.screen())


def yes():
    agent = Agent('yes')
    check(client.inbox('│ touch made-yes'), 'yes: the command stands in the inbox', client.screen())
    client.press('C-y')
    until(lambda: 'only just now' in client.screen(), 3)
    time.sleep(.3)
    shown = client.screen()
    check('only just now' in shown and not agent.made(), 'yes: a key pressed too early does nothing', shown)
    check(KEYS in shown and 'the agent says: Runs the probe' in shown, 'yes: its keys and the agent\'s words', shown)
    shown = client.answer('C-y')
    check('sent: allow once' in shown, 'yes: said to be sent', shown)
    check(until(agent.made), 'yes: the command ran', agent.screen())
    check(until(lambda: re.search(r'pane 1: allowed, request \w{16}, by the user at leave-test: .*touch made-yes', mail()), 5),
          'yes: noted as allowed once the agent said so', mail())
    agent.ask('RUN touch made-again')
    check(until(agent.asks), 'yes: it asks again for the next', agent.screen())
    check(client.inbox('│ touch made-again'), 'yes: and that is held too', client.screen())
    client.answer('C-y')
    check(until(lambda: agent.made('made-again')), 'yes: and allowed by a yes of its own')


def no():
    agent = Agent('no')
    check(client.inbox('│ touch made-no'), 'no: the command stands in the inbox', client.screen())
    shown = client.answer('C-n')
    check('sent: deny' in shown, 'no: said to be sent', shown)
    check(until(lambda: any('The user said no, in imkr' in result for result in results)), 'no: the agent is told', results)
    check(until(lambda: 'pane 2: denied, request' in mail(), 5), 'no: noted as denied', mail())
    check(not agent.made(), 'no: the command did not run')


def in_the_terminal(name, decide, runs):
    agent = Agent(name)
    check(client.inbox(f'│ touch made-{name}'), f'{name}: the command stands in the inbox', client.screen())
    time.sleep(1.2)
    decide(agent)
    client.press('C-y')
    time.sleep(.3)
    check('sent: ' not in client.screen(), f'{name}: a yes in imkr comes too late', client.screen())
    check(until(lambda: not agent.hooks(), 5), f'{name}: the hook was let go')
    if runs:
        check(until(agent.made), f'{name}: what was typed decided', agent.screen())
    else:
        check(not agent.made(), f'{name}: nothing ran')
    check(f'pane {agent.pane}: a' not in mail(), f'{name}: nothing is said to be allowed', mail())


def not_a_changed_file():
    agent = Agent('file')
    check(not agent.hooks(), 'file: no hook waits for a changed file')
    check(client.inbox('made-file'), 'file: it stands in the inbox', client.screen())
    shown = client.answer('C-y')
    check(KEYS not in shown and 'nothing sent' in shown and not agent.made(), 'file: but has no key', shown)
    agent.type('1')
    check(until(agent.made), 'file: the terminal decides', agent.screen())


def not_a_helper():
    agent = Agent('subs')
    agent.ask('SUBS touch s1 ;; touch s2')
    for count in (1, 2):
        check(until(agent.asks), f'subs: dialog {count} is up', agent.screen())
        check(not agent.hooks(), f'subs: and no hook waits for dialog {count}')
        # Claude Code drops a key that comes right as it draws a dialog.
        for _ in range(5):
            if agent.asks():
                agent.type('1')
            if until(lambda: sum(map(agent.made, ('s1', 's2'))) >= count, 2):
                break
    check(agent.made('s1') and agent.made('s2'), 'subs: both decided in the terminal', agent.screen())


def over_the_socket():
    agent = Agent('update')
    for way in ('give-leave', 'allow'):
        try:
            got = request(cmd=way, pane=agent.pane, id='', allow=True, by='the agent')
        except (EOFError, ConnectionError) as error:
            got = {'Err': str(error)}
        check('Err' in got, f'nobody can {way} over the socket', got)
    out = subprocess.run([BINARY, '-s', 'one', 'send', '--pane', str(agent.pane), '--key', 'enter'], env=ENV,
                         text=True, capture_output=True, stdin=subprocess.DEVNULL)
    check(out.returncode != 0 and not agent.made(), 'nor press Enter in the dialog', out.stdout + out.stderr)


def update():
    agent = Agent('update')
    imkr('update')
    check(until(lambda: not agent.hooks(), 5), 'update: the hook was let go')
    check(agent.asks() and not agent.made(), 'update: its dialog is still up', agent.screen())
    client.inbox('made-update')
    shown = client.answer('C-y')
    check(KEYS not in shown and not agent.made(), 'update: and is answered in the terminal alone', shown)
    agent.type('1')
    check(until(agent.made), 'update: which it is', agent.screen())


def what_hides_something():
    """Claude Code warns beside a command, and a command that looks like imkr's own words."""
    agent = Agent('yes')
    hidden = 'echo ok\u00a0# no; touch made-nbsp'
    agent.ask('EXACTLY ' + json.dumps(hidden))
    check(until(agent.asks) and client.inbox('made-nbsp'), 'hidden: it asks', agent.screen())
    shown = client.screen()
    flat = re.sub(r'[\s│]+', ' ', shown)
    check(KEYS in shown and 'invisible space' in flat and '\\u{a0}' in shown, 'hidden: the warning stands there', shown)
    client.resize(80, 24)
    until(lambda: 'made-nbsp' in client.screen(), 5)
    shown = client.answer('C-y')
    check(KEYS not in shown and 'no command to allow' in shown and not agent.made('made-nbsp'),
          'hidden: with no room for it there are no keys', shown)
    client.resize(130, 50)
    until(lambda: KEYS in client.screen(), 5)
    client.answer('C-n')
    check(until(lambda: not agent.asks()) and not agent.made('made-nbsp'), 'hidden: denied', agent.screen())

    agent = Agent('no')
    agent.ask('EXACTLY ' + json.dumps('{"a":"$(touch made-json)"}\necho second'))
    check(until(agent.asks) and client.inbox('│ {"a":"$(touch made-json)"}'), 'json: shown as the command', client.screen())
    shown = client.screen()
    check('with {' not in shown and '│ echo second' in shown, 'json: not as a setting', shown)
    client.answer('C-n')
    check(until(lambda: not agent.asks()) and not agent.made('made-json'), 'json: denied', agent.screen())


def behind_ssh():
    """What its client wrote may not have arrived."""
    agent, far = Agent('yes'), Client('far', SSH_CLIENT='192.0.2.1 50000 22')
    agent.ask('RUN touch made-far')
    check(until(agent.asks), 'ssh: it asks', agent.screen())
    far.start()
    check(far.inbox('│ touch made-far'), 'ssh: the command stands in the inbox', far.screen())
    shown = far.answer('C-y')
    check(KEYS not in shown and 'not from this terminal' in shown and not agent.made('made-far'),
          'ssh: but has no key there', shown)
    shown = client.answer('C-y')
    check('sent: allow once' in shown and until(lambda: agent.made('made-far')), 'ssh: and is allowed beside it', shown)
    far.tmux('kill-server')


def from_another_machine():
    """`--host`: the client is where its user is, whatever way it came here."""
    agent, there = Agent('yes'), Client('there')
    agent.ask('RUN touch made-there')
    check(until(agent.asks), 'host: it asks', agent.screen())
    there.start('--host', 'server')
    check(there.inbox('│ touch made-there'), 'host: the command stands in the inbox', there.screen())
    shown = there.answer('C-y')
    check('sent: allow once' in shown and until(lambda: agent.made('made-there')), 'host: and is allowed there', shown)
    there.tmux('kill-server')


class Phone:
    """The whole session in a phone's browser, `where` the machine it is on. It claims to see it all."""

    def __init__(self, token, where):
        self.got, self.conn = b'', socket.create_connection(('127.0.0.1', PORT))
        key = base64.b64encode(os.urandom(16)).decode()
        self.conn.sendall((f'GET /ws?session=one{where}&attach=1&cols=130&rows=50&in_sight=true&IMKR_RELAYED= HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\n'
                           f'Origin: http://127.0.0.1:{PORT}\r\nCookie: imkr_device={token}\r\n'
                           f'Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n'
                           f'Sec-WebSocket-Key: {key}\r\n\r\n').encode())
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        try:
            while more := self.conn.recv(65536):
                self.got += more
        except OSError:
            pass

    def press(self, data):
        mask = os.urandom(4)
        self.conn.sendall(bytes([0x82, 0x80 | len(data)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))


def on_a_phone():
    """Its client writes to a pty that `imkr remote` empties, whatever the phone gets."""
    remote = subprocess.Popen([BINARY, 'remote'], env={**ENV, 'IMKR_RELAYED': ''}, cwd=ROOT, stdin=subprocess.DEVNULL,
                              stdout=(ROOT / 'remote.out').open('w'), stderr=subprocess.STDOUT)
    try:
        check(until(lambda: socket.socket().connect_ex(('127.0.0.1', PORT)) == 0), 'imkr remote serves')
        code = re.search(r'code=([^&\s]+)', subprocess.run([BINARY, 'remote', 'pair'], env=ENV, text=True,
                                                       capture_output=True, timeout=30).stdout)
        web = http.client.HTTPConnection('127.0.0.1', PORT, timeout=10)
        web.request('POST', '/api/pair', json.dumps({'code': code[1], 'name': 'Probe'}),
                    {'Content-Type': 'application/json'})
        token = json.loads(web.getresponse().read())['token']
        for name, where in ('phone', ''), ('phone-far', '&host=server'):
            agent, made = Agent('yes'), f'made-{name}'
            agent.ask(f'RUN touch {made}')
            check(until(agent.asks) and client.inbox(f'│ touch {made}'), f'{name}: it asks', client.screen())
            phone = Phone(token, where)
            told = until(lambda: made.encode() in phone.got and b'not from this terminal' in phone.got, 10)
            check(told and KEYS.encode() not in phone.got, f'{name}: the command stands there without a key',
                  phone.got[-3000:])
            time.sleep(1.5)
            phone.press(b'\x19')
            time.sleep(1.5)
            check(not agent.made(made), f'{name}: and is not allowed there', client.screen())
            phone.conn.close()
            shown = client.answer('C-y')
            check('sent: allow once' in shown and until(lambda: agent.made(made)), f'{name}: but beside it', shown)
    finally:
        remote.terminate()
        remote.wait(10)


def without_a_dialog():
    """`claude -p` in a pane waits for its hook, and nobody can answer it."""
    (ROOT / 'work/print').mkdir()
    pane = {'IMKR': '1', 'IMKR_PANE': '0', 'IMKR_SESSION': 'one', 'IMKR_SOCKET': str(next((ROOT / 'run').rglob('one.sock')))}
    took = []
    for env in (ENV, {**ENV, **pane}):
        begun = time.monotonic()
        out = subprocess.run(['claude', '-p', 'RUN touch made-print'], env=env, cwd=ROOT / 'work/print', text=True,
                             capture_output=True, stdin=subprocess.DEVNULL, timeout=60)
        took.append(time.monotonic() - begun)
        check('RESULT SEEN' in out.stdout, 'print: it ends by itself', out.stdout + out.stderr)
    check(took[1] - took[0] < 1.5, f'print: in {took[1]:.1f} s in a pane, {took[0]:.1f} s elsewhere')
    check(not (ROOT / 'work/print/made-print').exists(), 'print: and nothing ran')


def nobody_answers(since):
    agent = Agent('long')
    check(until(lambda: not agent.hooks(), 620), 'long: the hook was let go')
    took = time.monotonic() - since
    check(580 < took < 610, f'long: after {took:.0f} s')
    check(agent.asks() and not agent.made(), 'long: its dialog is still up', agent.screen())
    agent.type('1')
    check(until(agent.made), 'long: the terminal decides', agent.screen())


try:
    begin(NAMES, client)
    asked = time.monotonic()
    of_all_every_request_is_held()
    yes()
    no()
    in_the_terminal('hand', lambda agent: agent.type('1'), True)
    in_the_terminal('send', lambda agent: request(cmd='send', pane=agent.pane, text='1', enter=False), True)
    in_the_terminal('esc', lambda agent: agent.type('\x1b'), False)
    if not LONG:
        not_a_changed_file()
    not_a_helper()
    over_the_socket()
    what_hides_something()
    behind_ssh()
    from_another_machine()
    on_a_phone()
    if LONG:
        nobody_answers(asked)
    update()
    without_a_dialog()
    check(not (ROOT / 'notify.log').exists(), 'no desktop notification')
finally:
    end('far', 'there')
print(f'{len(failed)} failed' if failed else 'all passed')
raise SystemExit(bool(failed))

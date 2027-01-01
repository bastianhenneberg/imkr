#!/usr/bin/env python3
"""End to end: `imkr msg --wait` waits for the turn that worked on the
message and gives back its answer, by exit code: 0 answered, 1 failed or
never arrived, 2 the agent asks something; and `imkr spawn --request-id`
starts one bee however often it is called. Run after cargo build; stdlib only:

    python3 tests/msg_wait.py [path/to/imkr [case …]]
    python3 tests/msg_wait.py path/to/imkr old path/to/an/older/imkr

Without a case all but `old` run side by side, each in a process and a world
of its own:

    turns    answers of a resting, a fast and a busy agent, one longer than
             the screen, a failure and a question; stdout is the answer alone
    jobs     an agent that leaves jobs running is waited for until it ends
    lost     its server is killed while it works: said, exit 1
    update   `imkr update` while waiting changes nothing
    shell    a pane without an agent: the message waits, that is no answer
    following the next turn, begun at once, asks something
    stopped  the user stops the turn with Esc, and then asks something else
    queued   overdue behind a long turn, but still on its way
    revived  its server is killed and back within a moment
    requeued the same, with the message not yet taken
    silent   an agent without hooks: its state is watched, the screen read
    request  the same request id twice, twice at once, and for another name
    there    all of it on another machine, and a connection that breaks
    old      a server of an older imkr: the same exit codes

The world and the fake Claude Code are those of tests/mail_crash.py; here
the fake also writes a transcript as Claude Code does.
"""
import json
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from mail_crash import FAKE as BASE, MACHINE, World, check, finished, patched  # noqa: E402

# A bee's is started without an argument: named like its session.
FAKE = patched(BASE, "name = sys.argv[-1].removeprefix('session-')\n",
               "name = (sys.argv[-1] if len(sys.argv) > 1 else os.environ['IMKR_SESSION']).removeprefix('session-')\n")
# The transcript, in the shape of Claude Code's.
FAKE = patched(FAKE, "def hook(state, event, **more):\n    payload = dict(",
               "talk = root / 'talk.jsonl'\n"
               # Each line names the one before: a prompt that does not went
               # back to the beginning, and takes back all there was.
               "latest = json.loads(talk.read_text().splitlines()[-1])['uuid'] if talk.exists() else None\n"
               "def write(**row):\n"
               "    global latest\n"
               "    row['timestamp'] = time.strftime('%Y-%m-%dT%H:%M:%S.000Z', time.gmtime())\n"
               "    row['parentUuid'] = latest; latest = row['uuid'] = os.urandom(6).hex()\n"
               "    with open(talk, 'a') as f:\n"
               "        f.write(json.dumps(row) + '\\n')\n"
               "def hook(state, event, **more):\n"
               "    if 'silent' in name: return None\n"
               "    payload = dict(transcript_path=str(talk), ")
FAKE = patched(FAKE, "    accepted.append(text); saw('prompt', text)\n",
               "    accepted.append(text); saw('prompt', text)\n"
               "    write(type='user', origin={'kind': 'human'}, message={'content': text})\n")
FAKE = patched(FAKE, "        saw('hook', hooked[-1])\n    begin(",
               "        saw('hook', hooked[-1])\n"
               "        write(type='attachment', attachment={'type': 'hook_additional_context',\n"
               "              'hookEvent': 'UserPromptSubmit', 'content': [hooked[-1]]})\n    begin(")
FAKE = patched(FAKE, "    transcript.append(f'● ERGEBNIS-{len(turns)} fertig')\n    draw(); save()\n",
               "    if 'FAIL' in working_on:\n"
               "        transcript.append('● API Error: overloaded'); draw(); save()\n"
               "        hook('failed', 'StopFailure', error='overloaded'); return\n"
               "    if 'ASK' in working_on:\n"
               "        global asking; asking = True\n"
               "        transcript.append('● May I push the branch?'); draw(); save()\n"
               "        hook('blocked', 'Notification'); return\n"
               "    answer = f'ANTWORT-{len(turns)} auf {working_on.split()[-1]}'\n"
               "    transcript.append('● ' + answer)\n    draw(); save()\n"
               "    more = [f'Zeile {i}' for i in range(80)] if 'LANG' in working_on else ['zweite Zeile']\n"
               "    write(type='assistant', message={'model': 'claude-opus-5-5', 'stop_reason': 'end_turn',\n"
               "          'content': [{'type': 'text', 'text': '\\n'.join([answer, *more])}]})\n")
FAKE = patched(FAKE, "        hooked.append(got.get('reason', '')); saw('hook', hooked[-1])\n",
               "        hooked.append(got.get('reason', '')); saw('hook', hooked[-1])\n"
               "        write(type='user', isMeta=True, message={'content': 'Stop hook feedback:\\n' + hooked[-1]})\n")
FAKE = patched(FAKE, "    working_until = time.monotonic() + (900 if 'LONG' in whole + text else 3)\n",
               "    working_until = time.monotonic() + (.05 if 'FAST' in whole + text else 8 if 'SLOW' in text else 3)\n")


# Esc: Claude Code ends the turn and no hook says so.
FAKE = patched(FAKE, "        if what == 'finish':\n            finish()\n",
               "        if what == 'finish':\n            finish()\n"
               "        if what == 'esc':\n"
               "            working_until = None; transcript.append('Interrupted by user')\n"
               "            write(type='user', message={'content': [{'type': 'text',\n"
               "                  'text': '[Request interrupted by user]'}]})\n"
               "            draw(); save()\n")


def ask(world, address, text, timeout=45, binary=None):
    """`imkr msg --wait`: exit code, stdout, stderr."""
    began = time.monotonic()
    done = world.cli('msg', '--wait', address, text, timeout=timeout, binary=binary)
    took = time.monotonic() - began
    print(f'INFO {text}: exit {"none" if done is None else done.returncode} after {took:.1f} s', flush=True)
    return (None, '', '') if done is None else (done.returncode, done.stdout, done.stderr)


def turns(world):
    address = world.start('agent')
    code, out, err = ask(world, address, 'FRAGE-EINS')
    check('done: exit 0, stdout is the whole answer and nothing else',
          (code, out) == (0, 'ANTWORT-1 auf FRAGE-EINS\nzweite Zeile\n'), (code, out, err))
    check('done: the receipt is on stderr', 'pane' in err, err)
    world.rest('agent')
    code, out, err = ask(world, address, 'FAST-FRAGE')
    check('fast: a turn over before anybody looks is seen all the same',
          code == 0 and out.startswith('ANTWORT-2 auf FAST-FRAGE\n'), (code, out, err))
    world.rest('agent')
    # The agent is at another turn: its end is not the answer.
    world.cli('msg', address, 'SLOW-VORHER')
    world.until(lambda: world.in_turn('agent'), 30)
    code, out, err = ask(world, address, 'FRAGE-ZWEI')
    check('busy: the answer to this message, not the end of the turn before',
          code == 0 and 'FRAGE-ZWEI' in out and 'SLOW-VORHER' not in out, (code, out, err))
    world.rest('agent')
    code, out, err = ask(world, address, 'BITTE-LANG')
    check('long: an answer longer than the screen comes whole',
          code == 0 and out.startswith('ANTWORT-') and out.endswith('Zeile 79\n') and out.count('\n') == 81,
          (code, out[-200:], err))
    world.rest('agent')
    code, out, err = ask(world, address, 'BITTE-FAIL')
    check('failed: exit 1, why on stderr, nothing on stdout',
          (code, out) == (1, '') and 'overloaded' in err.lower(), (code, out, err))
    asker = world.start('asker')
    code, out, err = ask(world, asker, 'BITTE-ASK')
    check('asks: exit 2, with the question', code == 2 and 'May I push the branch?' in out, (code, out, err))


def jobs(world):
    address = world.start('jobs')
    ended = []

    def end_jobs():
        world.until(lambda: world.starts('jobs') and not world.working('jobs')
                    and world.times('jobs', 'JOBS') == 1, 30)
        time.sleep(6)
        ended.append(time.monotonic())
        world.do('jobs', 'jobs-end')
    threading.Thread(target=end_jobs, daemon=True).start()
    code, out, err = ask(world, address, 'MIT-JOBS', timeout=60)
    check('jobs: not over before the agent took up its turn again and ended it',
          code == 0 and ended and time.monotonic() - ended[0] > 10, (code, out, err, ended))


def lost(world):
    address = world.start('lost')

    def crash():
        world.until(lambda: world.in_turn('lost'), 30)
        time.sleep(1)
        world.crash('lost')
    threading.Thread(target=crash, daemon=True).start()
    code, out, err = ask(world, address, 'SLOW-FRAGE')
    check('lost: the server went away: exit 1 and said', (code, out) == (1, '') and 'went away' in err,
          (code, out, err))
    world.back('lost')


def update(world):
    address = world.start('update')
    said = []

    def updates():
        world.until(lambda: world.in_turn('update'), 30)
        for _ in range(4):
            said.append(world.cli('-s', 'update', 'update').returncode)
            time.sleep(1)
    replacing = threading.Thread(target=updates)
    replacing.start()
    code, out, err = ask(world, address, 'SLOW-FRAGE')
    replacing.join()
    check('update: the server is replaced meanwhile, the answer comes all the same',
          code == 0 and 'SLOW-FRAGE' in out and said == [0] * 4, (code, out, err, said))


def meanwhile(what):
    thread = threading.Thread(target=what, daemon=True)
    thread.start()
    return thread


def shell(world):
    world.start('shell')
    world.cli('-s', 'shell', 'new', '--', '/bin/sh', '-i')
    panes = json.loads(world.cli('-s', 'shell', 'list', '--json').stdout)
    pane = next(p['pane'] for p in panes if p.get('program') != 'claude')
    code, out, err = ask(world, f'{MACHINE}:shell/{pane}', 'FRAGE-AN-SHELL', timeout=60)
    check('shell: nobody there to answer: exit 1, and said that the message waits',
          (code, out) == (1, '') and 'waits there' in err, (code, out, err))


def following(world):
    address = world.start('following')

    def other():
        world.until(lambda: world.in_turn('following'), 30)
        world.cli('msg', address, 'ANDERE FAST ASK')
    meanwhile(other)
    code, out, err = ask(world, address, 'SLOW-MEINE')
    check('following: the question of the next turn is not taken for the answer',
          code == 0 and out.startswith('ANTWORT-1 auf SLOW-MEINE\n'), (code, out, err))


def stopped(world):
    address = world.start('stopped')

    def esc():
        world.until(lambda: world.in_turn('stopped'), 30)
        time.sleep(1)
        world.do('stopped', 'esc')
    meanwhile(esc)
    code, out, err = ask(world, address, 'SLOW-MEINE')
    check('stopped: Esc ends the wait: exit 1 and said', (code, out) == (1, '') and 'user stopped' in err,
          (code, out, err))

    address = world.start('hurried')

    def esc_and_ask():
        world.until(lambda: world.in_turn('hurried'), 30)
        time.sleep(1)
        world.do('hurried', 'esc')
        world.until(lambda: not world.working('hurried'), 5)
        world.cli('-s', 'hurried', 'send', '--append', '--pane', address.split('/')[-1], 'FAST-ANDERES')
    meanwhile(esc_and_ask)
    code, out, err = ask(world, address, 'SLOW-MEINE')
    check('stopped: the answer to the next prompt is not taken for this one\'s',
          (code, out) == (1, '') and 'user stopped' in err and world.times('hurried', 'FAST-ANDERES') == 1,
          (code, out, err, world.saw('hurried')))


def queued(world):
    world.env['IMKR_TEST_MAIL_OVERDUE'] = '4'
    address = world.start('queued')
    world.cli('msg', address, 'WARMUP')
    world.until(lambda: world.times('queued', 'WARMUP') == 1, 30)
    world.rest('queued')
    world.cli('msg', address, 'SLOW-VORHER')
    world.until(lambda: world.in_turn('queued'), 30)
    code, out, err = ask(world, address, 'FRAGE-SPAET', timeout=60)
    check('queued: overdue behind a long turn, it is waited for all the same, and said',
          code == 0 and 'FRAGE-SPAET' in out and 'do not send it again' in err, (code, out, err))
    check('queued: it went there once', world.times('queued', 'FRAGE-SPAET') == 1, world.saw('queued'))


def revived(world):
    address = world.start('revived')
    time.sleep(2.5)

    def crash():
        world.until(lambda: world.in_turn('revived'), 30)
        time.sleep(3)
        world.crash('revived')
        world.cli('revive', 'revived')
    meanwhile(crash)
    code, out, err = ask(world, address, 'SLOW-MEINE')
    check('revived: its server is another one before anybody noticed: exit 1 and said',
          (code, out) == (1, '') and 'started again' in err, (code, out, err))


def requeued(world):
    address = world.start('requeued')
    world.cli('msg', address, 'WARMUP')
    world.until(lambda: world.times('requeued', 'WARMUP') == 1, 30)
    world.rest('requeued')
    world.cli('msg', address, 'SLOW-VORHER')
    world.until(lambda: world.in_turn('requeued'), 30)

    def crash():
        time.sleep(1.5)
        world.crash('requeued')
        world.cli('revive', 'requeued')
    meanwhile(crash)
    code, out, err = ask(world, address, 'FRAGE-WARTET', timeout=90)
    check('requeued: still queued when its server was killed, it is waited for and answered',
          code == 0 and 'FRAGE-WARTET' in out and world.times('requeued', 'FRAGE-WARTET') == 1,
          (code, out, err, world.saw('requeued')))


def silent(world):
    address = world.start('silent')
    code, out, err = ask(world, address, 'FRAGE-STILL', timeout=60)
    check('silent: exit 0 and what the screen shows of the answer',
          code == 0 and 'FRAGE-STILL' in out and 'bypass permissions' not in out and 'screen' in err,
          (code, out, err))


def request(world):
    folder = world.root / 'work'
    folder.mkdir()
    brief = world.root / 'brief.md'
    brief.write_text('Do the thing.\n')

    def spawn(name, *more):
        if name not in world.sessions:
            world.sessions.append(name)
        return world.cli('spawn', name, '--brief', str(brief), '--dir', str(folder), *more, timeout=70)
    first = spawn('bee', '--request-id', 'r-1')
    check('request: the bee starts', first.returncode == 0 and first.stdout == f'{MACHINE}:bee/0\n',
          (first.stdout, first.stderr))
    again = spawn('bee', '--request-id', 'r-1')
    check('request: once more, the same bee and nothing started',
          (again.returncode, again.stdout) == (0, first.stdout) and 'nothing started' in again.stderr,
          (again.stdout, again.stderr))
    plain = spawn('bee')
    check('request: without an id the name is taken, as before',
          plain.returncode == 1 and 'already' in plain.stderr, (plain.stdout, plain.stderr))
    other = spawn('wasp', '--request-id', 'r-1')
    check('request: an id stands for one bee', other.returncode == 1 and 'for the bee bee' in other.stderr,
          (other.stdout, other.stderr))
    both = []
    calls = [threading.Thread(target=lambda: both.append(spawn('twin', '--request-id', 'r-2')))
             for _ in range(2)]
    for call in calls:
        call.start()
    for call in calls:
        call.join()
    check('request: two calls at once, one bee, both get it',
          [(b.returncode, b.stdout) for b in both] == [(0, f'{MACHINE}:twin/0\n')] * 2,
          [(b.stdout, b.stderr) for b in both])
    running = [s['name'] for s in json.loads(world.cli('ls', '--json').stdout) if not s.get('dormant')]
    check('request: two bees run in all', sorted(running) == ['bee', 'twin'], running)
    kept = world.root / 'state/imkr/spawn-requests'
    modes = {p.name: oct(p.stat().st_mode & 0o777) for p in [kept, *kept.glob('*.json')]}
    check('request: its records are the user\'s alone',
          modes == {'spawn-requests': '0o700', 'r-1.json': '0o600', 'r-2.json': '0o600'}, modes)


def old(world, binary):
    """`world` runs the older imkr, `binary` is the newer `imkr msg`."""
    address = world.start('older')
    code, out, err = ask(world, address, 'FRAGE-ALT', timeout=60, binary=binary)
    check('old server: exit 0, with the answer', code == 0 and 'FRAGE-ALT' in out, (code, out, err))
    world.rest('older')
    code, out, err = ask(world, address, 'BITTE-FAIL', timeout=60, binary=binary)
    check('old server: failed, exit 1', (code, out) == (1, ''), (code, out, err))
    asker = world.start('asker')
    code, out, err = ask(world, asker, 'BITTE-ASK', timeout=60, binary=binary)
    check('old server: asks, exit 2', code == 2 and 'May I push the branch?' in out, (code, out, err))


SSH = """#!/usr/bin/env python3
import json, os, subprocess, sys, time
here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[1:]
if '-G' in args:
    sys.exit(1)
open(here + '/ssh.log', 'a').write(args[-1] + '\\n')
run = subprocess.Popen(['/bin/sh', '-c', args[-1]], env=json.load(open(here + '/there.json')))
# `cut` holds after how many seconds the connection breaks.
cut = here + '/cut'
if os.path.exists(cut):
    try:
        run.wait(float(open(cut).read()))
    except subprocess.TimeoutExpired:
        run.kill()
    print('Connection to drueben closed by remote host.', file=sys.stderr)
    sys.exit(255)
sys.exit(run.wait())
"""


def there(world):
    with World(world.binary, FAKE) as far:
        far.env.update(IMKR_HOSTNAME='drueben', PATH=f'{far.root}/bin:' + far.env['PATH'])
        own = far.root / '.local/bin'
        own.mkdir(parents=True)
        (own / 'imkr').symlink_to(far.binary)
        ssh = world.root / 'bin/ssh'
        ssh.write_text(SSH)
        ssh.chmod(0o755)
        (world.root / 'bin/there.json').write_text(json.dumps(far.env))
        cut = world.root / 'bin/cut'

        def calls(word):
            return (world.root / 'bin/ssh.log').read_text().count(word)
        address = far.start('agent').replace(MACHINE, 'drueben')
        code, out, err = ask(world, address, 'FRAGE-FERN')
        check('there: exit 0 and the answer alone',
              (code, out) == (0, 'ANTWORT-1 auf FRAGE-FERN\nzweite Zeile\n'), (code, out, err))
        far.rest('agent')
        cut.write_text('2')
        code, out, err = ask(world, address, 'SLOW-ABRISS')
        cut.unlink()
        check('there: broken off while waiting: exit 1, and said that it is there',
              (code, out) == (1, '') and 'not sent again' in err, (code, out, err))
        queued = list((world.root / 'state/imkr/outbox').glob('**/*'))
        far.until(lambda: far.times('agent', 'SLOW-ABRISS'), 20)
        check('there: it is not sent a second time', not queued and far.times('agent', 'SLOW-ABRISS') == 1,
              (queued, far.saw('agent')))
        asker = far.start('asker').replace(MACHINE, 'drueben')
        code, out, err = ask(world, asker, 'BITTE-ASK')
        check('there: asks: exit 2, with the question', code == 2 and 'May I push the branch?' in out,
              (code, out, err))
        brief = world.root / 'brief.md'
        brief.write_text('Do the thing.\n')
        (far.root / 'work').mkdir()
        far.sessions.append('bee')

        def spawn():
            return world.cli('spawn', 'bee', '--host', 'drueben', '--brief', str(brief), '--dir',
                             str(far.root / 'work'), '--request-id', 'r-1', timeout=70)
        # The bee starts, its answer never gets back.
        cut.write_text('60')
        first = spawn()
        cut.unlink()
        check('there: the answer to a spawn is lost', first.returncode == 1 and far.starts('bee') == 1,
              (first.stdout, first.stderr))
        again, once_more = spawn(), spawn()
        check('there: called again, the same bee, one start',
              [(r.returncode, r.stdout) for r in (again, once_more)] == [(0, 'drueben:bee/0\n')] * 2
              and far.starts('bee') == 1, [(r.stdout, r.stderr) for r in (again, once_more)])
        check('there: once it is known here, nobody is asked there', calls('spawn bee') == 2, calls('spawn bee'))


CASES = [turns, jobs, lost, update, shell, following, stopped, queued, revived, requeued, silent, request, there]


def side_by_side(binary):
    runs = [subprocess.Popen([sys.executable, __file__, binary, case.__name__],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            for case in CASES]
    for run in runs:
        print(run.communicate()[0], end='', flush=True)
    return not any(run.returncode for run in runs)


if __name__ == '__main__':
    mine = str(Path(sys.argv[1] if len(sys.argv) > 1 else 'target/debug/imkr').resolve())
    if len(sys.argv) < 3:
        sys.exit(0 if side_by_side(mine) else 1)
    if sys.argv[2] == 'old':
        with World(str(Path(sys.argv[3]).resolve()), FAKE) as older:
            old(older, mine)
    else:
        with World(mine, FAKE) as this:
            for case in CASES:
                if case.__name__ in sys.argv[2:]:
                    case(this)
    sys.exit(finished())

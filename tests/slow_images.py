#!/usr/bin/env python3
"""End to end for images on a slow line (task #12237): the screen stays usable while they come.

The worlds, the fake ssh and the guard are those of `far_line.py`. The program in the session
shows six images on `S`, then `#########` (`%%%%%%%%%` the second time), and the last key typed;
the line lets 256 KB a second through. Each client's terminal is a stand-in that takes the images
as the kitty graphics protocol has it.

  attached    a client attaches over the slow line to a session that holds the images: keys
              show at once, and then every image is there, byte for byte
  left        Ctrl+B d in the middle of the images ends the client at once, and its terminal
              does not wait for the rest of one
  broken      the line breaks in the middle of an image: the terminal waits for no more of it,
              and once the line is back every image comes
  hanging     a client that stands still in the middle of the images holds up nobody, and has
              them all once it goes on
  local       clients on the same machine: every image too, and how long that takes
  strict      a server that knows no marks gets no message it does not know from the client
  kept        `imkr update` in the middle of an image the program sends: that one and all others
              are there afterwards, the program has its answers, and no image data shows as text

With `--old PATH`, an imkr from before the marks (0.21.228):

  old_client  that one as the client: every image, on one connection
  old_server  that one as the server: the same
  updated     `imkr update` from that one to this in the middle of the images, with a client
              of each version attached: both stay, and get what the program shows from then on;
              the rest of the image sent just then, whose start the old one saw, is no text

Run: cargo build && python3 tests/slow_images.py [--old PATH] [--size KIB] [CASE...]
`--size` is that of one image, 512 KiB if not given: 3 MiB in all, 12 s on the slow line.
"""
import argparse, base64, concurrent.futures, os, random, re, shutil, signal, socket, struct, sys, time, traceback
from pathlib import Path

from far_line import REPO, Client, Worlds

IMAGES = 6

AGENT = r'''#!/usr/bin/python3
import base64, os, random, select, termios, time, tty
tty.setraw(0, termios.TCSANOW)
def out(data):
    while data:
        data = data[os.write(1, data):]
def image(n, stop=False):
    data = base64.b64encode(random.Random(n).randbytes(SIZE * 3 // 4))
    chunks = [data[i:i + (256 << 10)] for i in range(0, len(data), 256 << 10)]
    for i, chunk in enumerate(chunks):
        keys = b'a=T,f=24,s=3,v=3,i=%d,' % (100 + n) if i == 0 else b''
        command = b'\x1b[%d;1H\x1b_G' % (5 + n) + keys + b'm=%d;' % (i < len(chunks) - 1) + chunk + b'\x1b\\'
        if stop and i == 0:
            out(command[:-9999])
            open(os.path.expanduser('~/stopped'), 'w').close()
            time.sleep(4)
            command = command[-9999:]
        out(command)
n = rounds = answers = 0
out(b'\x1b[2Jkey[-]')
while True:
    n += 1
    if select.select([0], [], [], .05)[0]:
        typed = os.read(0, 4096).decode(errors='replace')
        answers += typed.count(';OK')
        out(f'\x1b[3;1Hanswers {answers}.'.encode())
        for c in typed:
            if c in 'SP':
                for i in range(IMAGES):
                    image(i, c == 'P' and i == 3)
                rounds += 1
                out(b'\x1b[2;1H' + b' #%'[rounds:rounds + 1] * 9)
            if c.isupper():
                out(f'\x1b[1;1Hkey[{c}]'.encode())
    out(f'\x1b[4;1Hcount {n}'.encode())
'''


class Kitty(Client):
    """`imkr` on a terminal that shows images. `got` has the text alone."""

    def __init__(self, env, *args, program=None):
        self.images, self.placed, self.loading = {}, set(), None
        self.wrong, self.whole_at, self.rest = [], [], b''
        if program:
            env = {**env, 'HOME': str(program)}
        super().__init__(env, *args)

    def read(self):
        while True:
            try:
                data = os.read(self.tty, 65536)
            except OSError:
                return
            if not data:
                return
            self.take(data)

    def take(self, data):
        now, self.rest = time.monotonic(), self.rest + data
        while True:
            start = self.rest.find(b'\x1b_G')
            if start < 0:
                # Perhaps the start of a command, at the very end.
                keep = next((n for n in (2, 1) if self.rest.endswith(b'\x1b_G'[:n])), 0)
                self.got.append((now, self.rest[:len(self.rest) - keep]))
                self.rest = self.rest[len(self.rest) - keep:]
                return
            end = self.rest.find(b'\x1b\\', max(start, len(self.rest) - len(data) - 1))
            if end < 0:
                self.got.append((now, self.rest[:start]))
                self.rest = self.rest[start:]
                return
            self.got.append((now, self.rest[:start]))
            self.command(self.rest[start + 3:end], now)
            self.rest = self.rest[end + 2:]

    def command(self, body, now):
        keys, _, payload = body.partition(b';')
        keys = dict(pair.split(b'=', 1) for pair in keys.split(b',') if b'=' in pair)
        action, image, place = keys.get(b'a', b't'), keys.get(b'i'), (keys.get(b'i'), keys.get(b'p'))
        if action == b'd':
            self.loading = None
            what = keys.get(b'd')
            if what == b'i':
                self.placed.discard(place)
            else:
                self.placed = {p for p in self.placed if what == b'I' and p[0] != image}
        elif action == b'p':
            if self.loading:
                self.wrong.append('placed within an image')
            elif image not in self.images:
                self.wrong.append(f'no image {image} to place')
            self.placed.add(place)
        else:
            if self.loading is None:
                self.placed = {p for p in self.placed if p[0] != image}
                self.loading = (image, [])
            elif image:
                self.wrong.append('an image within an image')
            self.loading[1].append(payload)
            if keys.get(b'm') != b'1':
                self.images[self.loading[0]] = b''.join(self.loading[1])
                self.loading = None
                self.whole_at.append(now)

    def has_all(self, size, within=30):
        """Seconds until every image was there and shown, None if it never was."""
        wanted = {base64.b64encode(random.Random(n).randbytes(size * 3 // 4)) for n in range(IMAGES)}
        start = time.monotonic()
        while time.monotonic() < start + within:
            if len(self.placed) == IMAGES and {self.images.get(p[0]) for p in list(self.placed)} == wanted:
                return max(self.whole_at) - self.born
            time.sleep(.05)
        return None


def echoes(client, keys):
    """How long each of `keys` takes to show, the longest first."""
    took = []
    for key in keys:
        start = time.monotonic()
        client.type(key)
        took.append(client.shows(key, start, 100) or 100)
        time.sleep(.3)
    return sorted(took, reverse=True)


def prompt(took):
    """Whether no key waited for image data. Most show as fast as ever; a busy machine may hold up
    one now and then, but by far not for the two seconds one image takes on the slow line."""
    return took[len(took) // 2] < .25 and took[0] < 1


def ms(took):
    return ', '.join(f'{t * 1000:.0f}' for t in took) + ' ms'


class World(Worlds):
    def __init__(self, options, lap, box):
        super().__init__(lap, box)
        self.size = options.size << 10
        agent = AGENT.replace('SIZE', str(self.size)).replace('IMAGES', str(IMAGES))
        (self.root / 'box/bin/claude').write_text(agent)
        for env in (self.lap, self.box):
            env['IMKR_GRAPHICS'] = '1'

    def kitty(self, env, *args, **program):
        start = time.monotonic()
        client = Kitty(env, *args, **program)
        assert client.shows('key[', start, 100) is not None, client.since(start)[-300:]
        return client

    def far_kitty(self, **program):
        return self.kitty(self.lap, '--host', 'box', '-s', 'work', **program)

    def holding(self):
        """The session with its images, and the client on the box that had them shown."""
        self.start()
        local = self.kitty(self.box, '-s', 'work')
        start = time.monotonic()
        local.type('S')
        assert local.shows('#' * 9, start, 40) is not None
        return local, start

    def connections(self):
        return len((self.root / 'proxy.log').read_text().splitlines())


def arrives(w, check, client, strict=True):
    took = client.has_all(w.size, 20 + 2 * IMAGES * w.size / (256 << 10))
    check(f'every image is there, after {took or 0:.1f} s', took is not None,
          f'{len(client.images)} images, {len(client.placed)} shown')
    if strict:
        check('sent as the protocol has it', not client.wrong, client.wrong[:5])
    check('on one connection', client.proc.poll() is None and w.connections() == 1, w.connections())


def attached(w, check, quick=prompt):
    w.holding()
    w.flag('slow')
    far = w.far_kitty()
    took = echoes(far, 'QWXYZJV')
    still = not far.whole_at or far.loading or len(far.whole_at) < IMAGES
    check(f'keys show while the images come: {ms(took)}', quick(took) and still, f'still coming: {still}')
    arrives(w, check, far)


def left(w, check):
    w.holding()
    w.flag('slow')
    far = w.far_kitty()
    time.sleep(1)
    start = time.monotonic()
    far.type('\x02')
    far.type('d')
    ended = far.ends(100)
    took = time.monotonic() - start
    time.sleep(.2)
    check(f'Ctrl+B d ends it: {ms([took])}', ended == 0 and took < 1, far.since(start)[-200:])
    check('in the middle of the images', len(far.whole_at) < IMAGES, len(far.whole_at))
    check('the terminal waits for no more of one', far.loading is None and not far.rest)
    check('it says it was detached', '[detached]' in far.since(start))


def broken(w, check):
    w.holding()
    w.flag('slow')
    far = w.far_kitty()
    start = time.monotonic()
    while not far.loading and time.monotonic() < start + 10:
        time.sleep(.01)
    w.flag('cut')
    check('the client says the connection is lost', far.shows('connection to box lost', start) is not None)
    time.sleep(.3)
    check('in the middle of the images', len(far.whole_at) < IMAGES, len(far.whole_at))
    check('the terminal waits for no more of one', far.loading is None and not far.rest, far.loading)
    w.flag('cut', False)
    w.flag('slow', False)
    far.type('\r')
    check('back, every image comes', far.has_all(w.size) is not None, len(far.placed))
    check('sent as the protocol has it', not far.wrong, far.wrong[:5])


def hanging(w, check):
    local, _ = w.holding()
    w.flag('slow')
    far = w.far_kitty()
    time.sleep(1)
    far.proc.send_signal(signal.SIGSTOP)
    try:
        took = echoes(local, 'QWXYZJVQWX')
    finally:
        far.proc.send_signal(signal.SIGCONT)
    check(f'the other client sees its keys: {ms(took)}', prompt(took))
    check('in the middle of the images', len(far.whole_at) < IMAGES, len(far.whole_at))
    w.flag('slow', False)
    check('going on, every image comes', far.has_all(w.size) is not None, len(far.placed))


def local(w, check):
    client, _ = w.holding()
    check('every image the program shows is there', client.has_all(w.size) is not None)
    again = w.kitty(w.box, '-s', 'work')
    took = again.has_all(w.size)
    check(f'and for a client that attaches, after {ms([took or 0])}', took is not None)
    check('keys show meanwhile', echoes(again, 'QWX')[0] < 1)


def strict(w, check):
    """A server that reads what a client sends and knows nothing of marks, until it sends one."""
    path = w.root / 'box/run/imkr/work.sock'
    path.parent.mkdir(mode=0o700)
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(str(path))
    listener.listen()
    client = Kitty(w.box, '-s', 'work')
    while True:
        conn = listener.accept()[0]
        conn.settimeout(10)
        tags = [message(conn)]
        if tags[0] and tags[0][0] == 3:
            break  # the client, and not something that only asks
    def send(tag, payload):
        conn.sendall(struct.pack('>BI', tag, len(payload)) + payload)
    for _ in range(20):
        send(1, b'\x1b_Ga=t,f=24,s=1,v=1,i=1,q=2;AAAA\x1b\\text')
        client.type('x')
        time.sleep(.02)
    conn.settimeout(1)
    while (msg := message(conn)) is not None:
        tags.append(msg)
    known = {tag for tag, _ in tags if tag}
    check('it gets only messages it knows', known and known <= {1, 2, 3, 4, 6, 7, 8}, known)
    send(1, b'last')
    send(7, struct.pack('>I', 77))
    answers = []
    while (msg := message(conn)) is not None:
        answers.append(msg)
    check('a mark is answered with its number, once', answers.count((9, struct.pack('>I', 77))) == 1
          and sum(tag == 9 for tag, _ in answers) == 1, answers)


def message(conn):
    """The next message on `conn`, None if none comes."""
    def exactly(n):
        data = b''
        while len(data) < n:
            more = conn.recv(n - len(data))
            if not more:
                raise OSError
            data += more
        return data
    try:
        tag, size = struct.unpack('>BI', exactly(5))
        return tag, exactly(size)
    except OSError:
        return None


def old_client(w, check):
    attached(w, check, quick=lambda took: took[0] < 100)


def old_server(w, check):
    w.holding()
    w.flag('slow')
    far = w.far_kitty()
    arrives(w, check, far, strict=False)


def kept(w, check):
    """An update while a program stands still in the middle of an image, then one without any."""
    w.start()
    clients = {'local': w.kitty(w.box, '-s', 'work'), 'far': w.far_kitty()}

    def update(what):
        for client in clients.values():
            client.images.clear()
        start = time.monotonic()
        done = w.imkr(w.box, '-s', 'work', 'update')
        check(f'the update {what} went through', done.returncode == 0, done.stdout + done.stderr)
        print(f'     update {what}: {time.monotonic() - start:.2f} s')
        for name, client in clients.items():
            check(f'after the one {what} the {name} client has every image', client.has_all(w.size) is not None,
                  f'{len(client.images)} images, {len(client.placed)} shown, {client.wrong}')
    clients['local'].type('P')
    while not (w.root / 'box/stopped').exists():
        time.sleep(.02)
    update('within an image')
    answered = any(f'answers {IMAGES}.' in screen(w) or time.sleep(.1) for _ in range(100))
    check('the program got every answer', answered, screen(w)[:60])
    check('no image data shows as text', not leftover(w), str(leftover(w))[:60])
    update('at rest')
    check('the program goes on', echoes(clients['far'], 'QWX')[0] < 3)


def leftover(w):
    return re.findall(r'[A-Za-z0-9+/=]{30,}', screen(w))[:2]


def screen(w):
    return w.imkr(w.box, '-s', 'work', 'read', 'work/1', '--lines', '9999').stdout


def updated(w, check, new, old):
    """`lap` runs the new imkr, a folder next to it the old one, and the box the old one at first."""
    w.start()
    (w.root / 'old/bin').mkdir(parents=True)
    shutil.copy(old, w.root / 'old/bin/imkr')
    clients = {'new': w.far_kitty(), 'old': w.far_kitty(program=w.root / 'old')}
    w.flag('slow')
    clients['new'].type('P')
    while not (w.root / 'box/stopped').exists():
        time.sleep(.02)
    time.sleep(1)
    there = w.root / 'box/bin'
    shutil.copy(new, there / 'imkr.new')
    (there / 'imkr.new').replace(there / 'imkr')
    start = time.monotonic()
    done = w.imkr(w.box, '-s', 'work', 'update')
    check('the update went through', done.returncode == 0, done.stdout + done.stderr)
    half = {name: len(c.whole_at) for name, c in clients.items()}
    check('in the middle of the images', all(n < IMAGES for n in half.values()), half)
    w.flag('slow', False)
    time.sleep(5)
    for name, client in clients.items():
        check(f'the {name} client is still there', client.proc.poll() is None, client.since(start)[-200:])
        # The program may be sending the next one right now.
        ends = any(client.loading is None or time.sleep(.01) for _ in range(1000))
        check('its terminal does not wait for the rest of an image', ends)
        print(f'     {name}: {len(client.placed)} images shown after the update, connections in all: {w.connections()}')
    check('the rest of an image does not show as text', not leftover(w), str(leftover(w))[:60])
    again = time.monotonic()
    clients['new'].type('S')
    # The program may still be at the images from before the update.
    for client in clients.values():
        assert client.shows('%' * 9, again, 40) is not None
    for name, client in clients.items():
        check(f'the {name} client gets what shows from now on', client.has_all(w.size) is not None,
              f'{len(client.images)} images, {len(client.placed)} shown')
        typed = time.monotonic()
        client.type({'new': 'Q', 'old': 'Z'}[name])
        check(f'and the {name} one its keys', client.shows({'new': 'Q', 'old': 'Z'}[name], typed) is not None)


NEW = (attached, left, broken, hanging, local, strict, kept)
WITH_OLD = (old_client, old_server, updated)


def run(case, options):
    new, old = options.binary.resolve(), options.old and options.old.resolve()
    lap, box = {'old_client': (old, new), 'old_server': (new, old), 'updated': (new, old)}.get(
        case.__name__, (new, new))
    lines, w = [], World(options, lap, box)

    def check(label, ok, detail=''):
        lines.append((bool(ok), f'{case.__name__}: {label}' + ('' if ok else f'  [{detail}]')))
    try:
        case(w, check, *((new, old) if case is updated else ()))
    except Exception:
        check('ran through', False, traceback.format_exc())
    finally:
        w.stop()
    return lines


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', type=Path, default=REPO / 'target/debug/imkr')
    parser.add_argument('--old', type=Path)
    parser.add_argument('--size', type=int, default=512)
    parser.add_argument('cases', nargs='*')
    options = parser.parse_args()
    cases = [c for c in NEW + WITH_OLD if not options.cases or c.__name__ in options.cases]
    if not options.old:
        for case in [c for c in cases if c in WITH_OLD]:
            cases.remove(case)
            print(f'not run: {case.__name__}, it needs --old')
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        lines = [line for result in pool.map(lambda c: run(c, options), cases) for line in result]
    for ok, text in lines:
        print(('ok   ' if ok else 'FAIL ') + text)
    sys.exit(not lines or not all(ok for ok, _ in lines))


if __name__ == '__main__':
    main()

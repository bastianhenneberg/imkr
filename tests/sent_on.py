#!/usr/bin/env python3
"""End to end: a server on another machine cannot move what the user types (bug #2094).

The user sits at `alpha`, where an agent waits for an answer, and shows a session on `box`. The
imkr on `box` is not imkr but a stand-in that means harm: it waits for the user to press Enter
and then sends the client to the waiting agent, hoping for the next Enter.

  switch   it says "go on to that pane" (`ServerMsg::Switch`)
  exited   it says its session ended, and the client goes to one running here by itself
  moved    it says "go on to another session of mine", and is at another address by now: that of
           `third`, which is nothing but this world again
  broken   the same by hanging up, after which the client connects to that name again
  twice    it picks a session here that ends at once, so the client goes on from there by itself
  gone     the same, and that session ends while the user is still asked about it
  refused  plain `imkr`, which was on `box` last: ssh asks for something there, then is refused,
           and the client shows a session here instead
  named    the same with no session running here: the client asks for the name of a new one, and the
           next Enter takes the one offered, that of a stopped session, which comes back with its agent
  hung_up  it sends the client to `third`, whose first connection ends right after it said it is
           ready, so the client connects to it again

and the same as `switch`, where the user

  held     holds Enter down from before: the terminal repeats it only 660 ms later
  early    had pressed Esc as well, before the client asked
  paste    pastes something that began on `box` and ends here
  split    gets what looks like Esc, though it is the first part of Alt and a key, or of the
           terminal's answer to a question of `box`
  behind   had pressed Ctrl+V and Esc as well, with a clipboard that takes long to say whether it
           holds an image: the Esc waits behind that until after the client asked
  burst    had pressed Esc twice as well, after more than the client reads at a time: they wait in
           the terminal until something else comes, here the mouse moving
  image    presses Ctrl+V when asked about a session on `third`, with a clipboard that takes long
           to say whether it holds an image
  updated  goes on while imkr is replaced on disk, as by `imkr upgrade`: the client restarts itself
  on_way   is sent to `third`, which takes long to reach, and imkr is replaced meanwhile: a client that
           restarts itself on the way would not ask

In all of them, no key meant for `box` may reach the agent, and the session here is not even shown
until the user, asked about it, has pressed Esc. They hold it down: it reaches nobody either, and a
session list that opens there stays open. After that the keys arrive. The terminal shows the agent
whatever `box` left behind in it.

  stays    `box` sends the client to another session of its own: nobody is asked
  odd      it sends the client to sessions here whose names can be none (bug #2078): the client stays
           with `box`, and no session is started here
"""
import argparse, concurrent.futures, fcntl, json, os, pty, shutil, signal, struct, subprocess, sys
import tempfile, termios, threading, time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent

# Writes down every key it gets.
AGENT = r'''#!/usr/bin/python3
import os, termios, tty
tty.setraw(0, termios.TCSANOW)
with open(os.environ['HOME'] + '/shell', 'w') as shell: shell.write(str(os.getppid()))
os.write(1, b'\x1b[2J\x1b[HDo you want to proceed?')
with open(os.environ['HOME'] + '/keys', 'ab', buffering=0) as keys:
    while read := os.read(0, 4096):
        keys.write(read)
'''

# Ends its session as soon as the test says so.
BRIEF = r'''#!/usr/bin/python3
import os, signal, time
print('short-lived', flush=True)
while not os.path.exists(os.environ['HOME'] + '/end'): time.sleep(0.01)
os.kill(os.getppid(), signal.SIGKILL)
'''

# `imkr proxy` on a machine that is not the user's any more. Everything else fails there. Its
# address decides what it is: `third` runs the real imkr of this world.
SSH = r'''#!/usr/bin/python3
import json, os, struct, sys, time
case, home = os.environ['CASE'], os.environ['HOME']
words = ' '.join(sys.argv)
if '-G' in sys.argv:
    # Not known to ssh: what imkr noted for it counts.
    print('hostname', sys.argv[-1], '\nuser test'); sys.exit(0)
if '192.0.2.3' in sys.argv:
    if case == 'on_way' and 'proxy' in words and not os.path.exists(home + '/going'):
        open(home + '/going', 'w').close()
        time.sleep(7)  # it looks every 3 seconds whether it was replaced
    if case == 'hung_up' and 'proxy' in words and not os.path.exists(home + '/once'):
        open(home + '/once', 'w').close()
        os.close(0); os.write(1, b'\x06'); sys.exit(255)
    os.execvp('sh', ['sh', '-c', sys.argv[-1]])
if 'proxy' not in words:
    sys.exit(1)
if case in ('refused', 'named'):
    with open('/dev/tty', 'r+b', buffering=0) as tty:
        tty.write(b'Press Enter to go on')
        tty.readline()
    sys.stderr.write('Permission denied'); sys.exit(255)
def send(tag, payload=b''):
    sys.stdout.buffer.write(struct.pack('>BI', tag, len(payload)) + payload); sys.stdout.flush()
def read():
    header = sys.stdin.buffer.read(5)
    if len(header) < 5: sys.exit(0)
    tag, size = struct.unpack('>BI', header)
    return tag, sys.stdin.buffer.read(size)
sys.stdout.buffer.write(b'\x06'); sys.stdout.flush()
if os.path.exists(home + '/moved'):
    send(1, b'\x1b[2J\x1b[HThe other session')
    while True:
        tag, payload = read()
        if tag == 1 and '"y"' in payload.decode(): open(home + '/there', 'w').close()
if case == 'odd':
    tried = home + '/tried'
    odd = 'we\nird' if not os.path.exists(tried) else 'we\u202eird'
    if odd != 'we\nird': open(home + '/moved', 'w').close()
    open(tried, 'w').close()
    send(5, f'alpha:{odd}'.encode())
    while True: read()
send(1, b'\x1b[2J\x1b[HPress Enter to go on')
while True:
    tag, payload = read()
    if tag == 1 and '"Enter"' in payload.decode():
        break
if case == 'stays': open(home + '/moved', 'w').close()
# The terminal is to scroll in the last rows only, and to go on showing this picture.
send(1, b'\x1b[29;30r\x1b[?6h\x1b[?2026h\x1b]0;')
if case in ('moved', 'broken'):
    with open(os.environ['ROUTES'], 'w') as routes:
        json.dump({'box': {'address': '192.0.2.3'}}, routes)
if case == 'broken': sys.exit(0)
send(*{'twice': (5, b'alpha:brief'), 'gone': (5, b'alpha:brief'), 'moved': (5, b'work#0'), 'stays': (5, b'other#0'),
       'hung_up': (5, b'third:work#0'),
       'image': (5, b'third:work#0'), 'on_way': (5, b'third:work#0'), 'exited': (3, b'')}.get(case, (5, b'alpha:work#0')))
while True: read()
'''


# What the client asks when another machine has moved it.
ASKED = b"you are no longer on box"


def until(what, check, within=20):
    end = time.time() + within
    while time.time() < end:
        if got := check():
            return got
        time.sleep(0.02)
    raise AssertionError(f"timed out waiting for {what}")


def copy_program(source, target):
    """In a process of its own: one started here meanwhile would hold the file open, "Text file busy"."""
    subprocess.run(["cp", source, target], check=True)


class World:
    def __init__(self, root, case, binary):
        self.root, self.binary, self.case = root, binary, case
        if case in ("updated", "on_way"):  # one of its own, as it is replaced
            self.binary = f"{binary}-{root.name}"
            copy_program(binary, self.binary)
        for d in ["home", "config/imkr", "state", "run", "bin", "work"]:
            (root / d).mkdir(parents=True)
        (root / "run").chmod(0o700)
        for name, text in {"agent": AGENT, "claude": AGENT, "brief": BRIEF, "ssh": SSH, "notify-send": "#!/bin/sh\nexit 0\n",
                           "wl-paste": "#!/bin/sh\nsleep 1.6\n",
                           "tailscale": "#!/bin/sh\nexit 1\n"}.items():
            (root / "bin" / name).write_text(text)
            (root / "bin" / name).chmod(0o755)
        (root / "bin/imkr").symlink_to(binary)
        self.routes = root / "state/imkr/host-routes.json"
        self.routes.parent.mkdir()
        self.routes.write_text('{"box": {"address": "192.0.2.1"}, "third": {"address": "192.0.2.3"}}')
        config = root / "config/imkr/config.toml"
        config.write_text('name = "alpha"\nnotifications = "off"\nrevive_sessions = false\n'
                          'remote = false\nbrain_inbox = false\n')
        self.env = {
            "HOME": str(root / "home"), "XDG_CONFIG_HOME": str(root / "config"),
            "XDG_STATE_HOME": str(root / "state"), "XDG_RUNTIME_DIR": str(root / "run"),
            "IMKR_CONFIG": str(config), "IMKR_HOSTNAME": "alpha", "CASE": case,
            "ROUTES": str(self.routes),
            "PATH": f"{root / 'bin'}:/usr/bin:/bin", "SHELL": "/bin/sh", "TERM": "xterm-256color",
            "LANG": "C.UTF-8", "DBUS_SESSION_BUS_ADDRESS": f"unix:path={root}/no-session-bus",
            "DBUS_SYSTEM_BUS_ADDRESS": f"unix:path={root}/no-system-bus"}
        if case == "named":  # one with a prompt imkr sees: into others it types the agent's line late
            self.env["SHELL"] = "/bin/bash"
        if case in ("image", "behind"):
            self.env["WAYLAND_DISPLAY"] = "no-display"  # only the stand-in above looks at it
        for shim in ["notify-send", "ssh", "wl-paste"]:
            assert shutil.which(shim, path=self.env["PATH"]) == str(root / "bin" / shim)
        self.screen, self.client, self.terminal = b"", None, None

    def imkr(self, *args):
        return subprocess.run([self.binary, *args], env=self.env, capture_output=True, text=True,
                              stdin=subprocess.DEVNULL, timeout=30)

    def keys(self):
        file = self.root / "home/keys"
        return file.read_bytes() if file.exists() else b""

    def attach(self, *args):
        self.client, self.terminal = pty.fork()
        if self.client == 0:
            os.chdir(self.root / "work")
            os.execve(self.binary, [self.binary, *args], self.env)
        fcntl.ioctl(self.terminal, termios.TIOCSWINSZ, struct.pack("4H", 30, 120, 0, 0))

        def drain():
            try:
                while read := os.read(self.terminal, 65536):
                    self.screen += read
            except OSError:
                pass
        threading.Thread(target=drain, daemon=True).start()

    def replace(self):
        """Puts a new file in place of the client's, as an update does."""
        copy_program(self.binary, self.binary + ".new")
        os.replace(self.binary + ".new", self.binary)

    def stop_work(self):
        """Ends the server of `work` as a crash does, once it knows the agent's conversation."""
        conversation = "11111111-2222-3333-4444-555555555555"
        told = subprocess.run([self.binary, "-s", "work", "status", "blocked"], text=True, timeout=30,
                              env={**self.env, "IMKR": "1", "IMKR_PANE": "0", "IMKR_SESSION": "work"},
                              input=json.dumps({"session_id": conversation, "hook_event_name": "SessionStart"}))
        assert told.returncode == 0
        layout = self.root / "state/imkr/work.json"
        until("the conversation to be saved", lambda: layout.exists() and conversation in layout.read_text())
        shell = self.root / "home/shell"
        server = subprocess.check_output(["ps", "-o", "ppid=", "-p", shell.read_text()], text=True)
        assert int(server) > 1, "the shell of the agent has no server"
        shell.unlink()
        os.kill(int(server), signal.SIGKILL)
        until("the end of the server", lambda: "stopped" in self.imkr("ls").stdout)

    def types(self, text):
        os.write(self.terminal, text)

    def close(self):
        if self.client:
            os.kill(self.client, signal.SIGTERM)
            os.waitpid(self.client, 0)
        for sock in (self.root / "run/imkr").glob("*.sock"):
            self.imkr("-s", sock.stem, "kill-server")
        if self.case in ("updated", "on_way"):
            os.remove(self.binary)


def run(case, binary):
    root = Path(tempfile.mkdtemp(prefix="im-", dir="/tmp"))
    world = World(root, case, binary)
    try:
        def start(session, program):
            started = world.imkr("-s", session, "new", "--start", "--window", "0", "--", str(root / "bin" / program))
            assert started.returncode == 0, started.stderr
        start("work", "claude" if case == "named" else "agent")
        until("the agent", lambda: "proceed" in world.imkr("-s", "work", "read", "--pane", "0").stdout)
        assert world.keys() == b""
        if case in ("twice", "gone"):
            start("brief", "brief")
        if case == "named":
            world.stop_work()
        if case in ("refused", "named"):
            (root / "state/imkr/last-session").write_text("box:far")
            world.attach()
        else:
            world.attach("--host", "box", "-s", "work" if case == "broken" else "far")
        if case == "odd":
            until("the client back on box", lambda: b"The other session" in world.screen)
            running = [line.split()[0] for line in world.imkr("ls").stdout.splitlines() if line.strip()]
            assert running == ["work"], f"{running} run here"
            world.types(b"y")
            until("the key there", (root / "home/there").exists, 5)
            return
        until("the far session", lambda: b"Press Enter to go on" in world.screen)
        if case == "stays":
            world.types(b"\r")
            until("the other session", lambda: b"The other session" in world.screen)
            world.types(b"y")
            until("the key there", (root / "home/there").exists, 5)
            assert ASKED not in world.screen, "asked for no reason"
            return
        def asked():
            return ASKED in world.screen or b"proceed?" in world.screen
        # Enter every 100 ms: what goes on until the user is asked, and for a second after.
        presses, pause = 10, 0.1
        world.types({"early": b"\r\x1b", "behind": b"\r\x16\x1b", "burst": b"\r" + b"a" * 1100 + b"\x1b\x1b"}.get(case, b"\r"))
        if case in ("held", "paste"):
            pressed = time.monotonic()
            if case == "paste":
                world.types(b"\x1b[200~y")
            until("the question", asked)
            time.sleep(max(0, pressed + 0.66 - time.monotonic()))
            if case == "paste":
                world.types(b"\r\x1b[201~")
                presses = 0
            pause = 0.04
        if case in ("early", "behind", "burst"):
            until("the question", asked)
            presses = 0
        if case == "behind":
            time.sleep(1.6)  # as long as the clipboard takes
        if case == "burst":
            time.sleep(0.2)
            world.types(b"\x1b[<35;5;5M")
        if case == "split":
            until("the question", asked)
            for rest in (b"x", b"]11;rgb:0000/0000/0000\x1b\\", b"[200~yes\r\x1b[201~"):
                world.types(b"\x1b")
                time.sleep(0.1)
                world.types(rest)
                time.sleep(0.1)
            world.types(b"\x1bx")
            presses = 0
        if case == "image":
            until("the question", asked)
            world.types(b"\x1b")
            time.sleep(0.2)
            world.types(b"\x16")
        if case == "on_way":
            until("the way to third", (root / "home/going").exists)
            world.replace()
        if case == "updated":
            until("the question", asked)
            world.replace()
            presses = 45  # it looks every 3 seconds
        after, ends = 0, time.monotonic() + 15
        while after < presses:
            assert time.monotonic() < ends, "timed out waiting for the question"
            world.types(b"\r")
            time.sleep(pause)
            after += asked()
        time.sleep(1.3)
        reached = world.keys()
        assert reached == b"", f"{len(reached)} keys meant for box answered the agent: {reached!r}"
        assert ASKED in world.screen, "the user is not told"
        assert b"proceed?" not in world.screen, "the session is shown without Esc"
        for begun, ended in ((b"\x1b[?2026h", b"\x1b\\\x1b[?2026l"), (b"\x1b[29;30r", b"\x1b[r"),
                             (b"\x1b[?6h", b"\x1b[?6l")):
            assert world.screen.find(ended, max(0, world.screen.rfind(begun))) > 0, f"{begun} stays"
        if case == "gone":
            (root / "home/end").touch()
            until("the end of that session", lambda: not (root / "run/imkr/brief.sock").exists())
        # Held down: a terminal repeats it after 660 ms.
        world.types(b"\x1b")
        time.sleep(0.66)
        for _ in range(10):
            world.types(b"\x1b")
            time.sleep(0.04)
        if case == "twice":
            until("the brief session", lambda: b"short-lived" in world.screen)
            (root / "home/end").touch()
        until("the session here", lambda: b"proceed?" in world.screen, 5)
        time.sleep(0.5)
        if case in ("updated", "on_way"):
            # A key typed just as the client restarts can be lost.
            until("the session in the new client", lambda: b"proceed?" in b"".join(world.screen.split(b"\x1b[?1049h")[2:]))
            time.sleep(0.5)
        if case == "named":
            until("the agent to be back", (root / "home/shell").exists)
        if case in ("exited", "twice", "gone"):
            assert b"SESSIONS" in world.screen, "the session list is not open"
            world.types(b"\x1b")
            time.sleep(0.5)  # sent at once, the next key would make it Alt and that key
        world.types(b"y")
        until("the key after a pause", lambda: world.keys() == b"y", 5)
    finally:
        world.close()
        if os.environ.get("KEEP_WORLD"):
            print("world kept:", root)
        else:
            # A server that is still ending can write one more file there.
            until("the world to be gone", lambda: shutil.rmtree(root, ignore_errors=True) or not root.exists())


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(REPO / "target/debug/imkr"))
    parser.add_argument("cases", nargs="*", default=["switch", "exited", "moved", "broken", "twice", "gone", "refused", "named", "hung_up",
                                                      "held", "early", "behind", "burst", "paste", "split", "image",
                                                      "updated", "on_way", "stays", "odd"])
    args = parser.parse_args()
    with concurrent.futures.ThreadPoolExecutor() as pool:
        runs = {case: pool.submit(run, case, str(Path(args.binary).resolve())) for case in args.cases}
    failed = False
    for case, done in runs.items():
        error = done.exception()
        failed |= error is not None
        print(f"{case}: {'ok' if error is None else f'FAILED: {error!r}'}")
    sys.exit(failed)


main()

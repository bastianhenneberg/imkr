"""End to end for keeping `imkr remote` running (bug #1789), in a test world with `remote = true`:

1. a server starts `imkr remote` by itself, in a session of its own;
2. killed, it comes back within RESTART_WITHIN seconds and really answers on its port;
3. `imkr remote --background` from a shell on a terminal returns at once, the remote it starts
   is in a session of its own and outlives the hangup of that terminal;
4. the remote writes `<state>/remote.log` itself, and a new start adds to it, nothing lost;
5. four starts at the same time: exactly one remote listens, the others say so, naming it;
6. the binary replaced on disk (a second build, another version): the running remote serves
   the new version within UPGRADE_WITHIN seconds, and a phone listening live over TLS sees its
   connection end and connects again.

Run: cargo build && python3 tests/remote_restart.py
The second build is made here from this worktree with version NEXT, in target/proof-next
(the first time takes a few minutes; then it is incremental).

Guard (AGENTS.md): notifications off, notify-send and ssh shims first on PATH, buses pointed
at sockets that do not exist, no DISPLAY/WAYLAND, own HOME/XDG/runtime, no IMKR_*. Every
process is found by the world's HOME in its environment: nothing outside the world is touched.
"""
import json, os, pty, re, select, shutil, signal, socket, ssl, subprocess, sys, tempfile, time, tomllib
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
BUILT = REPO / 'target/debug/imkr'
NEXT = '9.9.9'
NEXT_DIR = REPO / 'target/proof-next'
RESTART_WITHIN = 20
UPGRADE_WITHIN = 15
MACHINE = 'proofbox'

def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]

PORT = free_port()
TLS_PORT = free_port()

def build_next():
    """This worktree with version NEXT, built apart: the binary an upgrade brings."""
    src = NEXT_DIR / 'src'
    src.mkdir(parents=True, exist_ok=True)
    subprocess.run(['rsync', '-a', '--delete', '--exclude', '/target', '--exclude', '/android',
                    '--exclude', '/.git', '--exclude', '__pycache__', f'{REPO}/', f'{src}/'],
                   check=True)
    manifest = src / 'Cargo.toml'
    text = manifest.read_text()
    manifest.write_text(re.sub(r'(?m)^version = "[^"]*"', f'version = "{NEXT}"', text, count=1))
    subprocess.run(['cargo', 'build', '--offline', '--quiet', '--bin', 'imkr'], cwd=src, check=True,
                   env={**os.environ, 'CARGO_TARGET_DIR': str(NEXT_DIR / 'target')})
    built = NEXT_DIR / 'target/debug/imkr'
    said = subprocess.run([built, 'version'], capture_output=True, text=True).stdout
    assert NEXT in said, said
    return built

base_version = subprocess.run([BUILT, 'version'], capture_output=True, text=True).stdout.split()[-1]
next_binary = build_next()

folder = tempfile.mkdtemp(prefix='imkr-restart-')
root = Path(folder)
(root / 'bin').mkdir()
IMKR = root / 'bin' / 'imkr'

def install(binary):
    """Puts `binary` in place the way an upgrade does: a new file renamed over the old one."""
    staged = root / 'bin' / '.imkr.new'
    shutil.copy(binary, staged)
    staged.chmod(0o755)
    os.rename(staged, IMKR)

install(BUILT)
config = root / 'config.toml'
config.write_text(f'notifications = "off"\nname = "{MACHINE}"\nremote = true\n'
                  f'remote_listen = "127.0.0.1:{PORT}"\nbrain_inbox = false\n'
                  f'remote_tls_listen = "127.0.0.1:{TLS_PORT}"\n'
                  'revive_sessions = false\nrevive_at_boot = false\nhosts = []\n')
notify_log = root / 'notify.log'
ssh_log = root / 'ssh.log'
for shim, log in (('notify-send', 'PROOF_NOTIFY_LOG'), ('ssh', 'PROOF_SSH_LOG')):
    path = root / 'bin' / shim
    path.write_text(f'#!/bin/sh\necho "{shim} $*" >> "${log}"\nexit 1\n')
    path.chmod(0o755)
runtime = root / 'run'
runtime.mkdir(mode=0o700)
env = {k: v for k, v in os.environ.items()
       if not k.startswith(('IMKR', 'CODEX', 'CLAUDE', 'ANTHROPIC', 'DBUS_', 'TMUX'))
       and k not in ('DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY')}
env.update(HOME=folder, XDG_STATE_HOME=folder + '/state', XDG_CONFIG_HOME=folder + '/config',
           XDG_CACHE_HOME=folder + '/cache', XDG_RUNTIME_DIR=str(runtime),
           IMKR_CONFIG=str(config), IMKR_HOSTNAME=MACHINE, SHELL='/bin/sh', IMKR=str(IMKR),
           PROOF_NOTIFY_LOG=str(notify_log), PROOF_SSH_LOG=str(ssh_log),
           PATH=str(root / 'bin') + ':' + os.environ['PATH'],
           DBUS_SESSION_BUS_ADDRESS='unix:path=' + folder + '/no-session-bus',
           DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + folder + '/no-system-bus')
assert tomllib.loads(config.read_text())['notifications'] == 'off'
assert shutil.which('notify-send', path=env['PATH']) == str(root / 'bin' / 'notify-send')
assert shutil.which('ssh', path=env['PATH']) == str(root / 'bin' / 'ssh')
subprocess.run(['notify-send', 'self-check'], env=env)
assert notify_log.read_text() == 'notify-send self-check\n'
notify_log.unlink()
LOG = root / 'state' / 'imkr' / 'remote.log'

results = []
def check(label, ok, detail=''):
    results.append(bool(ok))
    print(('ok   ' if ok else 'FAIL ') + label + ('' if ok else f'\n     {detail}'))

def cli(*args, timeout=30):
    return subprocess.run([IMKR, *args], env=env, text=True, capture_output=True, timeout=timeout)

def answers():
    try:
        socket.create_connection(('127.0.0.1', PORT), timeout=0.3).close()
        return True
    except OSError:
        return False

def serves():
    """Whether the port answers HTTP, not only accepts."""
    try:
        with socket.create_connection(('127.0.0.1', PORT), timeout=2) as conn:
            conn.sendall(b'GET /manifest.json HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n')
            return conn.recv(64).startswith(b'HTTP/1.1 200')
    except OSError:
        return False

def runs_installed(pid):
    """Whether `pid` runs the very file installed now (same inode), not an older one."""
    try:
        return os.stat(f'/proc/{pid}/exe').st_ino == os.stat(IMKR).st_ino
    except (OSError, TypeError):
        return False

def remotes():
    """This world's `imkr remote --background` processes (by HOME in their environment)."""
    found = []
    for pid in filter(str.isdigit, os.listdir('/proc')):
        try:
            args = Path(f'/proc/{pid}/cmdline').read_bytes().split(b'\0')
            if args[1:3] != [b'remote', b'--background']:
                continue
            if f'HOME={folder}'.encode() in Path(f'/proc/{pid}/environ').read_bytes().split(b'\0'):
                found.append(int(pid))
        except OSError:
            pass
    return found

def listening():
    """The world's remote that holds the port, by the socket inode in its fds."""
    port = f':{PORT:04X} '
    inodes = {line.split()[9] for line in Path('/proc/net/tcp').read_text().splitlines()[1:]
              if port in line and line.split()[3] == '0A'}
    for pid in remotes():
        try:
            fds = os.listdir(f'/proc/{pid}/fd')
        except OSError:
            continue
        for fd in fds:
            try:
                if os.readlink(f'/proc/{pid}/fd/{fd}').removeprefix('socket:[').rstrip(']') in inodes:
                    return pid
            except OSError:
                pass
    return None

def wait_for(test, within):
    start = time.monotonic()
    while time.monotonic() - start < within:
        if value := test():
            return value, time.monotonic() - start
        time.sleep(0.1)
    return None, time.monotonic() - start

def stop_remotes():
    for pid in remotes():
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    wait_for(lambda: not remotes() and not answers(), 5)

def serving_lines():
    return LOG.read_text().count('serving on') if LOG.exists() else 0

try:
    # 1. A server starts it, in a session of its own.
    r = cli('-s', 'work', 'new', '--start', '--', 'sh', '-c', 'exec cat')
    assert r.returncode == 0, r.stderr
    first, took = wait_for(listening, 15)
    check(f'a server starts imkr remote ({took:.1f}s)', first, remotes())
    check('the remote is in a session of its own', first and os.getsid(first) == first,
          first and (os.getsid(first), first))
    check('the remote writes its log itself', wait_for(serving_lines, 5)[0] == 1,
          LOG.read_text() if LOG.exists() else 'no log')

    # 2. Killed, it comes back and answers.
    os.kill(first, signal.SIGKILL)
    back, took = wait_for(lambda: (pid := listening()) and pid != first and pid, RESTART_WITHIN)
    check(f'killed, it is back and listening within {RESTART_WITHIN}s ({took:.1f}s)', back,
          (remotes(), answers()))
    check('and it answers a request', serves())
    # 4. The new one adds to the log: the first one's lines are kept.
    check('the log keeps the earlier start and adds the new one', wait_for(
          lambda: serving_lines() >= 2, 5)[0], LOG.read_text() if LOG.exists() else 'no log')
    cli('-s', 'work', 'kill-server')
    stop_remotes()

    # 3. `--background` from a shell on a terminal: returns, detaches, outlives the hangup.
    lines_before = serving_lines()
    shell, terminal = pty.fork()
    if shell == 0:
        os.execve('/bin/sh', ['sh', '-c', '"$IMKR" remote --background; echo RC=$?; exec sleep 60'],
                  env)
    said, start = b'', time.monotonic()
    while b'RC=' not in said and time.monotonic() - start < 15:
        if select.select([terminal], [], [], 0.2)[0]:
            try:
                said += os.read(terminal, 4096)
            except OSError:
                break
    took = time.monotonic() - start
    check(f'--background returns at once ({took:.1f}s)', b'RC=0' in said and took < 5, said)
    started = listening()
    check('it says where it serves', f'127.0.0.1:{PORT}'.encode() in said, said)
    check('the remote it started is in a session of its own, not the shell\'s',
          started and os.getsid(started) == started and os.getsid(started) != os.getsid(shell),
          started and (os.getsid(started), os.getsid(shell)))
    # The terminal goes away: its session gets the hangup.
    os.close(terminal)
    try:
        os.killpg(os.getsid(shell), signal.SIGHUP)
    except ProcessLookupError:
        pass
    os.waitpid(shell, 0)
    time.sleep(1)
    check('it outlives the terminal and its shell', started and listening() == started,
          (started, remotes()))
    check('and writes the log, not the terminal', serving_lines() == lines_before + 1
          and b'serving on' not in said, (lines_before, serving_lines(), said))
    stop_remotes()

    # 5. Four starts at once: one listens, the others say so.
    starts = [subprocess.Popen([IMKR, 'remote', '--background'], env=env, text=True,
                               stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, start_new_session=True)
              for _ in range(4)]
    outs = []
    for start in starts:
        try:
            outs.append((start.wait(timeout=15), start.stdout.read()))
        except subprocess.TimeoutExpired:
            os.killpg(start.pid, signal.SIGKILL)
            outs.append((None, 'did not return'))
    time.sleep(1)
    check('four starts at once: all return', all(code == 0 for code, _ in outs), outs)
    print('     ' + ' | '.join(text.strip() for _, text in outs))
    check('exactly one remote is left, and it listens', len(remotes()) == 1 and listening(),
          (remotes(), listening()))
    check('one says it serves, the others that one already serves',
          sorted('already' in text for _, text in outs) == [False, True, True, True]
          and any('serves on' in text for _, text in outs), outs)
    holder = listening()
    check('all name the process that listens, the others with its version',
          all(f'process {holder})' in text for _, text in outs)
          and all(f'(imkr {base_version}, process {holder})' in text for _, text in outs
                  if 'already' in text), (holder, outs))

    # 6. An upgrade: the binary replaced on disk, the running remote becomes it. Started anew
    # in a session of its own, without waiting for it: this step does not hang on the others.
    stop_remotes()
    subprocess.Popen([IMKR, 'remote', '--background'], env=env, stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=open(root / 'upgrade.err', 'w'),
                     start_new_session=True)
    running, _ = wait_for(listening, 10)
    check('a remote runs before the upgrade', running and serves() and runs_installed(running),
          running)
    # A phone listens live over TLS (GET /api/events) while the binary is replaced.
    code = next(l.split('code: ', 1)[1].split()[0]
                for l in cli('remote', 'pair').stdout.splitlines() if 'Pairing code' in l)
    request = urllib.request.Request(f'http://127.0.0.1:{PORT}/api/pair', method='POST',
                                     data=json.dumps({'code': code, 'name': 'Pixel'}).encode(),
                                     headers={'Content-Type': 'application/json'})
    token = json.loads(urllib.request.urlopen(request, timeout=10).read())['token']
    pem = (root / 'state/imkr/remote-tls.pem').read_text()
    tls = ssl.create_default_context(cadata=pem.split('-----END CERTIFICATE-----')[0]
                                     + '-----END CERTIFICATE-----\n')
    tls.check_hostname = False

    def listen_live():
        conn = tls.wrap_socket(socket.create_connection(('127.0.0.1', TLS_PORT), timeout=5))
        conn.sendall(f'GET /api/events HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}'
                     '\r\n\r\n'.encode())
        head = b''
        while b'\r\n\r\n' not in head and (chunk := conn.recv(4096)):
            head += chunk
        return conn, head
    live, head = listen_live()
    check('the phone listens live', head.startswith(b'HTTP/1.1 200'), head[:200])
    install(next_binary)
    holder, took = wait_for(lambda: (pid := listening()) and runs_installed(pid) and serves()
                            and pid, UPGRADE_WITHIN)
    check(f'after the upgrade the listening remote runs the new binary within {UPGRADE_WITHIN}s '
          f'({took:.1f}s)', holder, (listening(), remotes()))
    check(f'the log names the version it serves, {NEXT} after {base_version}',
          wait_for(lambda: f'imkr {NEXT}' in LOG.read_text(), 3)[0]
          and f'imkr {base_version}' in LOG.read_text(), LOG.read_text()[-600:])
    check('still one remote', remotes() == [holder], (remotes(), running, holder))
    # The restart ends the phone's connection: it sees the end and connects again.
    live.settimeout(UPGRADE_WITHIN)
    ended = None
    try:
        while live.recv(4096):
            pass
        ended = 'closed'
    except (ssl.SSLError, ConnectionError) as e:
        ended = type(e).__name__
    except socket.timeout:
        ended = None
    live.close()
    check('the restart ended the phone\'s live connection', ended, 'still open')
    again, head = listen_live()
    check('and the phone listens live again, served by the new binary',
          head.startswith(b'HTTP/1.1 200') and runs_installed(listening()), head[:200])
    again.close()

    check('no notification left the world', not notify_log.exists(),
          notify_log.read_text() if notify_log.exists() else '')
finally:
    cli('-s', 'work', 'kill-server')
    stop_remotes()
    shutil.rmtree(folder, ignore_errors=True)

print(f'{sum(results)}/{len(results)} ok')
sys.exit(0 if all(results) else 1)

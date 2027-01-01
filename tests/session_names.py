#!/usr/bin/env python3
"""E2E: a new session never opens an old one only because it has
its name.

One test world. The session `work` runs with a window named `old`, then is
ended on purpose (it goes into the hive `last`).

  1. script: `imkr -s work new --start`      -> refused, names --new/--resume,
                                               nothing started (before: an
                                               empty `work`, the old one lost
                                               once it ended)
  2. script: `... --start --new`             -> starts empty, no window `old`;
                                               the old `work` is in the archive
                                               with an id
  3. `imkr revive ID` while `work` runs      -> the old one, as `work-2`,
                                               with its window `old`
  4. `... --start --new` while both run      -> `work-3`
  5. end `work`, `... --start --resume`      -> the `work` of step 2 comes back
  6. UI: Ctrl+B s n, a closed name           -> "Name in use", Enter starts it
                                               anew, the old one goes into the
                                               archive
  7. UI: Ctrl+B s n, a running name          -> starts `NAME-N`, the first
                                               number no session has (closed
                                               ones keep theirs), never goes
                                               to the running one

Usage: cargo build && python3 tests/session_names.py [--binary PATH]
Test shield (CLAUDE.md): own HOME/config/state/runtime, no IMKR_SOCKET,
notifications off, fake notify-send in front, no DBus/display.
"""
import argparse, json, os, pathlib, re, shutil, subprocess, sys, tempfile, time

parser = argparse.ArgumentParser()
parser.add_argument("--binary", type=pathlib.Path,
                    default=pathlib.Path(__file__).resolve().parent.parent / "target/debug/imkr")
args = parser.parse_args()
BIN = args.binary.resolve()
ROOT = pathlib.Path(tempfile.mkdtemp(prefix="imkr-names-", dir="/tmp"))
TMUX = ["tmux", "-L", f"imkr-names-{os.getpid()}"]


def world():
    w = ROOT / "w"
    for d in ["home/.cargo/bin", "home/config/imkr", "state", "run", "bin"]:
        (w / d).mkdir(parents=True, exist_ok=True)
    (w / "home/.cargo/bin/imkr").symlink_to(BIN)
    (w / "bin/imkr").symlink_to(BIN)
    (w / "bin/notify-send").write_text("#!/bin/sh\necho \"$@\" >> \"$HOME/notify.log\"\n")
    (w / "bin/notify-send").chmod(0o755)
    for n in ["ssh", "tailscale", "netbird", "ai-brain-harness", "ai-brain-cli", "curl", "xdg-open"]:
        (w / "bin" / n).write_text("#!/bin/sh\nexit 1\n")
        (w / "bin" / n).chmod(0o755)
    config = w / "home/config/imkr/config.toml"
    config.write_text('name = "box"\nnotifications = "off"\nhosts = []\n'
                      'revive_sessions = false\nremote = false\n')
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("IMKR", "CLAUDE", "CODEX", "SSH", "AI_BRAIN", "DBUS_", "TMUX"))
           and k not in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "HYPRLAND_INSTANCE_SIGNATURE")}
    env.update(HOME=str(w / "home"), XDG_CONFIG_HOME=str(w / "home/config"),
               XDG_STATE_HOME=str(w / "state"), XDG_RUNTIME_DIR=str(w / "run"),
               IMKR_CONFIG=str(config), IMKR_HOSTNAME="box",
               PATH=f"{w / 'bin'}:/usr/bin:/bin", SHELL="/bin/sh", TERM="xterm-256color",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={w}/no-session-bus",
               DBUS_SYSTEM_BUS_ADDRESS=f"unix:path={w}/no-system-bus")
    # The guard, before any imkr process starts.
    assert pathlib.Path(shutil.which("notify-send", path=env["PATH"])).resolve() == (w / "bin/notify-send").resolve()
    assert not any(k in env for k in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "IMKR_SOCKET"))
    assert env["XDG_STATE_HOME"].startswith(str(ROOT)) and env["XDG_RUNTIME_DIR"].startswith(str(ROOT))
    return env


ENV = world()


def imkr(*argv, timeout=30):
    return subprocess.run([str(BIN), *argv], env=ENV, capture_output=True, text=True,
                          timeout=timeout, stdin=subprocess.DEVNULL)


def tmux(*argv):
    return subprocess.run(TMUX + list(argv), env=ENV, capture_output=True, text=True, check=True)


def screen():
    return tmux("capture-pane", "-p", "-t", "user").stdout


def wait_for(what, check, within=15):
    end = time.time() + within
    while time.time() < end:
        if check():
            return True
        time.sleep(0.3)
    failed.append(f"timed out waiting for {what}")
    return False


def running():
    return sorted(p.stem for p in (pathlib.Path(ENV["XDG_RUNTIME_DIR"]) / "imkr").glob("*.sock"))


def windows(session):
    r = imkr("-s", session, "list", "--json")
    if r.returncode != 0:
        return None
    return sorted({p.get("workspace_name") or "" for p in json.loads(r.stdout)})


def archive():
    """name -> [ids] of the archive here. The id is known by its form (12 hex
    digits): what stands after it on the line, now the agents, may change."""
    out = {}
    for line in imkr("archive", "ls").stdout.splitlines():
        parts = line.split()
        ids = [p for p in parts if re.fullmatch("[0-9a-f]{12}", p)]
        if len(parts) >= 3:
            assert len(ids) == 1, f"no single id in {line!r}"
            out.setdefault(parts[1], []).append(ids[0])
    return out


def end(session):
    imkr("-s", session, "kill-server")
    wait_for(f"{session} to end", lambda: session not in running())
    time.sleep(0.5)


failed = []
try:
    # The old `work`, with a window `old`, ended on purpose.
    r = imkr("-s", "work", "new", "--start", "--window", "0")
    assert r.returncode == 0, r.stderr
    imkr("-s", "work", "rename", "--window", "1", "old")
    print("old work windows:", windows("work"))
    end("work")

    # 1. A script asking for `work` again is told how to choose.
    r = imkr("-s", "work", "new", "--start", "--window", "0")
    print("1:", r.returncode, r.stderr.strip())
    if r.returncode == 0 or "--new" not in r.stderr or "--resume" not in r.stderr:
        failed.append("1: a script got the old name without being asked to choose")
    if "work" in running():
        failed.append("1: refused, but a server started anyway")

    # 2. --new: empty, and the old one is in the archive by id.
    r = imkr("-s", "work", "new", "--start", "--new", "--window", "0")
    print("2:", r.returncode, r.stderr.strip(), "| windows:", windows("work"))
    if r.returncode != 0 or "old" in (windows("work") or ["old"]):
        failed.append("2: --new did not start an empty work")
    ids = archive().get("work", [])
    print("   archive:", archive())
    if len(ids) != 1:
        failed.append(f"2: the old work is not in the archive once: {ids}")
    imkr("-s", "work", "rename", "--window", "1", "second")

    # 3. The archived one comes back by id, beside the running `work`.
    if ids:
        r = imkr("revive", ids[0])
        print("3:", r.returncode, r.stdout.strip(), r.stderr.strip())
        wait_for("work-2", lambda: "work-2" in running())
        print("   work-2 windows:", windows("work-2"), "| work:", windows("work"))
        if "old" not in (windows("work-2") or []):
            failed.append("3: the archived work did not come back as work-2 with its window")
        if "second" not in (windows("work") or []):
            failed.append("3: the running work was touched")

    # 4. --new while work and work-2 run: work-3.
    r = imkr("-s", "work", "new", "--start", "--new", "--window", "0")
    print("4:", r.returncode, r.stderr.strip(), "| running:", running())
    if "work-3" not in running() or "work-3" not in r.stderr:
        failed.append("4: --new beside running ones did not start work-3 with a note")

    # 5. --resume brings back the work of step 2.
    end("work")
    r = imkr("-s", "work", "new", "--start", "--resume")
    print("5:", r.returncode, r.stderr.strip(), "| windows:", windows("work"))
    if r.returncode != 0 or "second" not in (windows("work") or []):
        failed.append("5: --resume did not bring the closed work back")
    for s in ("work", "work-2", "work-3"):
        end(s)

    # 6. + 7. The UI: a client in session `ui`.
    tmux("new-session", "-d", "-x", "140", "-y", "40", "-s", "user", f"{BIN} -s ui")
    wait_for("the client", lambda: "ui" in running())
    time.sleep(2)

    def new_session(name):
        tmux("send-keys", "-t", "user", "C-b")
        tmux("send-keys", "-t", "user", "s")
        time.sleep(0.4)
        tmux("send-keys", "-t", "user", "n")
        time.sleep(0.6)
        tmux("send-keys", "-t", "user", "-l", name)
        tmux("send-keys", "-t", "user", "Enter")

    before = len(archive().get("work", []))
    new_session("work")
    asked = wait_for("the question about the name", lambda: "Name in use" in screen())
    print("6: the question:")
    lines = screen().splitlines()
    top = next((i for i, l in enumerate(lines) if "Name in use" in l), 0)
    for line in lines[top:top + 9]:
        print("   " + line.strip()[:110])
    if asked:
        tmux("send-keys", "-t", "user", "Enter")
        # No templates: it asks for the directory next.
        time.sleep(0.8)
        tmux("send-keys", "-t", "user", "Enter")
        wait_for("the new work", lambda: "work" in running())
        print("   windows:", windows("work"), "| archive:", archive())
        if "second" in (windows("work") or ["second"]):
            failed.append("6: the UI opened the old work instead of a new one")
        if len(archive().get("work", [])) != before + 1:
            failed.append("6: the old work did not go into the archive")

    # 7. `work` runs now: the UI starts another instead of going there.
    # work-2 and work-3 ended above and keep their names: work-4.
    before = running()
    new_session("work")
    time.sleep(0.8)
    print("7: flash:", [l for l in screen().splitlines() if "runs already" in l])
    tmux("send-keys", "-t", "user", "Enter")
    wait_for("work-4 from the UI", lambda: "work-4" in running())
    print("   running:", before, "->", running(), "| work-4 windows:", windows("work-4"))
    if windows("work-4") != [""]:
        failed.append("7: work-4 is not a new, empty session")
finally:
    subprocess.run(TMUX + ["kill-server"], env=ENV, capture_output=True)
    # Only the test world's servers: their sockets are under ROOT.
    for name in running():
        subprocess.run([str(BIN), "-s", name, "kill-server"], env=ENV,
                       capture_output=True, timeout=10)
    # /tmp is memory here: a world left behind stays in RAM or swap.
    if os.environ.get("KEEP_WORLD"):
        print(f"world kept: {ROOT}")
    else:
        shutil.rmtree(ROOT, ignore_errors=True)

print("PASS" if not failed else "FAIL:\n  " + "\n  ".join(failed))
sys.exit(1 if failed else 0)

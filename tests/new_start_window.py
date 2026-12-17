#!/usr/bin/env python3
"""E2E: what `imkr new --start ... -- COMMAND` makes of the shell a new session starts with
(bug #1887).

One test world, a new session for each case:

  1. `new --start --window 0 -- cat`             -> one pane, pane 0, running `cat`: the
                                                    command took the empty shell's place
  2. `... --window 0 --dir D --name probe -- cat` -> the same, in D, the window named probe
  3. `new --start -- cat` (no --window)          -> pane 0 the shell, pane 1 `cat` beside it,
                                                    as `new` does in any session (the tests
                                                    and apple/testworld.py rely on it)

Usage: cargo build && python3 tests/new_start_window.py [--binary PATH]
Test shield (AGENTS.md): own HOME/config/state/runtime, no IMKR_* of the caller, notifications
off, fake notify-send in front, no DBus/display.
"""
import argparse, json, os, pathlib, shutil, subprocess, sys, tempfile, time

parser = argparse.ArgumentParser()
parser.add_argument("--binary", type=pathlib.Path,
                    default=pathlib.Path(__file__).resolve().parent.parent / "target/debug/imkr")
args = parser.parse_args()
BIN = args.binary.resolve()
ROOT = pathlib.Path(tempfile.mkdtemp(prefix="imkr-new-start-", dir="/tmp"))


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
                          timeout=timeout, stdin=subprocess.DEVNULL, cwd=str(ROOT))


def panes(session):
    """(pane, window, program, cwd, window name) of each pane."""
    r = imkr("-s", session, "list", "--json")
    assert r.returncode == 0, r.stderr
    return sorted((p["pane"], p["workspace"], p["program"], p["cwd"], p["workspace_name"])
                  for p in json.loads(r.stdout))


def settled(session, want, within=25):
    """The panes once `want(panes)` holds; typed into a shell without a line editor, the command
    starts only after `FIRST_LINE_FALLBACK` (10 s)."""
    end = time.time() + within
    while True:
        got = panes(session)
        if want(got) or time.time() > end:
            return got
        time.sleep(0.3)


def start(session, *options):
    r = imkr("-s", session, "new", "--start", *options, "--", "cat")
    assert r.returncode == 0, r.stderr
    return r.stdout.strip()


started = []
failed = []


def check(what, ok, detail):
    print(("ok  " if ok else "FAIL") + f" {what}: {detail}")
    if not ok:
        failed.append(what)


try:
    here = str(ROOT)
    elsewhere = ROOT / "elsewhere"
    elsewhere.mkdir()

    # 1. --window 0: the command takes the empty shell's place.
    started.append("zero")
    pane = start("zero", "--window", "0")
    got = settled("zero", lambda p: [x[2] for x in p] == ["cat"])
    check("--window 0: one pane, pane 0, cat", pane == "0" and got == [(0, 1, "cat", here, None)],
          f"printed {pane!r}, panes {got}")

    # 2. With --dir and --name, as in the bug's report.
    started.append("named")
    pane = start("named", "--window", "0", "--dir", str(elsewhere), "--name", "probe")
    got = settled("named", lambda p: [x[2] for x in p] == ["cat"])
    check("--window 0 --dir --name: one pane, in the dir, named",
          pane == "0" and got == [(0, 1, "cat", str(elsewhere), "probe")],
          f"printed {pane!r}, panes {got}")

    # 3. No --window: a pane beside the shell.
    started.append("beside")
    pane = start("beside")
    got = settled("beside", lambda p: len(p) == 2 and p[1][2] == "cat")
    check("no --window: the shell as pane 0, cat as pane 1",
          pane == "1" and got == [(0, 1, "sh", here, None), (1, 1, "cat", here, None)],
          f"printed {pane!r}, panes {got}")
finally:
    for name in started:
        imkr("-s", name, "kill-server")
    end = time.time() + 10
    while time.time() < end and any((pathlib.Path(ENV["XDG_RUNTIME_DIR"]) / "imkr").glob("*.sock")):
        time.sleep(0.2)
    shutil.rmtree(ROOT, ignore_errors=True)

if failed:
    sys.exit(f"{len(failed)} failed: {failed}")
print("all passed")

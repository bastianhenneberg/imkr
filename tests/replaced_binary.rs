//! A server that outlives its own binary, and panes that outlive their
//! directory:
//! after an install replaced `imkr`, `/proc/self/exe` of the running server
//! reads `… (deleted)`, and every new session it started failed with "No such
//! file or directory"; the popup for Ctrl+B s u took the focused pane's
//! directory, which had been removed, and failed with "pane directory … does
//! not exist".

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
    /// One world at a time: a test writes executables (`install`, a fake
    /// server) while another forks, and a child forked between `open` and
    /// `close` of such a file makes its `exec` fail with "Text file busy"
    /// (ETXTBSY) until that child has exec'd itself.
    _serial: std::sync::MutexGuard<'static, ()>,
}

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl World {
    fn new(name: &str) -> World {
        // A test that failed holding the lock poisons it; the next goes on.
        let serial = SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-{name}-{id}"));
        for dir in [&root, &run] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("notify-send");
        std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        let world = World {
            root,
            run,
            bin,
            _serial: serial,
        };
        world.install();
        world
    }

    fn imkr(&self) -> PathBuf {
        self.bin.join("imkr")
    }

    /// Puts the binary in place the way an install does: a new file, so
    /// running processes keep the old, now unlinked one.
    ///
    /// It is started once right away: macOS checks a binary file on its
    /// first start and kills the process (SIGKILL, nothing said) if the
    /// file is removed during that check — which the tests below do on
    /// purpose, to a binary that is already running.
    fn install(&self) {
        let _ = std::fs::remove_file(self.imkr());
        std::fs::copy(env!("CARGO_BIN_EXE_imkr"), self.imkr()).unwrap();
        let first = Command::new(self.imkr()).arg("version").output().unwrap();
        assert!(first.status.success(), "{}", said(&first));
    }

    /// `sh -c script` in this world, `$IMKR` naming its imkr.
    fn sh(&self, script: &str) -> Output {
        self.command("/bin/sh")
            .args(["-c", script])
            .output()
            .unwrap()
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("IMKR", self.imkr())
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("HOME", self.root.join("home"))
            .env("SHELL", "/bin/sh")
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("IMKR_CONFIG", self.root.join("config.toml"))
            .env("IMKR_HOSTNAME", "testhost")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        command
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for session in ["alpha", "beta", "gamma"] {
            let _ = self.sh(&format!("\"$IMKR\" -s {session} kill-server"));
        }
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

#[test]
fn a_server_whose_binary_was_replaced_still_starts_sessions() {
    let world = World::new("replaced");
    let started = world.sh("\"$IMKR\" -s alpha new --start");
    assert!(started.status.success(), "{}", said(&started));
    world.install();
    // Starting another session is the server's own doing here, as it is
    // for a session from a template.
    let moved = world.sh("\"$IMKR\" -s alpha move-window --window 1 beta");
    assert!(moved.status.success(), "{}", said(&moved));
    let listed = said(&world.sh("\"$IMKR\" ls"));
    assert!(listed.contains("beta"), "beta does not run: {listed}");
}

/// `imkr update` said "updated" with exit 0 to a server that had stayed what
/// it was, and said so only on its screen and in its log.
#[test]
fn an_update_that_failed_is_not_called_one() {
    let world = World::new("no-update");
    let started = world.sh("\"$IMKR\" -s alpha new --start");
    assert!(started.status.success(), "{}", said(&started));
    // Where the server writes what it hands over.
    let handover = world.run.join("imkr/alpha.upgrade.json");
    std::fs::create_dir(&handover).unwrap();
    let failed = world.sh("\"$IMKR\" update");
    let text = said(&failed);
    assert!(
        !failed.status.success(),
        "it claims to have updated: {text}"
    );
    assert!(
        text.contains("update failed: Is a directory") && !text.contains("updated to"),
        "{text}"
    );
    std::fs::remove_dir(&handover).unwrap();
    let updated = world.sh("\"$IMKR\" update");
    let text = said(&updated);
    assert!(updated.status.success(), "{text}");
    assert!(text.contains("alpha: updated to"), "{text}");
}

#[test]
fn a_popup_opens_when_the_focused_pane_directory_is_gone() {
    let world = World::new("gone-dir");
    let dir: &Path = &world.root.join("project");
    std::fs::create_dir_all(dir).unwrap();
    // The server, and with it the first pane's shell, starts in `dir`.
    let started = world.sh(&format!(
        "cd '{}' && \"$IMKR\" -s alpha new --start",
        dir.display()
    ));
    assert!(started.status.success(), "{}", said(&started));
    // The directory goes while the shell stands in it; the popup is asked
    // for from there too, so it has no directory of its own to give.
    let popup = world.sh(&format!(
        "cd '{0}' && rmdir '{0}' && \"$IMKR\" -s alpha popup --name usage -- sleep 30",
        dir.display()
    ));
    assert!(popup.status.success(), "{}", said(&popup));
}

/// `hive start` with `layout` on stdin; `meanwhile` runs once the command
/// runs and before it has read the layout, e.g. to take its binary away.
///
/// Runs means that it reads: one whose file goes while macOS still starts it
/// is killed, now and then also when that is not the file's first start.
fn hive_start(world: &World, layout: &str, meanwhile: impl FnOnce()) -> Output {
    use std::io::Write;
    let mut child = world
        .command(world.imkr())
        .args(["hive", "start"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // More than a pipe holds, so this ends only once it is read.
    stdin.write_all(&vec![b' '; 256 << 10]).unwrap();
    meanwhile();
    stdin.write_all(layout.as_bytes()).unwrap();
    drop(stdin);
    child.wait_with_output().unwrap()
}

const GAMMA: &str = r#"{"gamma": {"saved_at": 0, "layout": {"version": 1, "active": 1,
    "workspaces": {"1": {"layout": {"root": {"Leaf": 0}}, "floats": [], "focus": 0,
    "last_tiled": 0, "name": "x", "zoomed": null}}, "panes": {"0": {"cwd": "~/proj"}}}}}"#;

/// A server that was started but has not answered in time may still come
/// up: its layout stays, and it is not called "did not start".
#[test]
fn a_session_whose_server_is_slow_keeps_its_layout() {
    let world = World::new("slow");
    let output = hive_start(&world, GAMMA, || {
        // What starts now is a server that never opens its socket.
        std::fs::remove_file(world.imkr()).unwrap();
        std::fs::write(world.imkr(), "#!/bin/sh\nsleep 3\n").unwrap();
        std::fs::set_permissions(world.imkr(), std::fs::Permissions::from_mode(0o755)).unwrap();
    });
    let text = said(&output);
    world.install();
    assert!(
        !output.status.success(),
        "it claims to have started: {text}"
    );
    assert!(
        text.contains("session gamma has not answered yet") && !text.contains("did not start"),
        "{:?}: {text}",
        output.status
    );
    assert!(
        world.root.join("state/imkr/gamma.json").exists(),
        "the layout of a server that may still come is gone"
    );
}

/// Every failure to start a session names it, also one before any server.
#[test]
fn a_session_that_cannot_be_written_is_named() {
    let world = World::new("unwritable");
    let state = world.root.join("state/imkr");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("gamma.json"), "").unwrap();
    std::fs::set_permissions(
        state.join("gamma.json"),
        std::fs::Permissions::from_mode(0o400),
    )
    .unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o500)).unwrap();
    // Writable again however the test ends, or the world cannot be removed.
    struct Writable<'a>(&'a Path);
    impl Drop for Writable<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o700));
        }
    }
    let _writable = Writable(&state);
    let output = hive_start(&world, GAMMA, || {});
    let text = said(&output);
    assert!(
        !output.status.success(),
        "it claims to have started: {text}"
    );
    assert!(
        text.contains("session gamma"),
        "the session is not named: {text}"
    );
}

/// When a session cannot start, that is said — in the error, and in the
/// session's log — and no layout stays behind to list it as "stopped", as
/// if it had run (the sessions of 02.12. stood there with an empty log).
#[test]
fn a_session_that_cannot_start_says_why_and_leaves_no_stopped_session() {
    let world = World::new("no-start");
    // `hive start`, as a hive or a template on another machine starts a
    // session: the layout comes on stdin, so the binary can go before the
    // server is started from it, and nothing can start it any more.
    let output = hive_start(&world, GAMMA, || {
        std::fs::remove_file(world.imkr()).unwrap();
    });
    let text = said(&output);
    world.install();
    assert!(
        !output.status.success(),
        "it claims to have started: {text}"
    );
    assert!(
        text.contains("gamma did not start") && text.contains("No such file"),
        "not said why ({:?}): {text}",
        output.status
    );
    let log = std::fs::read_to_string(world.run.join("imkr/gamma.log")).unwrap_or_default();
    assert!(log.contains("No such file"), "the log is silent: {log:?}");
    let listed = said(&world.sh("\"$IMKR\" ls"));
    assert!(
        !listed.contains("gamma"),
        "listed as if it had run: {listed}"
    );
}

/// A pane that cannot start when a session comes back is said on the
/// screen, not only in the server's log, where nobody looks.
#[test]
fn a_pane_that_cannot_start_is_said_on_screen() {
    if Command::new("tmux").arg("-V").output().is_err() {
        eprintln!("no tmux, skipped");
        return;
    }
    let world = World::new("no-pane");
    let state = world.root.join("state/imkr");
    std::fs::create_dir_all(&state).unwrap();
    let home = world.root.join("home");
    let layout = format!(
        r#"{{"version": 1, "active": 2, "workspaces": {{
        "1": {{"layout": {{"root": {{"Leaf": 0}}}}, "floats": [], "focus": 0, "last_tiled": 0,
        "name": "gone", "zoomed": null}},
        "2": {{"layout": {{"root": {{"Leaf": 1}}}}, "floats": [], "focus": 1, "last_tiled": 1,
        "name": "here", "zoomed": null}}}},
        "panes": {{"0": {{"cwd": "/nonexistent-imkr-dir"}}, "1": {{"cwd": "{}"}}}}}}"#,
        home.display()
    );
    std::fs::write(state.join("gamma.json"), layout).unwrap();
    let tmux = format!("imkr-no-pane-{}", std::process::id());
    let started = world
        .command("tmux")
        .args(["-L", &tmux, "new-session", "-d", "-x", "200", "-y", "40"])
        .arg(format!("{} -s gamma", world.imkr().display()))
        .output()
        .unwrap();
    assert!(started.status.success(), "{}", said(&started));
    let mut screen = String::new();
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        screen = said(
            &world
                .command("tmux")
                .args(["-L", &tmux, "capture-pane", "-p"])
                .output()
                .unwrap(),
        );
        if screen.contains("did not start") {
            break;
        }
    }
    let _ = world
        .command("tmux")
        .args(["-L", &tmux, "kill-server"])
        .output();
    assert!(
        screen.contains("pane 0 did not start"),
        "not said on screen:\n{screen}"
    );
}

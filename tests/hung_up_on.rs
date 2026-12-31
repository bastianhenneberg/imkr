//! A terminal that comes to a session while `imkr update` replaces its
//! server is hung up on without a word, by a server that is there again at
//! once: it comes again instead of ending with "lost connection to server"
//! (#2054). The real client in a pty, a socket of this test as the server.
//!
//! The world is the test's own: HOME, state, config, runtime directory and
//! socket; no D-Bus, a fake `notify-send`. No server is started.

#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

/// How often the server hangs up before it answers.
const HANGS_UP: usize = 3;

/// The tags of `ClientMsg::Attach`, `ServerMsg::Output` and
/// `ServerMsg::Detached`.
const ATTACH: u8 = 3;
const OUTPUT: u8 = 1;
const DETACHED: u8 = 2;

/// This test's own folder, gone with it. In /tmp: socket paths are short.
struct World(PathBuf);

impl World {
    fn new() -> Self {
        let root = PathBuf::from(format!("/tmp/imkr-hung-up-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["home", "bin", "run"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::set_permissions(root.join("run"), PermissionsExt::from_mode(0o700)).unwrap();
        std::fs::write(root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        let fake = root.join("bin/notify-send");
        std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&fake, PermissionsExt::from_mode(0o755)).unwrap();
        let world = Self(root);
        let found = Command::new("/bin/sh")
            .args(["-c", "command -v notify-send"])
            .env("PATH", world.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&found.stdout).trim(),
            fake.display().to_string(),
            "the fake does not come first"
        );
        world
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.0.join("bin").display())
    }

    fn socket(&self) -> PathBuf {
        self.0.join("imkr.sock")
    }

    fn attach(&self) -> CommandBuilder {
        let mut imkr = CommandBuilder::new(env!("CARGO_BIN_EXE_imkr"));
        imkr.arg("attach");
        imkr.env_clear();
        for (name, value) in [
            ("PATH", self.path()),
            ("SHELL", "/bin/sh".into()),
            ("TERM", "xterm-256color".into()),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent".into()),
            ("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent".into()),
        ] {
            imkr.env(name, value);
        }
        for (name, place) in [
            ("HOME", "home"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_RUNTIME_DIR", "run"),
            ("IMKR_CONFIG", "config.toml"),
            ("IMKR_SOCKET", "imkr.sock"),
        ] {
            imkr.env(name, self.0.join(place));
        }
        imkr.cwd(self.0.join("home"));
        imkr
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn frame(tag: u8, payload: &[u8]) -> Vec<u8> {
    let len = u32::try_from(payload.len()).unwrap().to_be_bytes();
    [&[tag], &len[..], payload].concat()
}

/// Hangs up on the first, then shows the next that attaches a picture and
/// detaches it.
fn serve(socket: &Path) {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for _ in 0..HANGS_UP {
            drop(listener.accept().unwrap());
        }
        loop {
            let (mut client, _) = listener.accept().unwrap();
            if attaches(&mut client) {
                client.write_all(&frame(OUTPUT, b"the picture")).unwrap();
                client.write_all(&frame(DETACHED, b"")).unwrap();
                let _ = client.read_to_end(&mut Vec::new());
            }
        }
    });
}

fn attaches(client: &mut UnixStream) -> bool {
    let mut tag = [0];
    client.read_exact(&mut tag).is_ok() && tag == [ATTACH]
}

#[test]
fn a_terminal_hung_up_on_without_a_word_comes_again() {
    let world = World::new();
    serve(&world.socket());
    let pty = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut client = pty.slave.spawn_command(world.attach()).unwrap();
    drop(pty.slave);
    let mut screen = pty.master.try_clone_reader().unwrap();
    let (tell, shown) = mpsc::channel();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        // On Linux the end of a pty is an error; what came before it counts.
        let _ = screen.read_to_end(&mut all);
        let _ = tell.send(String::from_utf8_lossy(&all).into_owned());
    });
    let shown = shown.recv_timeout(Duration::from_secs(30));
    let _ = client.kill();
    let ended = client.wait().unwrap();
    let shown = shown.expect("the client did not end");
    assert!(shown.contains("the picture"), "{shown:?}");
    assert!(ended.success(), "{ended:?}: {shown:?}");
}

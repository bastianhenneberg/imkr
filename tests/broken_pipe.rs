//! A command that prints ends without a word, killed by SIGPIPE, once
//! whoever reads its output has gone; a pipe to a program it started that
//! closes early is no more than a failed write. Release 0.21.199 failed in
//! CI because `imkr msg` died of the latter: the ssh it gave the message to
//! had already ended. Here in a world of its own: no D-Bus, no
//! notifications, an own HOME, state and runtime directory.

#![cfg(unix)]

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

struct World {
    root: PathBuf,
    run: PathBuf,
    bin: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let id = std::process::id();
        let root = std::env::temp_dir().join(format!("imkr-pipe-{name}-{id}"));
        // Socket paths are short: no deep temp directory for the runtime.
        let run = PathBuf::from(format!("/tmp/imkr-pipe-{name}-{id}"));
        for dir in [&root, &run] {
            let _ = std::fs::remove_dir_all(dir);
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let world = World { root, run, bin };
        // A machine out of reach: ssh gives up before it reads a byte of
        // the message, as ssh does when it cannot connect.
        let ssh = world.bin.join("ssh");
        std::fs::write(
            &ssh,
            "#!/bin/sh\nexec 0<&-\necho 'ssh: no such host' >&2\nexit 255\n",
        )
        .unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let notify = world.bin.join("notify-send");
        std::fs::write(&notify, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&notify, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(world.root.join("config.toml"), "notifications = \"off\"\n").unwrap();
        let fake = Command::new("/bin/sh")
            .args(["-c", "command -v notify-send"])
            .env("PATH", world.path())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&fake.stdout).trim(),
            notify.display().to_string(),
            "the fake notify-send does not come first"
        );
        world
    }

    fn path(&self) -> String {
        format!("{}:/usr/bin:/bin", self.bin.display())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_imkr"));
        cmd.args(args)
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.root.join("home"))
            .env("SHELL", "/bin/sh")
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("xdg-config"))
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("IMKR_CONFIG", self.root.join("config.toml"))
            .env("IMKR_HOSTNAME", "testhost")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
            .stdin(Stdio::null());
        cmd
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// More than a pipe holds (64 KiB): writing it must wait for ssh, which
/// closes the pipe instead of reading. However fast or slow either side
/// is, the write fails; before, that failure killed `imkr msg`, silently.
#[test]
fn a_message_ssh_does_not_read_is_queued() {
    let world = World::new("msg");
    let text = "hello ".repeat(50_000);
    let mut child = world
        .command(&["msg", "--stdin", "away:kid/0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let sent = child.wait_with_output().unwrap();
    assert!(sent.status.success(), "{} {}", sent.status, said(&sent));
    assert!(said(&sent).contains("queued"), "{}", said(&sent));
    let kept = world.command(&["outbox"]).output().unwrap();
    assert!(kept.status.success(), "{} {}", kept.status, said(&kept));
    assert!(said(&kept).contains("away"), "{}", said(&kept));
}

/// `imkr help | head`, with head long gone: the end other tools have, no
/// panic and no message.
#[test]
fn a_command_whose_output_nobody_reads_ends_quietly() {
    let world = World::new("out");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = world
        .command(&["help"])
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGPIPE),
        "{} {}",
        output.status,
        said(&output)
    );
    assert!(output.stderr.is_empty(), "{}", said(&output));
}

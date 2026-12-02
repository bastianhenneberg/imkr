//! A server that outlives its own binary, and panes that outlive their
//! directory (02.12.2026, from desktop on codingmachine's keeper session):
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
}

impl World {
    fn new(name: &str) -> World {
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
        let world = World { root, run, bin };
        world.install();
        world
    }

    fn imkr(&self) -> PathBuf {
        self.bin.join("imkr")
    }

    /// Puts the binary in place the way an install does: a new file, so
    /// running processes keep the old, now unlinked one.
    fn install(&self) {
        let _ = std::fs::remove_file(self.imkr());
        std::fs::copy(env!("CARGO_BIN_EXE_imkr"), self.imkr()).unwrap();
    }

    /// `sh -c script` in this world, `$IMKR` naming its imkr.
    fn sh(&self, script: &str) -> Output {
        Command::new("/bin/sh")
            .args(["-c", script])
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
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for session in ["alpha", "beta"] {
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

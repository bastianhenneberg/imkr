use std::collections::{BTreeMap, HashMap};
use std::os::fd::{IntoRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::layout::{Axis, MIN_PANE_SIZE, PaneId};
use crate::pane::{Pane, Spawn};
use crate::persist;
use crate::protocol::{self, ClientMsg, RenameTarget, Reply, ServerMsg};
use crate::sidebar;
use crate::upgrade;
use crate::workspace::Workspace;

use super::{Action, App, AppEvent, GitState, Mode, PromptFor, pane_inner};

/// Shows a file's changes against the last commit, or all of it when git
/// does not track it yet, in a pager.
const DIFF_SCRIPT: &str = "if git ls-files --error-unmatch -- \"$1\" >/dev/null 2>&1; \
then git diff --color=always HEAD -- \"$1\"; \
else git diff --color=always --no-index -- /dev/null \"$1\"; fi | less -R";

/// Reads the repository containing `cwd` with `program` (`git`), `None`
/// outside one.
fn git_state(program: &std::path::Path, cwd: &std::path::Path) -> Option<GitState> {
    let git = |args: &[&str]| {
        std::process::Command::new(program)
            .arg("-C")
            .arg(cwd)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let root = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?.trim());
    let status = git(&["status", "--porcelain"])?;
    Some(GitState {
        cwd: cwd.to_owned(),
        root,
        changes: sidebar::parse_changes(&status),
    })
}

impl App {
    /// `imkr · 2 api · claude`: the workspace, then the focused pane.
    pub(super) fn window_title_text(&self) -> String {
        let ws = match &self.ws.name {
            Some(name) => format!("{} {name}", self.workspace),
            None => self.workspace.to_string(),
        };
        let pane = self
            .panes
            .get(&self.ws.focus)
            .and_then(|p| p.name.clone().or_else(|| p.program()))
            .unwrap_or_default();
        if self.keeper {
            // Which terminal window is the one to talk to.
            return format!(
                "imkr {} {} · {ws} · {pane}",
                crate::keeper::MARK,
                protocol::session_name()
            );
        }
        format!("imkr · {ws} · {pane}")
    }

    /// Moves window `n` with its running panes to session `to`, started
    /// if needed. The processes go on there, untouched: their ptys are
    /// passed over the session's socket.
    pub(super) fn move_window(&mut self, n: u8, to: &str) -> Reply {
        if !self.workspace_exists(n) {
            return Err(format!("no window {n}"));
        }
        if !protocol::valid_session_name(to) {
            return Err(format!(
                "{to:?} is no session name: letters, digits, - and _ only"
            ));
        }
        if to == protocol::session_name() {
            return Err(format!("window {n} is in session {to} already"));
        }
        let socket = protocol::session_socket(to).map_err(|e| format!("{e:#}"))?;
        let (stream, fresh) = match UnixStream::connect(&socket) {
            Ok(stream) => (stream, false),
            Err(_) => (
                crate::client::start_server(&socket, Some(to)).map_err(|e| format!("{e:#}"))?,
                true,
            ),
        };
        let ws = if n == self.workspace {
            self.ws.clone()
        } else {
            self.hidden[&n].clone()
        };
        let ids = ws.panes();

        // Nothing may be read from the ptys here anymore: what comes next
        // is the other session's to read.
        for id in &ids {
            if let Some(pane) = self.panes.get_mut(id) {
                pane.stop_reading();
            }
        }
        let mut panes = BTreeMap::new();
        let mut fds = Vec::new();
        for id in &ids {
            let handed = self.panes.get_mut(id).and_then(|pane| {
                let mut handed = pane.handover()?;
                // It goes in one message, which has a limit.
                if let Some(cut) = &mut handed.cut {
                    cut.shorten(upgrade::MOST_CUT);
                }
                fds.push(handed.fd);
                handed.fd = (fds.len() - 1) as RawFd;
                Some(upgrade::MovedPane {
                    pane: handed,
                    name: pane.name.clone(),
                    session: pane.session.clone(),
                    notes: pane.notes.clone(),
                })
            });
            if let Some(handed) = handed {
                panes.insert(*id, handed);
            } else {
                self.read_on(&ids);
                return Err(format!("pane {id} cannot be moved"));
            }
        }
        let window = upgrade::MovedWindow {
            number: n,
            workspace: ws,
            panes,
            fresh,
        };
        let sent = (|| -> Result<serde_json::Value> {
            let mut stream = stream;
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            ClientMsg::Move(serde_json::to_vec(&window)?).write_to(&mut stream)?;
            crate::fdpass::send(&stream, &fds)?;
            loop {
                match ServerMsg::read_from(&mut stream)? {
                    Some(ServerMsg::Reply(Ok(value))) => return Ok(value),
                    Some(ServerMsg::Reply(Err(message))) => anyhow::bail!(message),
                    Some(_) => {}
                    None => anyhow::bail!("session {to} closed the connection"),
                }
            }
        })();
        let reply = match sent {
            Ok(reply) => reply,
            Err(e) => {
                self.read_on(&ids);
                return Err(format!("not moved: {e:#}"));
            }
        };

        // The panes live on there. Here they only go away.
        let new_ids: HashMap<PaneId, PaneId> =
            serde_json::from_value(reply["panes"].clone()).unwrap_or_default();
        for id in &ids {
            if let Some(pane) = self.panes.get_mut(id) {
                pane.release();
                // It went along with the pane.
                pane.handed.clear();
            }
            self.mail_of_closed(*id, &format!("its window moved to session {to}"));
            if let Some(&there) = new_ids.get(id) {
                self.moved.insert(*id, (socket.clone(), there));
            }
            self.close(*id);
        }
        let there = reply["window"].as_u64().unwrap_or(0);
        self.flash = Some(format!("window {n} is now window {there} of session {to}"));
        Ok(serde_json::json!({ "window": n, "to": to, "as": there, "panes": new_ids }))
    }

    /// Reads the ptys of `ids` again, after a move that did not happen.
    fn read_on(&mut self, ids: &[PaneId]) {
        for id in ids {
            if let Some(pane) = self.panes.get_mut(id)
                && let Err(e) = pane.read_on()
            {
                eprintln!("pane {id} cannot be read anymore: {e:#}");
            }
        }
    }

    /// Takes in a window another session moved here, keeping its number
    /// and its panes' ids where they are free.
    pub(super) fn move_in(&mut self, window: upgrade::MovedWindow, fds: Vec<OwnedFd>) -> Reply {
        let keep = (1..=9).contains(&window.number) && !self.workspace_exists(window.number);
        let Some(n) = keep
            .then_some(window.number)
            .or_else(|| self.free_workspace())
        else {
            return Err(format!(
                "session {} has all 9 windows in use",
                protocol::session_name()
            ));
        };
        if fds.len() != window.panes.len() {
            return Err("the panes' terminals did not all arrive".into());
        }
        let mut new_ids: HashMap<PaneId, PaneId> = HashMap::new();
        for &old in window.panes.keys() {
            let taken = |id: PaneId, new_ids: &HashMap<PaneId, PaneId>| {
                self.panes.contains_key(&id) || new_ids.values().any(|&v| v == id)
            };
            let mut new = old;
            if taken(new, &new_ids) {
                new = self.next_id;
                while taken(new, &new_ids) {
                    new += 1;
                }
            }
            new_ids.insert(old, new);
        }
        self.next_id = self
            .next_id
            .max(new_ids.values().max().map_or(0, |id| id + 1));

        let first_shell = self
            .first_shell
            .filter(|_| window.fresh && self.panes.len() == 1);
        let mut fds: Vec<Option<OwnedFd>> = fds.into_iter().map(Some).collect();
        let mut ws = window.workspace;
        ws.renumber(&|id| new_ids.get(&id).copied().unwrap_or(id));
        for (old, mut moved) in window.panes {
            let new = new_ids[&old];
            let fd = usize::try_from(moved.pane.fd)
                .ok()
                .and_then(|i| fds.get_mut(i)?.take());
            let Some(fd) = fd else {
                ws.remove(new);
                continue;
            };
            moved.pane.fd = fd.into_raw_fd();
            match Pane::take_over(new, &moved.pane, self.events.clone()) {
                Ok(mut pane) => {
                    pane.name = moved.name;
                    pane.keep_session(moved.session, &moved.pane);
                    pane.notes = moved.notes;
                    self.panes.insert(new, pane);
                    self.number_moved_mail(new);
                }
                Err(e) => {
                    eprintln!("could not take over pane {old}: {e:#}");
                    ws.remove(new);
                }
            }
        }
        if ws.is_empty() {
            return Err("no pane could be taken over".into());
        }
        self.hidden.insert(n, ws);
        // Started for this window: its own first shell makes way.
        if let Some(id) = first_shell {
            self.close(id);
        }
        self.first_shell = None;
        Ok(serde_json::json!({ "window": n, "panes": new_ids }))
    }

    pub(super) fn perform(&mut self, action: Action) {
        match action {
            Action::ClosePane(id) => self.close(id),
            Action::CloseWorkspace(n) => self.close_workspace(n),
            Action::KillServer => self.quit = true,
            Action::EndSession => {
                if let Some(name) = self.confirm_target.take() {
                    self.end_session(&name);
                }
            }
            Action::ForgetSession => {
                if let Some(id) = self.confirm_archive.take() {
                    let name = self.confirm_target.take().unwrap_or_default();
                    self.flash = Some(match persist::forget_archived(&id) {
                        Ok(true) => format!("{name} forgotten, the others of that name stay"),
                        Ok(false) => format!("{name} is no longer in the archive"),
                        Err(e) => format!("not forgotten: {e:#}"),
                    });
                } else if let Some(name) = self.confirm_target.take() {
                    self.flash = Some(match persist::forget(&name) {
                        Ok(_) => format!("{name} forgotten"),
                        Err(e) => format!("not forgotten: {e:#}"),
                    });
                }
            }
            Action::DeleteHive => {
                if let Some(name) = self.confirm_target.take() {
                    self.flash = Some(match persist::delete_hive(&name) {
                        Ok(()) => format!("hive {name} deleted"),
                        Err(e) => format!("not deleted: {e:#}"),
                    });
                }
            }
            Action::OverwriteHive => {
                if let Some(name) = self.confirm_target.take() {
                    self.save_hive(&name);
                }
            }
            Action::SwitchHive => {
                if let Some(name) = self.confirm_target.take() {
                    self.switch_hive(&name);
                }
            }
            Action::StartArchivedHere => {
                if let Some(target) = self.confirm_target.take() {
                    self.start_archived_here(&target);
                }
            }
            Action::AllowScreen => self.allow_screen(),
            Action::ReuseName => self.reuse_name(true),
        }
    }

    /// Splits the focused pane and focuses the new one. Does nothing if the
    /// pane floats or is too small to be split.
    pub(super) fn split(&mut self, axis: Axis) {
        let Some((_, rect)) = self
            .ws
            .layout
            .rects(self.body)
            .into_iter()
            .find(|(id, _)| *id == self.ws.focus)
        else {
            return;
        };
        let room = match axis {
            Axis::Row => rect.width,
            Axis::Column => rect.height,
        };
        if room < 2 * MIN_PANE_SIZE {
            return;
        }

        let cwd = self.focused_cwd();
        let id = self.next_id;
        self.next_id += 1;
        self.ws.split(axis, id);
        self.spawn_into_ws(id, cwd, &[]);
    }

    /// Runs `script` with `sh -c` in a new floating pane, in `cwd`. When it
    /// fails, the pane stays until Enter, so the error can be read.
    pub(super) fn float_script(
        &mut self,
        name: &str,
        script: &str,
        args: &[&str],
        cwd: Option<PathBuf>,
    ) {
        let wrapped = format!(
            "{script}\nstatus=$?\nif [ $status -ne 0 ]; then printf '\\n[exited with %s, Enter closes]' $status; read _; fi"
        );
        let mut command = vec!["sh".to_owned(), "-c".to_owned(), wrapped, "sh".to_owned()];
        command.extend(args.iter().map(std::string::ToString::to_string));
        let id = self.next_id;
        self.next_id += 1;
        self.ws.add_float(id, self.body);
        self.spawn_into_ws(id, cwd, &command);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.name = Some(name.to_owned());
        }
    }

    /// Runs the user's command bound to `key` in the commands menu.
    pub(super) fn run_user_command(&mut self, key: char) {
        let Some(command) = self.config.commands.iter().find(|c| c.key == key).cloned() else {
            return;
        };
        let cwd = self.focused_cwd();
        if command.float {
            self.float_script(&command.name, &command.command, &[], cwd);
            return;
        }
        let id = self.next_id;
        if !self.ws.split(Axis::Row, id) {
            return;
        }
        self.next_id += 1;
        let script = vec!["sh".to_owned(), "-c".to_owned(), command.command.clone()];
        self.spawn_into_ws(id, cwd, &script);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.name = Some(command.name);
        }
    }

    /// The diff of changed file `i` in a floating pane, or with `editor` the
    /// file itself in `$EDITOR`.
    pub(super) fn open_change(&mut self, i: usize, editor: bool) {
        let Some(git) = &self.git else { return };
        let Some(change) = git.changes.get(i) else {
            return;
        };
        let (root, path) = (git.root.clone(), change.path.clone());
        if editor {
            let name = format!("edit {path}");
            self.float_script(&name, "\"${EDITOR:-nvim}\" \"$1\"", &[&path], Some(root));
        } else {
            let name = format!("diff {path}");
            self.float_script(&name, DIFF_SCRIPT, &[&path], Some(root));
        }
    }

    /// The focused pane's whole history in `$EDITOR`, like herdr's prefix+e.
    pub(super) fn scrollback_in_editor(&mut self) {
        let id = self.ws.focus;
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let text = pane.read(Some(usize::MAX));
        let dir = self
            .socket
            .parent()
            .map_or_else(std::env::temp_dir, PathBuf::from);
        let file = dir.join(format!("scrollback-{id}.txt"));
        if let Err(e) = std::fs::write(&file, text + "\n") {
            self.flash = Some(format!("cannot write the scrollback: {e}"));
            return;
        }
        let file = file.to_string_lossy().into_owned();
        self.float_script(
            &format!("history {id}"),
            "\"${EDITOR:-less}\" \"$1\"; rm -f \"$1\"",
            &[&file],
            self.focused_cwd(),
        );
    }

    /// Keeps the focused pane's `git status` for the sidebar, at most every
    /// two seconds and only while the sidebar shows.
    pub(super) fn refresh_git(&mut self) {
        if self.sidebar.is_none() {
            return;
        }
        self.refresh_git_for(self.focused_cwd());
    }

    /// `refresh_git` for directory `cwd`: asks git in a thread of its own,
    /// one at a time, and never waits for it — `receive_git` takes what
    /// it found.
    fn refresh_git_for(&mut self, cwd: Option<PathBuf>) {
        self.git_job.wanted.clone_from(&cwd);
        self.receive_git();
        let Some(cwd) = cwd else {
            self.git = None;
            return;
        };
        // Another directory's changes are not shown meanwhile.
        if self.git.as_ref().is_some_and(|g| g.cwd != cwd) {
            self.git = None;
        }
        let fresh = self
            .git_job
            .read
            .as_ref()
            .is_some_and(|(dir, at)| *dir == cwd && at.elapsed() < Duration::from_secs(2));
        let asked = self
            .git_job
            .running
            .as_ref()
            .is_some_and(|(dir, _)| *dir == cwd);
        if fresh || asked {
            return;
        }
        // One still running for another directory finishes into nothing.
        let (tx, rx) = std::sync::mpsc::channel();
        let program = self.git_job.program.clone();
        let events = self.events.clone();
        let dir = cwd.clone();
        let spawned = std::thread::Builder::new()
            .name("git".into())
            .spawn(move || {
                if tx.send(git_state(&program, &dir)).is_ok() {
                    // Drawn with it.
                    let _ = events.send(AppEvent::PtyOutput);
                }
            });
        if spawned.is_ok() {
            self.git_job.running = Some((cwd, rx));
        }
    }

    /// Takes the state the git thread found, once it is done.
    pub(super) fn receive_git(&mut self) {
        let Some((dir, rx)) = &self.git_job.running else {
            return;
        };
        let found = match rx.try_recv() {
            Ok(found) => found,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        let dir = dir.clone();
        self.git_job.running = None;
        if self.git_job.wanted.as_ref() == Some(&dir) {
            self.git = found;
            self.git_job.read = Some((dir, Instant::now()));
        }
    }

    /// Starts a shell in a new floating pane in the middle of the screen.
    pub(super) fn new_float(&mut self) {
        let cwd = self.focused_cwd();
        let id = self.next_id;
        self.next_id += 1;
        self.ws.add_float(id, self.body);
        self.spawn_into_ws(id, cwd, &[]);
    }

    /// Starts the shell for pane `id`, which was just added to the active
    /// workspace, sized to the area it got there. Takes the pane out again
    /// if the shell cannot be started.
    fn spawn_into_ws(&mut self, id: PaneId, cwd: Option<PathBuf>, command: &[String]) {
        let rect = self
            .ws
            .rects(self.body)
            .into_iter()
            .find_map(|(pane, rect)| (pane == id).then_some(rect))
            .unwrap_or(self.body);
        let inner = pane_inner(rect);
        let spawned = Pane::spawn(
            Spawn {
                id,
                rows: inner.height,
                cols: inner.width,
                cwd: cwd.as_deref(),
                command,
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        );
        match spawned {
            Ok(pane) => {
                self.panes.insert(id, pane);
            }
            Err(e) => {
                eprintln!("failed to start a shell: {e:#}");
                self.ws.remove(id);
            }
        }
    }

    /// The working directory of the focused pane, where new panes start.
    pub(super) fn focused_cwd(&self) -> Option<PathBuf> {
        self.panes.get(&self.ws.focus).and_then(Pane::cwd)
    }

    /// Esc on a new window's name: it was not wanted after all. Back to the
    /// window it was opened from, then its shell goes.
    pub(super) fn cancel_new_window(&mut self, pane: PaneId, back: u8) {
        if self.workspace_exists(back) {
            self.switch_workspace(back);
        }
        self.close(pane);
    }

    /// Closes window `n` with every pane in it, ending their programs.
    pub(super) fn close_workspace(&mut self, n: u8) {
        let Some(panes) = self.workspace_ref(n).map(Workspace::panes) else {
            return;
        };
        // The session ends with this window: keep all of it, not just the
        // pane closed last.
        let other_windows =
            self.hidden.keys().filter(|&&k| k != n).count() + usize::from(self.workspace != n);
        if other_windows == 0 {
            self.keep_final_layout();
        }
        for id in panes {
            self.close(id);
        }
    }

    /// Notes the layout as it is now, once, for `last` when the session
    /// ends without panes, and its mail with it.
    fn keep_final_layout(&mut self) {
        if self.final_layout.is_none() {
            self.finish_mail();
            self.final_layout = Some(self.saved());
        }
    }

    /// Removes pane `id`, killing its process if it still runs. A workspace
    /// without panes disappears. When the active one does, another one is
    /// shown, and when none is left, imkr quits.
    pub(super) fn close(&mut self, id: PaneId) {
        let popup = self.popups.values().any(|p| p.pane == id);
        let others = self
            .panes
            .keys()
            .filter(|&&other| other != id && !self.popups.values().any(|p| p.pane == other))
            .count();
        if !popup && others == 0 && self.panes.contains_key(&id) {
            self.keep_final_layout();
        }
        self.mail_of_closed(id, "its pane was closed");
        if self.panes.remove(&id).is_none() {
            return;
        }
        // A popup whose program ended goes with it.
        if let Some(name) = self
            .popups
            .iter()
            .find_map(|(name, p)| (p.pane == id).then(|| name.clone()))
        {
            let over = self.popups.remove(&name).and_then(|p| p.over);
            if self.popup.as_deref() == Some(name.as_str()) {
                // Back to the popup it was opened over, if that still runs.
                if let Some(over) = over.filter(|over| self.popups.contains_key(over)) {
                    self.popup = Some(over);
                } else {
                    self.popup = self.popups.keys().next().cloned();
                    self.popup_shown = false;
                }
            }
            return;
        }
        self.unplace(id);
    }

    /// Takes pane `id` out of its window, which goes when it is empty; the
    /// pane itself stays. With no window left the session ends.
    pub(super) fn unplace(&mut self, id: PaneId) {
        if !self.ws.contains(id) {
            let Some(n) = self
                .hidden
                .iter()
                .find_map(|(n, ws)| ws.contains(id).then_some(*n))
            else {
                return;
            };
            let ws = self.hidden.get_mut(&n).expect("found above");
            ws.remove(id);
            if ws.is_empty() {
                self.hidden.remove(&n);
            }
            return;
        }

        self.ws.remove(id);
        if self.ws.is_empty() {
            // Show the nearest remaining workspace, preferring a lower number.
            let current = self.workspace;
            let nearest = self
                .hidden
                .keys()
                .copied()
                .min_by_key(|n| (n.abs_diff(current), *n > current));
            match nearest {
                Some(n) => self.show(n),
                None => self.quit = true,
            }
        }
    }

    /// Moves the focused pane into window `to`, made if needed, or into the
    /// first free one, and shows it there. Its program runs on; the window
    /// it leaves goes if that was its last pane.
    pub(super) fn pane_to_window(&mut self, to: Option<u8>) {
        if self.shown_popup().is_some() {
            self.flash = Some("a popup becomes a window with Ctrl+B !".into());
            return;
        }
        let id = self.ws.focus;
        if !self.panes.contains_key(&id) {
            return;
        }
        let Some(n) = to.or_else(|| self.free_workspace()) else {
            self.flash = Some("all 9 windows are in use".into());
            return;
        };
        if n == self.workspace {
            self.flash = Some(format!("the pane is in window {n} already"));
            return;
        }
        if !self.hidden.contains_key(&n) && self.ws.panes().len() == 1 {
            self.flash = Some("it is the only pane of its window".into());
            return;
        }
        // Into the target first, so the session never looks empty.
        let floating = self.ws.is_floating(id);
        let body = self.body;
        match self.hidden.get_mut(&n) {
            Some(ws) if floating => ws.add_float(id, body),
            Some(ws) => {
                if !ws.split(Axis::Row, id) {
                    ws.add_float(id, body);
                }
            }
            None => {
                self.hidden.insert(n, Workspace::new(id));
            }
        }
        self.unplace(id);
        self.switch_workspace(n);
        self.ws.focus(id);
    }

    pub(super) fn workspace_exists(&self, n: u8) -> bool {
        n == self.workspace || self.hidden.contains_key(&n)
    }

    /// Numbers of all workspaces that have panes, in order.
    pub(super) fn workspaces(&self) -> Vec<u8> {
        let mut all: Vec<u8> = self.hidden.keys().copied().collect();
        all.push(self.workspace);
        all.sort_unstable();
        all
    }

    /// Makes workspace `n` the active one. An empty workspace gets a new
    /// shell, like an empty workspace in i3.
    pub(super) fn switch_workspace(&mut self, n: u8) {
        if n == self.workspace {
            return;
        }
        if self.hidden.contains_key(&n) {
            self.show(n);
            return;
        }

        let cwd = self.focused_cwd();
        let id = self.next_id;
        let inner = pane_inner(self.body);
        let spawned = Pane::spawn(
            Spawn {
                id,
                rows: inner.height,
                cols: inner.width,
                cwd: cwd.as_deref(),
                command: &[],
                socket: &self.socket,
                accounts: &self.accounts,
            },
            self.events.clone(),
        );
        let pane = match spawned {
            Ok(pane) => pane,
            Err(e) => {
                eprintln!("failed to start a shell for window {n}: {e:#}");
                return;
            }
        };
        self.next_id += 1;
        self.panes.insert(id, pane);
        self.stash();
        self.workspace = n;
        self.ws = Workspace::new(id);
    }

    /// Goes to the next or previous workspace that exists, wrapping around.
    pub(super) fn step_workspace(&mut self, forward: bool) {
        let all = self.workspaces();
        let Some(i) = all.iter().position(|&n| n == self.workspace) else {
            return;
        };
        let len = all.len();
        let next = if forward {
            (i + 1) % len
        } else {
            (i + len - 1) % len
        };
        self.switch_workspace(all[next]);
    }

    /// Brings hidden workspace `n` to the front, hiding the active one unless
    /// it is empty.
    pub(super) fn show(&mut self, n: u8) {
        let Some(ws) = self.hidden.remove(&n) else {
            return;
        };
        self.stash();
        self.workspace = n;
        self.ws = ws;
    }

    /// Numbers the windows 1, 2, 3 … in their order, closing gaps. Whatever
    /// refers to a window by number follows. False if nothing changed.
    pub(super) fn renumber_windows(&mut self) -> bool {
        let old = self.workspaces();
        let map: HashMap<u8, u8> = old.iter().zip(1..).map(|(&o, n)| (o, n)).collect();
        if map.iter().all(|(o, n)| o == n) {
            return false;
        }
        let new = |n: u8| map.get(&n).copied().unwrap_or(n);
        self.hidden = std::mem::take(&mut self.hidden)
            .into_iter()
            .map(|(n, ws)| (new(n), ws))
            .collect();
        self.workspace = new(self.workspace);
        for client in &mut self.clients {
            client.workspace = new(client.workspace);
        }
        if let Mode::MoveTo(window, _) = &mut self.mode {
            *window = new(*window);
        }
        if let Some(prompt) = &mut self.prompt {
            match &mut prompt.purpose {
                PromptFor::MoveWindow(window)
                | PromptFor::Rename(RenameTarget::Workspace(window)) => *window = new(*window),
                PromptFor::NewWindow { window, back, .. } => {
                    *window = new(*window);
                    *back = new(*back);
                }
                _ => {}
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    use super::super::App;

    /// `git status` ran on the event loop: in a big or busy repository, or
    /// on a slow disk, every frame and every key waited for it, every two
    /// seconds while the sidebar shows. Asked now with a git that takes a
    /// second per call, the loop goes on at once, and the changes come
    /// when git is done.
    #[test]
    fn a_slow_git_holds_up_no_frame() {
        let world = crate::testdir::root().join(format!("imkr-slow-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&world);
        let repo = world.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = world.join("git");
        let calls = world.join("calls");
        std::fs::write(
            &git,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\nsleep 1\ncase \"$3\" in\n  rev-parse) echo '{}' ;;\n  status) echo ' M src/main.rs' ;;\nesac\n",
                calls.display(),
                repo.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (mut app, _rx) = App::for_test();
        app.git_job.program.clone_from(&git);
        let t = Instant::now();
        app.refresh_git_for(Some(repo.clone()));
        let held = t.elapsed();
        eprintln!("refresh_git with a git taking 1 s per call: {held:?}");
        assert!(
            held < Duration::from_millis(300),
            "a slow git held the event loop for {held:?}"
        );
        // Frames go on meanwhile, and ask no second git.
        for _ in 0..5 {
            let t = Instant::now();
            app.refresh_git_for(Some(repo.clone()));
            assert!(t.elapsed() < Duration::from_millis(300));
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.git.is_none() {
            assert!(Instant::now() < deadline, "git's answer never came");
            std::thread::sleep(Duration::from_millis(50));
            app.receive_git();
        }
        let state = app.git.as_ref().unwrap();
        assert_eq!(state.root, repo);
        assert_eq!(state.changes.len(), 1);
        let asked = std::fs::read_to_string(&calls).unwrap();
        assert_eq!(
            asked.lines().count(),
            2,
            "git asked more than once: {asked}"
        );
        let _ = std::fs::remove_dir_all(&world);
    }

    /// A popup opened over another, as a question's dialog over the
    /// question list, gives the screen back to that one when it ends;
    /// one opened alone leaves nothing shown.
    #[test]
    fn a_popup_ending_shows_the_one_it_was_opened_over() {
        let (mut app, _rx) = App::for_test();
        let wait = ["sleep".to_owned(), "5".to_owned()];
        app.toggle_popup("questions", None, &wait, None).unwrap();
        app.toggle_popup("F1", None, &wait, None).unwrap();
        assert_eq!(app.popup.as_deref(), Some("F1"));
        let dialog = app.popups["F1"].pane;
        app.close(dialog);
        assert_eq!(app.popup.as_deref(), Some("questions"));
        assert!(app.popup_shown, "the list is back in sight");
        let list = app.popups["questions"].pane;
        app.close(list);
        assert!(app.popups.is_empty());
        assert!(!app.popup_shown);
    }
}

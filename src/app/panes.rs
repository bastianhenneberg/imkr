use std::path::PathBuf;

use crate::layout::{Axis, PaneId};
use crate::pane::{Pane, Spawn};
use crate::persist;
use crate::protocol::{self, Reply, SplitHow};
use crate::workspace::Workspace;

use super::{App, imkr_path, pane_inner, set_account};

/// The agent and account of a command `<tool@account> …`, see
/// `Config::expand_agents`.
fn placeholder_account(command: &[String], default_agent: &str) -> Option<(String, String)> {
    let inner = command.first()?.strip_prefix('<')?.strip_suffix('>')?;
    let (tool, name) = inner.split_once('@')?;
    let tool = if tool == "agent" { default_agent } else { tool };
    Some((tool.to_owned(), name.to_owned()))
}

/// How long the first shell's command line waits for a shell that never
/// shows its prompt (`Prompt::Unknown`: dash, sh) before it goes in anyway,
/// and how long that shell has to have been quiet: its rc file has run.
/// Not for one that asks for a key (`Prompt::Asks`): that waits for its
/// answer.
const FIRST_LINE_FALLBACK: std::time::Duration = std::time::Duration::from_secs(10);
const FIRST_LINE_QUIET: std::time::Duration = std::time::Duration::from_secs(2);

impl App {
    /// Opens window `name` in git worktree `name` of the repository `cwd`
    /// (else the focused pane's directory) is in, running `command`, and
    /// shows it.
    pub(super) fn worktree_window(
        &mut self,
        name: &str,
        command: &[String],
        cwd: Option<PathBuf>,
        started_for: bool,
        base: Option<&str>,
    ) -> Reply {
        let from = cwd
            .or_else(|| self.focused_cwd())
            .ok_or("no directory to start from")?;
        let n = self.free_workspace().ok_or("all 9 windows are in use")?;
        let main = crate::worktree::main_root(&from).map_err(|e| format!("{e:#}"))?;
        let setup = crate::worktree::setup_for(&main, &self.config.worktree)
            .map_err(|e| format!("{e:#}"))?;
        let crate::worktree::Made { dir, fresh, base } =
            crate::worktree::create(&from, name, &setup, base).map_err(|e| format!("{e:#}"))?;
        // A placeholder is filled in by `new_pane`, unless it is wrapped.
        let account = placeholder_account(command, &self.config.default_agent);
        let mut command = command.to_vec();
        if fresh {
            crate::worktree::prepare(&main, &dir, &setup).map_err(|e| format!("{e:#}"))?;
            if !setup.post_create.is_empty() {
                // Run first, in the window, where its output shows.
                let steps = setup.post_create.join(" && ");
                let then = if command.is_empty() {
                    "exec \"${SHELL:-sh}\"".to_owned()
                } else {
                    "exec \"$@\"".to_owned()
                };
                let script =
                    format!("( {steps} ) || printf '\\nimkr: post_create failed\\n\\n'; {then}");
                let mut wrapped = vec!["sh".to_owned(), "-c".to_owned(), script, "sh".to_owned()];
                wrapped.append(&mut self.agent_argv(&command));
                command = wrapped;
            }
        }
        // A session started for it (`imkr spawn --worktree`): in place of
        // its empty first shell, not in a window beside it.
        let target = if started_for { 0 } else { n };
        let reply = self.new_pane(
            &command,
            false,
            Some(target),
            Some(dir.clone()),
            started_for,
            (Axis::Row, None, false),
        )?;
        let n = reply["workspace"]
            .as_u64()
            .and_then(|w| u8::try_from(w).ok())
            .unwrap_or(n);
        if let (Some((tool, name)), Some(pane)) = (account, reply["pane"].as_u64())
            && let Ok(pane) = PaneId::try_from(pane)
            && let Some(pane) = self.panes.get_mut(&pane)
        {
            set_account(&mut pane.accounts, &tool, &name);
        }
        self.switch_workspace(n);
        self.ws.name = Some(name.to_owned());
        let mut answer = serde_json::json!({ "window": n, "dir": dir, "pane": reply["pane"] });
        if let Some(base) = base {
            answer["base"] = base.from.into();
            answer["commit"] = base.commit.into();
            if let Some(warning) = base.warning {
                answer["warning"] = warning.into();
            }
        }
        Ok(answer)
    }

    /// `command` with a placeholder as its program (`<claude>`, see
    /// `Config::expand_agents`) run through the shell as filled in, its
    /// arguments passed on unchanged.
    fn agent_argv(&self, command: &[String]) -> Vec<String> {
        let Some(first) = command.first() else {
            return Vec::new();
        };
        if !(first.starts_with('<') && first.ends_with('>')) {
            return command.to_vec();
        }
        let filled = self.config.expand_agents(first, &imkr_path());
        if filled == *first {
            return command.to_vec();
        }
        let mut argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            format!("exec {filled} \"$@\""),
            "sh".to_owned(),
        ];
        argv.extend(command[1..].iter().cloned());
        argv
    }

    /// Types `command` into `shell`, the first shell of a session started
    /// for it, in `cwd` (`new_pane`).
    fn type_first(&mut self, shell: PaneId, command: &[String], cwd: Option<PathBuf>) -> Reply {
        let first = &command[0];
        let filled = self.config.expand_agents(first, &imkr_path());
        // A placeholder is shell already; anything else is one word.
        let program = if first.starts_with('<') && first.ends_with('>') && filled != *first {
            filled
        } else {
            crate::client::sh_quote(first)
        };
        let mut line = program;
        for arg in &command[1..] {
            line.push(' ');
            line.push_str(&crate::client::sh_quote(arg));
        }
        let pane = self
            .panes
            .get_mut(&shell)
            .ok_or("the first shell is gone")?;
        if let Some((tool, name)) = placeholder_account(command, &self.config.default_agent) {
            set_account(&mut pane.accounts, &tool, &name);
        }
        // The server usually starts where it was asked to, see
        // `client::start_server`.
        if let Some(cwd) = cwd.filter(|cwd| pane.cwd().as_ref() != Some(cwd)) {
            let dir = crate::client::sh_quote(&cwd.to_string_lossy());
            line = format!("cd -- {dir} && {line}");
        }
        self.first_shell = None;
        self.at_prompt.insert(shell, super::ShellLine::typed(line));
        self.type_when_ready();
        Ok(serde_json::json!({ "pane": shell, "workspace": self.workspace }))
    }

    /// Types the command lines waiting for their shells (`at_prompt`) into
    /// those that are at their prompt (`Pane::at_prompt`). Until then a
    /// line waits, also while the shell's rc file asks something:
    /// answered, the shell comes to its prompt and the line goes in. A
    /// shell that cannot show its prompt gets it after
    /// `FIRST_LINE_FALLBACK`. Called on output and on every upkeep, since
    /// such a shell is silent at its prompt. `imkr spawn` sees a line
    /// waiting (`shell_waits` in the pane list) and says so.
    pub(super) fn type_when_ready(&mut self) {
        if self.at_prompt.is_empty() {
            return;
        }
        self.at_prompt
            .retain(|pane, _| self.panes.contains_key(pane));
        let ready: Vec<PaneId> = self
            .at_prompt
            .iter()
            .filter(|(pane, line)| {
                let shell = &self.panes[*pane];
                match shell.at_prompt() {
                    crate::pane::Prompt::Shown => true,
                    crate::pane::Prompt::Asks => false,
                    // A shell without a line editor never shows its
                    // prompt: once it waited long and has been quiet a
                    // while, it gets the line.
                    crate::pane::Prompt::Unknown => {
                        line.since.elapsed() >= FIRST_LINE_FALLBACK
                            && shell.last_output().elapsed() >= FIRST_LINE_QUIET
                    }
                }
            })
            .map(|(pane, _)| *pane)
            .collect();
        for pane in ready {
            let Some(line) = self.at_prompt.remove(&pane) else {
                continue;
            };
            let done = if line.typed {
                self.type_into(pane, &line.text, true)
            } else {
                self.panes
                    .get_mut(&pane)
                    .ok_or(format!("no pane {pane}"))
                    .and_then(|p| p.write(line.text.as_bytes()).map_err(|e| format!("{e:#}")))
            };
            if let Err(e) = done {
                eprintln!("could not type the waiting command into pane {pane}: {e}");
            }
        }
    }

    /// Writes down under which account the agent session in `pane` runs,
    /// for the usage ai-brain-harness reports (`sittings`): when the
    /// session or its account is new to this pane.
    pub(super) fn note_sitting(&mut self, pane: PaneId) {
        let Some(p) = self.panes.get(&pane) else {
            return;
        };
        let (Some(session), Some(tool)) = (p.session.clone(), p.program()) else {
            return;
        };
        if !crate::account::TOOLS.contains(&tool.as_str()) {
            return;
        }
        let name = p
            .accounts
            .get(&tool)
            .cloned()
            .unwrap_or_else(|| crate::account::STANDARD.to_owned());
        let key = (session.clone(), format!("{tool}:{name}"));
        if self.noted.get(&pane) == Some(&key) {
            return;
        }
        self.noted.insert(pane, key);
        let account = crate::account::Store::here()
            .ok()
            .and_then(|store| {
                let found = store.find(&tool, &name)?;
                Some(crate::account::shown(&store, &found))
            })
            .unwrap_or(name)
            .to_lowercase();
        let agent = protocol::session_name();
        let seen = crate::sittings::Seen {
            session: &session,
            tool: &tool,
            account: &account,
            agent: &agent,
            by: self.by.as_deref(),
            keeper: self.keeper,
        };
        let now = crate::sittings::iso(persist::now());
        if let Err(error) =
            crate::sittings::dir().and_then(|dir| crate::sittings::note(&dir, &seen, &now))
        {
            eprintln!("imkr: could not note the session of pane {pane}: {error}");
        }
    }

    /// Marks this session as started for `by`, when given, under the
    /// current name of its session: an older client in a renamed session
    /// still names the old one.
    pub(super) fn take_by(&mut self, by: Option<String>) {
        if let Some(by) = by.map(|by| by.trim().to_owned()) {
            self.by = Some(protocol::current_address(&by)).filter(|by| !by.is_empty());
        }
    }

    /// `command` (the shell if empty) in a new pane in the directory of
    /// pane `pane`: beside or below it, or in a window of its own
    /// (`Request::Split`, the phone's "split" and "new window").
    pub(super) fn split_pane(&mut self, pane: PaneId, how: SplitHow, command: &[String]) -> Reply {
        let n = self.workspace_of(pane).ok_or(format!("no pane {pane}"))?;
        let cwd = self.panes.get(&pane).and_then(Pane::cwd);
        let (workspace, axis) = match how {
            SplitHow::Window => (0, Axis::Row),
            SplitHow::Beside => (n, Axis::Row),
            SplitHow::Below => (n, Axis::Column),
        };
        if how != SplitHow::Window {
            // `new_pane` splits the window's focused pane: this one.
            let ws = if n == self.workspace {
                &mut self.ws
            } else {
                self.hidden.get_mut(&n).ok_or(format!("no window {n}"))?
            };
            ws.focus(pane);
        }
        self.new_pane(
            command,
            false,
            Some(workspace),
            cwd,
            false,
            (axis, None, false),
        )
    }

    /// Closes window `n` with its panes (`Request::CloseWindow`), unless it
    /// is the last one: that ends the session, which is asked for as such.
    pub(super) fn close_window(&mut self, n: u8) -> Reply {
        let panes = self
            .workspace_ref(n)
            .map(Workspace::panes)
            .filter(|panes| !panes.is_empty())
            .ok_or(format!("no window {n}"))?;
        let others = self.hidden.keys().filter(|&&k| k != n).count()
            + usize::from(self.workspace != n && !self.ws.is_empty());
        if others == 0 {
            return Err("the last window is not closed this way: close the session".into());
        }
        self.close_workspace(n);
        Ok(serde_json::json!({ "window": n, "closed": panes }))
    }

    pub(super) fn new_pane(
        &mut self,
        command: &[String],
        float: bool,
        workspace: Option<u8>,
        cwd: Option<PathBuf>,
        fresh: bool,
        (axis, ratio, on_top): (Axis, Option<f32>, bool),
    ) -> Reply {
        // `imkr new --start --window 0` started this server for this very
        // program: it belongs in the first window, not in a second one
        // beside the empty shell a new session comes with. It is
        // typed into that shell, so it is pane 0 and a shell waits under
        // it: an agent there can be ended and started again in another
        // account (`switch_account`).
        if let Some(shell) = self
            .first_shell
            .filter(|_| fresh && !float && workspace == Some(0) && self.panes.len() == 1)
            && !command.is_empty()
        {
            return self.type_first(shell, command, cwd);
        }
        let account = placeholder_account(command, &self.config.default_agent);
        let command = &self.agent_argv(command);
        // 0: a window of its own, the first free number.
        let n = match workspace {
            Some(0) => self.free_workspace().ok_or("all 9 windows are in use")?,
            n => n.unwrap_or(self.workspace),
        };
        if !(1..=9).contains(&n) {
            return Err(format!("no window {n}, there are 1 to 9"));
        }
        let cwd = cwd.or_else(|| self.focused_cwd());
        let id = self.next_id;
        self.next_id += 1;

        let body = self.body;
        let ws = if n == self.workspace {
            &mut self.ws
        } else {
            self.hidden.entry(n).or_insert_with(Workspace::empty)
        };
        if float {
            ws.add_float(id, body);
        } else if ws.is_empty() {
            *ws = Workspace::new(id);
        } else {
            let split = ws.focus;
            if ws.is_floating(split) || !ws.split_at(axis, id, ratio.unwrap_or(0.5)) {
                ws.add_float(id, body);
            } else if on_top {
                // `above` (`Request::New`): the new pane takes the upper
                // place, with the share given; `below` leaves it under.
                ws.layout.swap(split, id);
            }
        }
        let rect = ws
            .rects(body)
            .into_iter()
            .find_map(|(pane, rect)| (pane == id).then_some(rect))
            .unwrap_or(body);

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
            Ok(mut pane) => {
                if let Some((tool, name)) = &account {
                    set_account(&mut pane.accounts, tool, name);
                }
                self.panes.insert(id, pane);
                Ok(serde_json::json!({ "pane": id, "workspace": n }))
            }
            Err(e) => {
                let ws = if n == self.workspace {
                    &mut self.ws
                } else {
                    self.hidden.get_mut(&n).expect("inserted above")
                };
                ws.remove(id);
                if n != self.workspace && ws.is_empty() {
                    self.hidden.remove(&n);
                }
                Err(format!("{e:#}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FIRST_LINE_QUIET, placeholder_account};
    use crate::layout::{Axis, PaneId};
    use crate::protocol::{Request, SplitHow};
    use crate::workspace::Workspace;

    /// A pane `id` sleeping in `dir`, as a shell waiting there would.
    fn sleeping(id: PaneId, dir: &std::path::Path) -> crate::pane::Pane {
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        let command = ["sh".to_owned(), "-c".to_owned(), "exec sleep 60".to_owned()];
        crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id,
                rows: 12,
                cols: 60,
                cwd: Some(dir),
                command: &command,
                socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap()
    }

    /// The agent's command line goes into a session's first shell only once
    /// that shell is at its prompt, never into a question its rc file asks
    /// first. Bug #1857: typed in at once, oh-my-zsh's "Would you like to
    /// update? [Y/n]" took its first character as the answer and the shell
    /// said "command not found: d"; the bee never started. The stand-in
    /// asks for one key with the line editor off, then switches it on
    /// (bracketed paste, as zsh does) and keeps what it gets.
    #[test]
    fn the_first_command_waits_for_the_shells_prompt() {
        use std::time::{Duration, Instant};
        let world = crate::testdir::root().join(format!("imkr-first-line-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&world);
        std::fs::create_dir_all(&world).unwrap();
        let (answer, log) = (world.join("answer"), world.join("log"));
        let script = format!(
            "stty -icanon min 1; printf 'Would you like to update? [Y/n] '; \
             key=$(dd bs=1 count=1 2>/dev/null); printf %s \"$key\" > '{}'; \
             printf '\\033[?2004hprobe%% '; exec cat > '{}'",
            answer.display(),
            log.display()
        );
        let mut app = first_shell(&world, script, "[Y/n]");
        let agent = ["echo".to_owned(), "started".to_owned()];
        let reply = app
            .new_pane(&agent, false, Some(0), None, true, (Axis::Row, None, false))
            .unwrap();
        assert_eq!(reply["pane"], 0, "typed into the first shell");
        // Waited past the fallback for a shell without a line editor: a
        // question for a key is no such shell, it still gets nothing.
        backdate(&mut app);
        // Output of the shell comes in meanwhile; nothing may answer it,
        // also once it has been quiet past `FIRST_LINE_QUIET`.
        let start = Instant::now();
        while start.elapsed() < FIRST_LINE_QUIET + Duration::from_secs(1) {
            app.type_when_ready();
            assert!(
                !answer.exists(),
                "the command line answered the question: {:?}",
                std::fs::read_to_string(&answer)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let listed = app.list();
        assert_eq!(listed[0]["shell_waits"], true, "{listed}");
        // Answered by the user, the shell comes to its prompt: now it goes in.
        app.panes.get_mut(&0).unwrap().write(b"n").unwrap();
        let start = Instant::now();
        loop {
            app.type_when_ready();
            let got = std::fs::read_to_string(&log).unwrap_or_default();
            if got.contains("echo started") {
                break;
            }
            assert!(start.elapsed().as_secs() < 10, "never typed in: {got:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(std::fs::read_to_string(&answer).unwrap(), "n");
        assert_eq!(app.list()[0]["shell_waits"], false);
        let _ = std::fs::remove_dir_all(&world);
    }

    /// The first shell's line as if it had waited a minute already.
    fn backdate(app: &mut super::App) {
        let waiting = app.at_prompt.get_mut(&0).expect("the line waits");
        waiting.since = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(60))
            .unwrap();
    }

    /// A pane 0 running `script` in `world`, as a session's first shell,
    /// and the app it is in once the script printed `shown`.
    fn first_shell(world: &std::path::Path, script: String, shown: &str) -> super::App {
        let (events, rx) = std::sync::mpsc::channel();
        std::mem::forget(rx);
        let command = ["sh".to_owned(), "-c".to_owned(), script];
        let shell = crate::pane::Pane::spawn(
            crate::pane::Spawn {
                id: 0,
                rows: 12,
                cols: 60,
                cwd: Some(world),
                command: &command,
                socket: std::path::Path::new("/nonexistent/imkr-test.sock"),
                accounts: &std::collections::BTreeMap::default(),
            },
            events,
        )
        .unwrap();
        let (mut app, rx) = super::App::for_test();
        std::mem::forget(rx);
        app.ws = Workspace::new(0);
        app.panes.insert(0, shell);
        app.next_id = 1;
        app.first_shell = Some(0);
        let start = std::time::Instant::now();
        while !app.panes[&0].read(None).contains(shown) {
            assert!(
                start.elapsed().as_secs() < 10,
                "the shell never showed {shown}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        app
    }

    /// A shell without a line editor (dash) never shows its prompt: its
    /// terminal reads lines, as while a shell starts. The line waits for
    /// it no longer than `FIRST_LINE_FALLBACK`, then goes in.
    #[test]
    fn a_shell_without_a_line_editor_gets_the_line_after_a_while() {
        use std::time::{Duration, Instant};
        let world = crate::testdir::root().join(format!("imkr-first-plain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&world);
        std::fs::create_dir_all(&world).unwrap();
        let log = world.join("log");
        let script = format!("printf 'plain$ '; exec cat > '{}'", log.display());
        let mut app = first_shell(&world, script, "plain$");
        let agent = ["echo".to_owned(), "started".to_owned()];
        app.new_pane(&agent, false, Some(0), None, true, (Axis::Row, None, false))
            .unwrap();
        assert_eq!(
            app.panes[&0].at_prompt(),
            crate::pane::Prompt::Unknown,
            "a terminal that reads lines"
        );
        // Not at once: this is also how a shell looks while its rc runs.
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            app.type_when_ready();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            app.at_prompt.contains_key(&0),
            "typed in before the fallback"
        );
        backdate(&mut app);
        let start = Instant::now();
        loop {
            app.type_when_ready();
            let got = std::fs::read_to_string(&log).unwrap_or_default();
            if got.contains("echo started") {
                break;
            }
            assert!(start.elapsed().as_secs() < 10, "never typed in: {got:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(app.at_prompt.is_empty());
        let _ = std::fs::remove_dir_all(&world);
    }

    /// The phone splits the pane it shows, not the one focused at the
    /// computer: beside or below it, in its directory; a new window opens
    /// apart and leaves the window shown at the computer alone.
    #[test]
    fn a_split_goes_by_the_pane_asked_for() {
        let world = crate::testdir::root().join(format!("imkr-split-{}", std::process::id()));
        let (left, right) = (world.join("left"), world.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        let (mut app, _rx) = super::App::for_test();
        app.ws = Workspace::new(1);
        assert!(app.ws.split_at(Axis::Row, 2, 0.5));
        app.panes.insert(1, sleeping(1, &left));
        app.panes.insert(2, sleeping(2, &right));
        app.next_id = 3;
        let shown = app.workspace;
        // Focus is on 2, at the computer; the phone asks for 1.
        assert_eq!(app.ws.focus, 2);
        let sleep = ["sh".to_owned(), "-c".to_owned(), "exec sleep 60".to_owned()];
        let below = app.split_pane(1, SplitHow::Below, &sleep).unwrap();
        assert_eq!(below["pane"], 3);
        let rects = app.ws.rects(app.body);
        let at = |id: PaneId| rects.iter().find(|(p, _)| *p == id).unwrap().1;
        assert_eq!(at(3).x, at(1).x, "under pane 1: {rects:?}");
        assert!(at(3).y > at(1).y, "under pane 1: {rects:?}");
        assert!(at(2).x > at(3).x, "pane 2 stays to the right: {rects:?}");
        let beside = app.split_pane(2, SplitHow::Beside, &sleep).unwrap();
        assert_eq!(beside["pane"], 4);
        let rects = app.ws.rects(app.body);
        let at = |id: PaneId| rects.iter().find(|(p, _)| *p == id).unwrap().1;
        assert_eq!(at(4).y, at(2).y, "beside pane 2: {rects:?}");
        assert!(at(4).x > at(2).x, "beside pane 2: {rects:?}");
        let window = app.split_pane(2, SplitHow::Window, &sleep).unwrap();
        assert_ne!(window["workspace"], u64::from(shown));
        assert_eq!(app.workspace, shown, "the computer still shows its window");
        // Each new pane starts where the pane it came from is.
        let cwd = |id: PaneId| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let cwd = app.panes[&id].cwd();
                if cwd.is_some() || std::time::Instant::now() > deadline {
                    return cwd.map(|c| c.canonicalize().unwrap());
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        assert_eq!(cwd(3), Some(left.canonicalize().unwrap()));
        assert_eq!(cwd(4), Some(right.canonicalize().unwrap()));
        assert_eq!(cwd(5), Some(right.canonicalize().unwrap()));
        assert!(
            app.split_pane(9, SplitHow::Beside, &sleep).is_err(),
            "no pane 9"
        );
        let _ = std::fs::remove_dir_all(&world);
    }

    /// A window closes with its panes, but never the last one: that is
    /// closing the session, which the phone asks for as such.
    #[test]
    fn a_window_closes_but_not_the_last() {
        let world =
            crate::testdir::root().join(format!("imkr-close-window-{}", std::process::id()));
        std::fs::create_dir_all(&world).unwrap();
        let (mut app, _rx) = super::App::for_test();
        app.ws = Workspace::new(1);
        app.panes.insert(1, sleeping(1, &world));
        app.next_id = 2;
        let first = app.workspace;
        let sleep = ["sh".to_owned(), "-c".to_owned(), "exec sleep 60".to_owned()];
        let other = app.split_pane(1, SplitHow::Window, &sleep).unwrap();
        let other = u8::try_from(other["workspace"].as_u64().unwrap()).unwrap();
        app.split_pane(2, SplitHow::Below, &sleep).unwrap();
        let closed = app
            .request(Request::CloseWindow { workspace: other })
            .unwrap();
        assert_eq!(closed["closed"], serde_json::json!([2, 3]));
        assert!(!app.panes.contains_key(&2) && !app.panes.contains_key(&3));
        assert!(app.panes.contains_key(&1));
        let last = app.request(Request::CloseWindow { workspace: first });
        assert!(last.unwrap_err().contains("close the session"));
        assert!(app.panes.contains_key(&1));
        assert!(app.request(Request::CloseWindow { workspace: 7 }).is_err());
        let _ = std::fs::remove_dir_all(&world);
    }

    /// A keeper or bee started in an account notes it on its pane.
    #[test]
    fn a_placeholder_names_its_account() {
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let of = |w: &[&str]| placeholder_account(&words(w), "codex");
        assert_eq!(
            of(&["<claude@work>"]),
            Some(("claude".into(), "work".into()))
        );
        // `<agent>` is the default agent.
        assert_eq!(of(&["<agent@b>", "x"]), Some(("codex".into(), "b".into())));
        assert_eq!(of(&["<claude>"]), None);
        assert_eq!(of(&["claude@work"]), None);
        assert_eq!(of(&[]), None);
    }
}

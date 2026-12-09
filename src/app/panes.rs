use std::path::PathBuf;

use crate::layout::{Axis, PaneId};
use crate::pane::{Pane, Spawn};
use crate::persist;
use crate::protocol::{self, Reply};
use crate::workspace::Workspace;

use super::{App, imkr_path, pane_inner, set_account};

/// Notes account `name` of `tool` in `accounts`: `standard` is no entry.
/// The agent and account of a command `<tool@account> …`, see
/// `Config::expand_agents`.
fn placeholder_account(command: &[String], default_agent: &str) -> Option<(String, String)> {
    let inner = command.first()?.strip_prefix('<')?.strip_suffix('>')?;
    let (tool, name) = inner.split_once('@')?;
    let tool = if tool == "agent" { default_agent } else { tool };
    Some((tool.to_owned(), name.to_owned()))
}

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
    ) -> Reply {
        let from = cwd
            .or_else(|| self.focused_cwd())
            .ok_or("no directory to start from")?;
        let n = self.free_workspace().ok_or("all 9 windows are in use")?;
        let main = crate::worktree::main_root(&from).map_err(|e| format!("{e:#}"))?;
        let setup = crate::worktree::setup_for(&main, &self.config.worktree)
            .map_err(|e| format!("{e:#}"))?;
        let (dir, fresh) =
            crate::worktree::create(&from, name, &setup).map_err(|e| format!("{e:#}"))?;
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
        Ok(serde_json::json!({ "window": n, "dir": dir, "pane": reply["pane"] }))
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
        self.type_into(shell, &line, true)?;
        self.first_shell = None;
        Ok(serde_json::json!({ "pane": shell, "workspace": self.workspace }))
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

    /// Marks this session as started for `by`, when given.
    pub(super) fn take_by(&mut self, by: Option<String>) {
        if let Some(by) = by.map(|by| by.trim().to_owned()) {
            self.by = Some(by).filter(|by| !by.is_empty());
        }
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
    use super::placeholder_account;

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

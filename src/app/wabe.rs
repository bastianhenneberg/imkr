//! Tells the Wabe which agent runs in which pane (`crate::wabe`).

use std::collections::HashMap;
use std::time::Instant;

use crate::protocol;
use crate::wabe::{Change, Event, Now, Report};

use super::App;

/// The agent running in `pane` on this machine, if any.
fn agent_in(pane: &crate::pane::Pane) -> Option<Now> {
    // An agent on another machine is that machine's to report.
    if pane.remote_agent().is_some() {
        return None;
    }
    let tool = crate::agent::agent_name(&pane.foreground_argv())
        .filter(|tool| crate::account::TOOLS.contains(&tool.as_str()))?;
    Some(Now {
        tool,
        pid: pane.foreground_pid()?,
        session: pane.session.clone(),
        reports: pane.session_reports,
    })
}

impl App {
    /// Reports agents that started or ended in a pane since the last call.
    pub(super) fn report_to_wabe(&mut self) {
        let now: HashMap<_, _> = self
            .panes
            .iter()
            .map(|(&id, pane)| (id, agent_in(pane)))
            .collect();
        let changes = self.wabe_seen.update(&now, Instant::now());
        let clients = self.client_hosts();
        // I2: every agent's session learns where the terminals are, when
        // that changed or the session is new to the Wabe.
        let tell_clients = clients != self.wabe_clients
            || changes.iter().any(|(_, c)| {
                matches!(
                    c,
                    Change::Start {
                        session: Some(_),
                        ..
                    }
                )
            });
        if changes.is_empty() && !tell_clients {
            return;
        }
        let (machine, session) = (protocol::machine_name(), protocol::session_name());
        let address = |tool: &str, pane| format!("{tool}@{machine}:{session}/{pane}");
        for (pane, change) in changes {
            let report = match change {
                Change::Start {
                    tool,
                    pid,
                    session: id,
                } => {
                    let started = crate::platform::started_at(pid);
                    // The account is the agent's own, not the one imkr
                    // noted for the pane: it may have been started by
                    // hand in another (#1973).
                    if let Ok(store) = crate::account::Store::here() {
                        self.follow_account(pane, &tool, &store);
                    }
                    Report {
                        ereignis: Event::Start,
                        anbieter_sitzung: id,
                        // Only with its start time: a pid alone may by now
                        // name another process.
                        pid: started.map(|_| pid),
                        proc_start: started,
                        ordner: self
                            .panes
                            .get(&pane)
                            .and_then(crate::pane::Pane::cwd)
                            .map(|dir| dir.to_string_lossy().into_owned()),
                        imkr_adresse: address(&tool, pane),
                        imkr_auftraggeber: self.by.clone(),
                        // imkr's name of the account, the last part of
                        // its folder: what the Wabe reads from the agent's
                        // CLAUDE_CONFIG_DIR. `standard` sets no folder.
                        konto_name: self
                            .panes
                            .get(&pane)
                            .and_then(|p| p.accounts.get(&tool).cloned())
                            .filter(|name| name != crate::account::STANDARD),
                        imkr_clients: None,
                        werkzeug: tool,
                    }
                }
                Change::End { tool, session: id } => Report {
                    ereignis: Event::Ende,
                    anbieter_sitzung: Some(id),
                    imkr_adresse: address(&tool, pane),
                    werkzeug: tool,
                    ..Report::default()
                },
            };
            self.wabe.send(report);
        }
        if tell_clients {
            for (pane, tool, id) in self.wabe_seen.sessions() {
                self.wabe.send(Report {
                    ereignis: Event::Aktiv,
                    anbieter_sitzung: Some(id),
                    imkr_adresse: address(&tool, pane),
                    imkr_clients: Some(clients.clone()),
                    werkzeug: tool,
                    ..Report::default()
                });
            }
            self.wabe_clients = clients;
        }
    }
}

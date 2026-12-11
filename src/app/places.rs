use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use crate::config::Notifications;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::protocol;

use super::{App, Boss, HostSessions, Place, Places, RemoteAlert, empty_hosts};

/// The other machines with their sessions as `App::known_hosts_shared`
/// found them: the watcher's list, shared, less the client's own machine,
/// and what only the client knows.
pub(super) struct KnownHosts {
    listed: Arc<HostSessions>,
    skip: Option<String>,
    extra: HostSessions,
}

impl KnownHosts {
    pub(super) fn iter(
        &self,
    ) -> impl Iterator<
        Item = &(
            String,
            std::result::Result<Vec<protocol::SessionInfo>, String>,
        ),
    > {
        self.listed
            .iter()
            .filter(|(host, _)| self.skip.as_ref() != Some(host))
            .chain(&self.extra)
    }
}

/// The session an address names, as a place in the lists here: which machine (`None` for this one) and which session. `host`
/// is the machine of whoever wrote the address — a session on another
/// machine names its own machine, and an address without one means that
/// machine, not this. `ours` says whether a machine name is this machine.
fn by_place_from(by: &str, host: Option<&str>, ours: impl Fn(&str) -> bool) -> Option<Place> {
    let (machine, session, _) = crate::cli::address_parts(by).ok()?;
    let name = session?;
    let host = match machine {
        // Written without a machine, or naming the writer's own.
        None => host.map(str::to_owned),
        Some(m) if host.map_or_else(|| ours(&m), |h| h == m) => host.map(str::to_owned),
        // Another machine: this one, or one the lists know by that name.
        Some(m) if ours(&m) => None,
        Some(m) => Some(m),
    };
    Some(Place {
        host,
        name,
        ..Default::default()
    })
}

impl App {
    /// The machines where nothing runs to go to, with why: those that
    /// answer with no running session, those that do not answer, and those
    /// of the register not reached yet. Each is a place to start one.
    pub(super) fn empty_hosts(&self) -> Vec<(String, String)> {
        let known = self.known_hosts();
        let unreached = self.places.lock_ok().unreached.clone();
        let origin = self.origin.as_ref().map(|o| o.host.clone());
        empty_hosts(&known, &unreached, origin.as_deref())
    }

    /// Every other machine with its sessions: those this server asks
    /// itself, then those only the client's own machine knows. Neither
    /// this machine nor the client's.
    pub(super) fn known_hosts(&self) -> HostSessions {
        self.known_hosts_shared().iter().cloned().collect()
    }

    /// `known_hosts` without copying what the watcher found: for what
    /// runs every frame.
    pub(super) fn known_hosts_shared(&self) -> KnownHosts {
        let listed = Arc::clone(&self.places.lock_ok().hosts);
        let mut known = KnownHosts {
            listed,
            skip: None,
            extra: Vec::new(),
        };
        if let Some(origin) = &self.origin {
            // The machine the user sits at shows as ⌂ already; listed here
            // as well (hosts both ways), its sessions came twice.
            known.skip = Some(origin.host.clone());
            let here = protocol::machine_name();
            for info in &origin.hosts {
                let known_here = known.iter().any(|(h, _)| *h == info.host);
                let itself = info.host == here || origin.via.as_deref() == Some(&info.host);
                if !known_here && !itself && info.host != origin.host {
                    known.extra.push((info.host.clone(), info.answer()));
                }
            }
        }
        known
    }

    /// Tells about agents on other machines the way it tells about its own:
    /// the bar, a bell when one waits, and a notification.
    pub(super) fn pass_on_alerts(&mut self) {
        if self.config.notifications == Notifications::System {
            let hosts = self.places.lock_ok().hosts.clone();
            for (host, sessions) in hosts.iter() {
                if !crate::desktop::remote_owner(host) {
                    continue;
                }
                if let Ok(sessions) = sessions {
                    let live = sessions
                        .iter()
                        .flat_map(|session| {
                            session
                                .agent_panes
                                .iter()
                                .map(|agent| crate::desktop::Source {
                                    host: host.clone(),
                                    session: session.name.clone(),
                                    pane: agent.pane,
                                })
                        })
                        .collect();
                    self.desktop.retain_sources(host, &live);
                }
                for session in sessions.iter().flatten() {
                    for agent in &session.agent_panes {
                        let fingerprint = if matches!(agent.state.as_str(), "blocked" | "failed") {
                            crate::desktop::question_identity(&agent.tail)
                        } else {
                            String::new()
                        };
                        let source = crate::desktop::Source {
                            host: host.clone(),
                            session: session.name.clone(),
                            pane: agent.pane,
                        };
                        let first = !self.desktop.knows(&source);
                        let changed = self.desktop.observe(source, &agent.state, fingerprint);
                        // A takeover must not lose a question/error the old owner
                        // collected but died before sending. Reannounce active
                        // incidents once; never replay old completions.
                        if (first || changed)
                            && matches!(agent.state.as_str(), "blocked" | "failed")
                        {
                            let what = if agent.state == "blocked" {
                                "needs you"
                            } else {
                                "stopped with an error"
                            };
                            self.desktop.submit(
                                crate::desktop::remote_alert(
                                    host,
                                    &session.name,
                                    agent,
                                    &agent.state,
                                    what,
                                ),
                                Instant::now(),
                            );
                        }
                    }
                }
            }
        }
        let alerts = std::mem::take(&mut self.places.lock_ok().alerts);
        for RemoteAlert {
            host,
            title,
            body,
            desktop,
        } in alerts
        {
            if title.ends_with("needs you") {
                self.broadcast(b"\x07");
            }
            self.flash = Some(format!("{title} · {body}"));
            if self.config.notifications == Notifications::System {
                if crate::desktop::remote_owner(&host) {
                    self.desktop.submit(desktop, Instant::now());
                }
            } else {
                self.send_notification(&title, &body);
            }
        }
    }

    /// The keepers' sessions, here and on every machine known.
    pub(super) fn keeper_places(&self, places: &Places) -> Vec<Place> {
        self.places_where(places, self.keeper, |info| info.keeper)
    }

    /// The sessions marked "later at the computer", here and on every
    /// machine known.
    pub(super) fn later_places(&self, places: &Places) -> Vec<Place> {
        self.places_where(places, self.later.is_some(), |info| info.later.is_some())
    }

    /// The sessions, here and on every machine known, that are `marked`:
    /// this one when `own` says so.
    fn places_where(
        &self,
        places: &Places,
        own: bool,
        marked: impl Fn(&protocol::SessionInfo) -> bool,
    ) -> Vec<Place> {
        let mut found = Vec::new();
        if own {
            found.push(Place {
                host: None,
                name: protocol::session_name(),
                ..Default::default()
            });
        }
        let infos =
            places
                .local
                .iter()
                .map(|info| (None, info))
                .chain(places.hosts.iter().flat_map(|(host, sessions)| {
                    sessions
                        .iter()
                        .flatten()
                        .map(move |info| (Some(host.clone()), info))
                }));
        let origin = self.origin.iter().flat_map(|origin| {
            origin
                .infos
                .iter()
                .map(move |info| (Some(origin.host.clone()), info))
        });
        for (host, info) in infos.chain(origin) {
            if marked(info) {
                found.push(Place {
                    host,
                    name: info.name.clone(),
                    ..Default::default()
                });
            }
        }
        found
    }

    /// The session an address names, as a place in the lists here, also on
    /// another machine; see `by_place_from`.
    pub(super) fn by_place(&self, by: &str, host: Option<&str>) -> Option<Place> {
        let own = self.own_name();
        by_place_from(by, host, |m| {
            m == protocol::machine_name() || m == protocol::hostname() || m == own
        })
    }

    /// A machine's name for a line in a list: the host as the lists know
    /// it, or this machine as the user knows it.
    pub(super) fn machine_word(&self, host: Option<&str>) -> String {
        host.map_or_else(|| self.own_name(), str::to_owned)
    }

    /// `by laptop:imker/0`, without this machine's name when it is this
    /// one, and said to be gone when the orchestrator is not there any
    /// more.
    pub(super) fn by_label(by: &str, boss: &Boss) -> String {
        let short = by
            .strip_prefix(&format!("{}:", protocol::machine_name()))
            .unwrap_or(by);
        match boss {
            Boss::Gone => format!("by {short} — gone"),
            _ => format!("by {short}"),
        }
    }

    /// Looks `boss` up once per address, for a list that asks about the
    /// same orchestrator in every row and is drawn every frame.
    pub(super) fn boss_map<'a>(
        &self,
        addresses: impl Iterator<Item = &'a str>,
    ) -> HashMap<String, Boss> {
        let mut map: HashMap<String, Boss> = HashMap::new();
        for by in addresses {
            if !map.contains_key(by) {
                map.insert(by.to_owned(), self.boss(by));
            }
        }
        map
    }

    /// Whether the session that had `by` started it is still there.
    /// A session is never ended over this — the mark only says
    /// that nobody is waiting for its work any more.
    pub(super) fn boss(&self, by: &str) -> Boss {
        let Ok((machine, session, who)) = crate::cli::parse_address(by) else {
            return Boss::Unknown;
        };
        let place = Place {
            host: machine,
            name: session.unwrap_or_else(|| protocol::DEFAULT_SESSION.to_owned()),
            ..Default::default()
        };
        let named = |name: Option<String>| name.is_some_and(|name| name.eq_ignore_ascii_case(&who));
        // This session answers for itself: its panes are right here.
        if place.host.is_none() && place.name == protocol::session_name() {
            let here = who
                .parse::<PaneId>()
                .is_ok_and(|id| self.panes.contains_key(&id))
                || self
                    .panes
                    .values()
                    .any(|p| named(p.name.clone().or_else(|| p.program())));
            return if here {
                Boss::Running(place)
            } else {
                Boss::Gone
            };
        }
        match &place.host {
            // Nothing asked yet is not the same as nothing running.
            None if !self.places.lock_ok().polled => return Boss::Unknown,
            None => {}
            // A machine that does not answer keeps its sessions to itself.
            Some(host) => {
                let answers = self
                    .known_hosts_shared()
                    .iter()
                    .any(|(h, sessions)| h == host && sessions.is_ok())
                    || self
                        .origin
                        .as_ref()
                        .is_some_and(|o| o.host == *host && !o.infos.is_empty());
                if !answers {
                    return Boss::Unknown;
                }
            }
        }
        let there = self.with_session_info(&place, |info| {
            if info.dormant.is_some() {
                return false;
            }
            // Versions before list no panes at all: that the session runs
            // is everything they say, and it is enough not to call it gone.
            info.all_panes.is_empty()
                || info
                    .all_panes
                    .iter()
                    .any(|p| p.pane.to_string() == who || p.program.eq_ignore_ascii_case(&who))
        });
        if there == Some(true) {
            Boss::Running(place)
        } else {
            Boss::Gone
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Place;
    use super::by_place_from;

    /// Which session a `by` address means depends on who wrote it: an
    /// address without a machine is the writer's, one naming this machine
    /// is a session here.
    #[test]
    fn by_addresses_are_read_as_their_writer_meant_them() {
        let ours = |m: &str| m == "laptop";
        let place = |host: Option<&str>, name: &str| {
            Some(Place {
                host: host.map(str::to_owned),
                name: name.to_owned(),
                ..Default::default()
            })
        };
        let from = |by: &str, host: Option<&str>| by_place_from(by, host, ours);
        // A bee on workstation, started by the keeper here.
        assert_eq!(
            from("laptop:imker/0", Some("workstation")),
            place(None, "imker")
        );
        // Written there without a machine: one of workstation's sessions.
        assert_eq!(
            from("imker/0", Some("workstation")),
            place(Some("workstation"), "imker")
        );
        assert_eq!(
            from("workstation:imker/0", Some("workstation")),
            place(Some("workstation"), "imker")
        );
        // A session here working for one on another machine.
        assert_eq!(
            from("workstation:keeper/0", None),
            place(Some("workstation"), "keeper")
        );
        assert_eq!(from("laptop:imker/0", None), place(None, "imker"));
        // A third machine, as the lists know it.
        assert_eq!(
            from("third:keeper/0", Some("workstation")),
            place(Some("third"), "keeper")
        );
        // No session in it: nothing to sit under.
        assert_eq!(from("claude", None), None);
    }
}

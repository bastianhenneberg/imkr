use std::collections::{BTreeMap, HashMap};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::agent::AgentState;
use crate::layout::PaneId;
use crate::locks::Recover;
use crate::menu;
use crate::persist;
use crate::protocol::{self, Caps, Request, ServerMsg};
use crate::sidebar;
use crate::theme;

use super::{
    Action, App, Boss, Mode, PickerEntry, Place, Places, Prompt, PromptFor, SessionEntry,
    digit_char, list_key_char, root_hosts, tilde, tree_order,
};

/// What `Ctrl+B S` shows for a machine that runs no session yet, in place
/// of the stand-in's name.
const NEW_SESSION_ENTRY: &str = "+ new session…";

/// Whether `Ctrl+B S` hides a session as old until `o`: only one that is
/// not running. Every running session stays, however long its agents have
/// been quiet, as in the sidebar: one that vanished after 12 quiet
/// hours looked gone while it ran.
pub(super) fn is_old_session(current: bool, stand_in: bool, dormant: bool) -> bool {
    !current && !stand_in && dormant
}

/// Keyed by machine, name and, here, the entry's id: one of this
/// machine's name can be there several times. The other
/// machines' go by name, as their `imkr revive NAME` does.
type ArchiveKey = (Option<String>, String, Option<String>);

/// What a session's line needs besides its entry, see `App::session_item`.
struct SessionLook<'a> {
    bosses: &'a HashMap<String, Boss>,
    keepers: &'a [Place],
    /// Marked "later at the computer": ◷ before the name.
    later: &'a [Place],
    empty: &'a [Place],
}

/// The entry of a session another server listed in `infos`: its agents,
/// whether it sleeps, how long its agents are quiet and who had it
/// started, as the address stands.
fn listed_entry(infos: &[protocol::SessionInfo], place: Place, hint: String) -> SessionEntry {
    let info = infos.iter().find(|s| s.name == place.name);
    let agents = info.map_or_default(|s| s.agents.clone());
    // "stopped 21:57 · 0123456789ab · claude · 2 windows" for a session
    // that does not run: an archived one of the same name looks alike
    // otherwise (#1983).
    let dormant = info.and_then(|info| {
        let label = info.dormant_label()?;
        let saved = if info.saved.is_empty() {
            String::new()
        } else {
            format!(" · {}", info.saved)
        };
        Some(format!("{label}{saved} · {} windows", info.windows))
    });
    let quiet = info.and_then(protocol::SessionInfo::quiet_for);
    let by = info.map(|s| s.by.clone()).filter(|by| !by.is_empty());
    (place, hint, agents, dormant, quiet, by)
}

/// The archive of every machine of the hives: this one's, and the
/// others' as last fetched, so a machine that is off shows too.
/// The active hive first, then the other hives, then sessions ended
/// outside a hive; this machine first in each.
/// A keeper's folder (its bees, their reports) goes by the session's
/// name: renamed, the keeper takes it along, unless the new name has one
/// of its own already.
fn move_keeper_folder(from: &str, to: &str) {
    let (Ok(old), Ok(new)) = (crate::keeper::dir(from), crate::keeper::dir(to)) else {
        return;
    };
    if !old.is_dir() {
        return;
    }
    if new.exists() {
        eprintln!(
            "imkr: renamed to {to}: {} stays where it is, {} exists already",
            old.display(),
            new.display()
        );
        return;
    }
    if let Err(e) = std::fs::rename(&old, &new) {
        eprintln!(
            "imkr: cannot move {} to {}: {e}",
            old.display(),
            new.display()
        );
    }
}

/// Tells every other session of this machine that session `from` is now
/// called `to`, so that those started for one of its panes follow
/// (`Request::SessionRenamed`), and has the layouts kept of those not
/// running follow too (`persist::follow_rename`). In the background: a
/// session that hangs must not hold up this one's loop.
fn tell_renamed(from: &str, to: &str) {
    let (from, to) = (from.to_owned(), to.to_owned());
    thread::spawn(move || {
        persist::follow_rename(&from, &to, &protocol::sessions());
        for name in protocol::sessions().into_iter().filter(|name| *name != to) {
            let Ok(socket) = protocol::session_socket(&name) else {
                continue;
            };
            let request = Request::SessionRenamed {
                from: from.clone(),
                to: to.clone(),
            };
            // An older server does not know the request; its sessions keep
            // the old name, as before.
            let _ = crate::client::request_at(&socket, request);
        }
    });
}

fn archived_sessions() -> Vec<(Option<String>, persist::Archived)> {
    let replicas = persist::replicas();
    let mut archived: Vec<(Option<String>, persist::Archived)> = persist::archived()
        .into_iter()
        .map(|a| (None, a))
        .chain(replicas.into_iter().flat_map(|r| {
            r.sessions
                .into_iter()
                .map(move |a| (Some(r.host.clone()), a))
        }))
        .collect();
    let active = persist::active_hive();
    archived.sort_by_key(|(host, a)| {
        (
            a.hive != active,
            a.hive.is_none(),
            a.hive.clone(),
            host.is_some(),
            host.clone(),
        )
    });
    archived
}

/// The entries of the archive view: one per name, the one
/// `persist::revive` would bring back. `archive_of` gets the group of each.
fn archive_entries(
    places: &Places,
    archived: Vec<(Option<String>, persist::Archived)>,
    archive_of: &mut BTreeMap<ArchiveKey, String>,
) -> Vec<SessionEntry> {
    let mut entries = Vec::new();
    let runs = |host: &Option<String>, name: &str| match host {
        None => places.local.iter().any(|s| s.name == name),
        Some(host) => places.hosts.iter().any(|(h, sessions)| {
            h == host
                && sessions
                    .as_ref()
                    .is_ok_and(|s| s.iter().any(|s| s.name == name && s.dormant.is_none()))
        }),
    };
    let here = protocol::machine_name();
    for (host, entry) in archived {
        let id = host.is_none().then(|| entry.id());
        let key = (host.clone(), entry.name.clone(), id.clone());
        // Here one of a running session's name is still a session
        // of its own; it comes back under another name.
        if archive_of.contains_key(&key) || (host.is_some() && runs(&host, &entry.name)) {
            continue;
        }
        let day = protocol::chrono_like(entry.saved_at).unwrap_or_default();
        let hive = entry.hive.as_deref().unwrap_or("no hive");
        let summary = entry.summary();
        let machine = host.clone().unwrap_or_else(|| here.clone());
        archive_of.insert(key, format!("▣ {hive} · {machine}"));
        entries.push((
            Place {
                host,
                name: entry.name,
                archive: id,
            },
            String::new(),
            BTreeMap::new(),
            Some(if day.is_empty() {
                format!("archived · {summary}")
            } else {
                format!("archived {day} · {summary}")
            }),
            None,
            None,
        ));
    }
    entries
}

/// The `i`th line of the session list for a session that does not run.
fn dormant_session_item(
    i: usize,
    place: Place,
    hint: String,
    dormant: &str,
    by: Option<String>,
    depth: usize,
) -> (Place, menu::MenuItem) {
    let hint = if hint.is_empty() {
        format!("{dormant} · Enter brings it back")
    } else {
        format!("{dormant} · {hint}")
    };
    // Who it was started for, also while it is asleep.
    let hint = match by {
        Some(by) => format!("{hint} · by {by}"),
        None => hint,
    };
    let item = menu::MenuItem {
        key: list_key_char(i),
        title: format!("◌ {}{}", "  ".repeat(depth), place.name),
        hint,
        danger: false,
        apart: false,
        color: Some(theme::current().muted),
        group: None,
        marks: Vec::new(),
    };
    (place, item)
}

/// The session list from its grouped lines: running, then not running,
/// then the archive, keyed anew, and the entries that close it.
fn session_list(
    mut grouped: Vec<(Place, menu::MenuItem)>,
    hidden: usize,
    archive_view: bool,
    archived_count: usize,
) -> (Vec<Place>, Vec<menu::MenuItem>) {
    // Running, then not running, then the archive, which keeps its order.
    grouped.sort_by_key(|(_, item)| {
        let archived = item.group.as_deref().is_some_and(|g| g.starts_with('▣'));
        (item.title.starts_with('◌'), archived)
    });
    let (places, mut items): (Vec<Place>, Vec<menu::MenuItem>) = grouped
        .into_iter()
        .enumerate()
        .map(|(i, (place, mut item))| {
            item.key = list_key_char(i);
            (place, item)
        })
        .unzip();
    if hidden > 0 {
        items.push(menu::MenuItem {
            key: 'o',
            title: format!("{hidden} old hidden"),
            hint: "not running, Enter on one brings it back".into(),
            danger: false,
            apart: true,
            color: Some(theme::current().muted),
            group: None,
            marks: Vec::new(),
        });
    }
    if archive_view {
        if places.is_empty() {
            items.push(menu::MenuItem {
                key: ' ',
                title: "the archive is empty".into(),
                hint: "sessions come here once more than ten have ended".into(),
                danger: false,
                apart: true,
                color: Some(theme::current().muted),
                group: None,
                marks: Vec::new(),
            });
        }
        items.push(menu::MenuItem {
            key: 'a',
            title: "back to the sessions".into(),
            hint: String::new(),
            danger: false,
            apart: true,
            color: Some(theme::current().muted),
            group: None,
            marks: Vec::new(),
        });
        return (places, items);
    }
    items.push(menu::MenuItem {
        key: 'a',
        title: format!("archive ({archived_count})"),
        hint: "ended before the ten in `last`, by hive".into(),
        danger: false,
        apart: true,
        color: Some(theme::current().muted),
        group: None,
        marks: Vec::new(),
    });
    items.push(menu::MenuItem {
        key: 'n',
        title: "new session…".into(),
        hint: "`imkr -s NAME` does the same".into(),
        danger: false,
        apart: true,
        color: None,
        group: None,
        marks: Vec::new(),
    });
    (places, items)
}

/// The sessions in `places`, and the one asked, `own`, that the hive with
/// `machines` (`client::hive_hosts`) does not have, as the user reads them.
fn switch_ends(
    machines: &[(Option<String>, persist::HiveMachine)],
    own: &str,
    places: &Places,
) -> Vec<String> {
    let mine = machines.iter().filter(|(host, _)| host.is_none());
    let in_hive_here = |name: &str| {
        mine.clone()
            .any(|(_, m)| persist::of_hive(&m.sessions, name))
    };
    let mut ends = Vec::new();
    if !in_hive_here(own) {
        ends.push(format!("{own} (this one)"));
    }
    for session in places.local.iter().filter(|s| s.dormant.is_none()) {
        if !in_hive_here(&session.name) {
            ends.push(session.name.clone());
        }
    }
    for (host, machine) in machines {
        let listed = places.hosts.iter().find(|(h, _)| Some(h) == host.as_ref());
        let Some((host, Ok(running))) = listed else {
            continue;
        };
        for session in running.iter().filter(|s| s.dormant.is_none()) {
            if !persist::of_hive(&machine.sessions, &session.name) {
                ends.push(format!("{host}: {}", session.name));
            }
        }
    }
    ends
}

impl App {
    /// Every pane matching the picker's query: workspace, name, program,
    /// state and directory are searched, words in any order.
    pub(super) fn picker_entries(&self, query: &str) -> Vec<PickerEntry> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut all: Vec<(u8, PaneId)> = Vec::new();
        for n in self.workspaces() {
            if let Some(ws) = self.workspace_ref(n) {
                all.extend(ws.panes().into_iter().map(|id| (n, id)));
            }
        }
        all.into_iter()
            .filter_map(|(n, id)| {
                let pane = self.panes.get(&id)?;
                let program = pane.program().unwrap_or_default();
                let label = match &pane.name {
                    Some(name) => format!("{name} ({program})"),
                    None => program,
                };
                let dir = pane.cwd().map_or_default(|c| tilde(&c));
                let state = self.shown_state(id);
                let ws_name = self
                    .workspace_ref(n)
                    .and_then(|w| w.name.clone())
                    .unwrap_or_default();
                let haystack = format!(
                    "{n} {ws_name} {id} {label} {} {dir}",
                    state.map_or_default(AgentState::name)
                )
                .to_lowercase();
                words
                    .iter()
                    .all(|w| haystack.contains(w))
                    .then_some(PickerEntry {
                        pane: id,
                        workspace: n,
                        label,
                        state,
                        dir,
                    })
            })
            .collect()
    }

    /// The switcher's entries: every running session, then a new one.
    /// The session list: this machine's sessions, then those of every
    /// other machine known, and the client's own machine if it is another.
    pub(super) fn session_items(&self) -> (Vec<Place>, Vec<menu::MenuItem>) {
        let current = protocol::session_name();
        let places = self.places.lock_ok().clone();
        let mut entries = self.running_sessions(&places, &current);
        let empty = self.empty_machines(&mut entries);
        let hidden = self.hide_old_sessions(&mut entries, &current, &empty);
        let archived = archived_sessions();
        let archived_count = archived.len();
        let mut archive_of: BTreeMap<ArchiveKey, String> = BTreeMap::new();
        // The archive is a view of its own, only in the session list.
        let archive_view = self.show_archive && matches!(self.mode, Mode::Sessions(_));
        if archive_view {
            entries = archive_entries(&places, archived, &mut archive_of);
        }
        let keepers = self.keeper_places(&places);
        let (entries, bosses) = self.session_tree(entries, &keepers);
        // A worker from another machine is listed in its orchestrator's
        // group and names its own machine after its name.
        let groups = root_hosts(&entries, |(place, ..)| place.host.clone());
        let later = self.later_places(&places);
        let look = SessionLook {
            bosses: &bosses,
            keepers: &keepers,
            later: &later,
            empty: &empty,
        };
        let (places, items): (Vec<Place>, Vec<menu::MenuItem>) = entries
            .into_iter()
            .zip(groups.iter())
            .enumerate()
            .map(|(i, (entry, group))| self.session_item(i, entry, group.as_ref(), &look))
            .unzip();
        let grouped =
            self.group_sessions(places, items, groups, archive_view.then_some(&archive_of));
        session_list(grouped, hidden, archive_view, archived_count)
    }

    /// The sessions that run or sleep: this machine's, the running first,
    /// those of the machine the active client sits at, and those of every
    /// other machine known.
    fn running_sessions(&self, places: &Places, current: &str) -> Vec<SessionEntry> {
        let mut entries: Vec<SessionEntry> = Vec::new();
        let mut here: Vec<String> = places.local.iter().map(|s| s.name.clone()).collect();
        here.push(current.to_owned());
        // What runs first, then what can come back.
        let asleep = |name: &str| {
            places
                .local
                .iter()
                .any(|s| s.name == name && s.dormant.is_some())
        };
        here.sort_by(|a, b| (asleep(a), a).cmp(&(asleep(b), b)));
        let mut own = BTreeMap::new();
        for &id in self.panes.keys() {
            if let Some(state) = self.shown_state(id) {
                *own.entry(state.name().to_owned()).or_insert(0) += 1;
            }
        }
        let own_quiet = self.quiet_for();
        // This machine's sessions carry its name if the user is not at it.
        let here_label = self.machine_label(None);
        for name in here {
            let hint = match (&here_label, name == current) {
                (Some(machine), true) => format!("this session · {machine}"),
                (None, true) => "this session".to_owned(),
                (Some(machine), false) => machine.clone(),
                (None, false) => String::new(),
            };
            let place = Place {
                host: None,
                name,
                ..Default::default()
            };
            let entry = listed_entry(&places.local, place, hint);
            entries.push(if entry.0.name == current {
                // This server knows its own mark; the poll leaves it out.
                let (place, hint, _, dormant, _, _) = entry;
                (
                    place,
                    hint,
                    own.clone(),
                    dormant,
                    own_quiet,
                    self.by.clone(),
                )
            } else {
                entry
            });
        }
        // The machine the active client sits at, to go back to.
        if let Some(origin) = self.origin.clone() {
            for name in origin.sessions {
                let place = Place {
                    host: Some(origin.host.clone()),
                    name,
                    ..Default::default()
                };
                let hint = format!("⌂ {}", origin.host);
                entries.push(listed_entry(&origin.infos, place, hint));
            }
        }
        for (host, sessions) in &self.known_hosts() {
            for session in sessions.iter().flatten().filter(|s| !s.is_stand_in()) {
                let place = Place {
                    host: Some(host.clone()),
                    name: session.name.clone(),
                    ..Default::default()
                };
                let hint = format!("⇄ {host}");
                entries.push(listed_entry(std::slice::from_ref(session), place, hint));
            }
        }
        entries
    }

    /// Machines that run nothing, do not answer or were not reached yet:
    /// one entry each to start a session there, with why, never hidden
    /// as old. A machine with only closed sessions vanished otherwise.
    /// Returns the places of these entries.
    fn empty_machines(&self, entries: &mut Vec<SessionEntry>) -> Vec<Place> {
        let mut empty = Vec::new();
        for (host, why) in self.empty_hosts() {
            let place = Place {
                host: Some(host.clone()),
                name: protocol::DEFAULT_SESSION.to_owned(),
                ..Default::default()
            };
            empty.push(place.clone());
            if !entries.iter().any(|(p, ..)| *p == place) {
                let hint = format!("⇄ {host} · {why}");
                entries.push((place, hint, BTreeMap::new(), None, None, None));
            }
        }
        empty
    }

    /// Takes the old sessions out of `entries` if they are hidden, and
    /// returns how many the list says are hidden.
    fn hide_old_sessions(
        &self,
        entries: &mut Vec<SessionEntry>,
        current: &str,
        empty: &[Place],
    ) -> usize {
        let old: Vec<Place> = entries
            .iter()
            .filter(|(place, _, _, dormant, ..)| {
                let current = place.host.is_none() && place.name == current;
                is_old_session(current, empty.contains(place), dormant.is_some())
            })
            .map(|(place, ..)| place.clone())
            .collect();
        let hidden =
            if self.hide_old && !(self.show_archive && matches!(self.mode, Mode::Sessions(_))) {
                old.len()
            } else {
                0
            };
        if self.hide_old {
            entries.retain(|(place, ..)| !old.contains(place));
        }
        hidden
    }

    /// The entries in the order of the list, each with its depth: every
    /// session that was started for another goes right under it, and the
    /// bosses the entries name.
    fn session_tree(
        &self,
        mut entries: Vec<SessionEntry>,
        keepers: &[Place],
    ) -> (Vec<(SessionEntry, usize)>, HashMap<String, Boss>) {
        // Every session that was started for another goes right under it,
        // as long as both are the same machine's: the groups below are
        // per machine and have to stay in one piece.
        // What does not run orchestrates nobody and sits under nobody: the
        // marker in the key makes a dormant session unmatchable, and the
        // sort below moves it into the group of its own either way.
        // Keepers first on their machine; the machines keep their
        // order, so each group stays in one piece.
        let mut machines: Vec<Option<String>> = Vec::new();
        for (place, ..) in &entries {
            if !machines.contains(&place.host) {
                machines.push(place.host.clone());
            }
        }
        entries.sort_by_key(|(place, _, _, dormant, ..)| {
            (
                machines.iter().position(|m| *m == place.host),
                dormant.is_some(),
                !keepers.contains(place),
            )
        });
        let bosses = self.boss_map(entries.iter().filter_map(|(.., by)| by.as_deref()));
        let entries: Vec<(SessionEntry, usize)> = tree_order(
            entries,
            |(place, _, _, dormant, ..)| {
                let asleep = if dormant.is_some() { "◌" } else { "" };
                (place.host.clone(), format!("{asleep}{}", place.name))
            },
            |(place, _, _, dormant, _, by)| {
                dormant.is_none().then_some(())?;
                let by = by.as_deref()?;
                // Its pane is gone: on its own, see `session_rows`.
                matches!(bosses.get(by), Some(Boss::Running(_))).then_some(())?;
                let found = self.by_place(by, place.host.as_deref())?;
                Some((found.host, found.name))
            },
            |(place, ..)| keepers.contains(place),
        );
        (entries, bosses)
    }

    /// The `i`th line of the session list, for an entry at its depth in
    /// the group of machine `group`.
    fn session_item(
        &self,
        i: usize,
        ((place, hint, agents, dormant, quiet, by), depth): (SessionEntry, usize),
        group: Option<&String>,
        look: &SessionLook,
    ) -> (Place, menu::MenuItem) {
        if let Some(dormant) = dormant {
            return dormant_session_item(i, place, hint, &dormant, by, depth);
        }
        // What its agents do, as the sidebar marks them: a dot per
        // agent in its state's colour.
        let info = protocol::SessionInfo {
            agents,
            ..Default::default()
        };
        let urgent = info.urgent().map(|(state, _)| state);
        let dots = if place.host.is_none() && place.name == protocol::session_name() {
            self.own_dots()
        } else {
            self.session_info(&place)
                .map_or_else(|| info.dots(), |found| found.dots())
        };
        let marks = sidebar::agent_dots(&dots);
        // How long its agents have been quiet: "2h ago".
        let mut counts = String::new();
        if let Some(quiet) = quiet.filter(|&q| q >= 60) {
            let ago = sidebar::age(Duration::from_secs(quiet));
            counts = format!("{ago} ago");
        }
        let hint = match (counts.is_empty(), hint.is_empty()) {
            (true, _) => hint,
            (false, true) => counts,
            (false, false) => format!("{counts} · {hint}"),
        };
        // Under its orchestrator the arrow says it; a session
        // whose orchestrator sits elsewhere or is gone says so.
        let by = by.filter(|_| depth == 0).map(|by| {
            let boss = look.bosses.get(&by).cloned().unwrap_or(Boss::Unknown);
            Self::by_label(&by, &boss)
        });
        let hint = match (by, hint.is_empty()) {
            (None, _) => hint,
            (Some(by), true) => by,
            (Some(by), false) => format!("{hint} · {by}"),
        };
        let under = "  ".repeat(depth);
        let arrow = if depth > 0 { "↳ " } else { "" };
        let elsewhere = if place.host.as_ref() == group {
            String::new()
        } else {
            format!(" · {}", self.machine_word(place.host.as_deref()))
        };
        let keeper = look.keepers.contains(&place);
        let mut arrow = if keeper {
            format!("{arrow}{} ", crate::keeper::MARK)
        } else {
            arrow.to_owned()
        };
        if look.later.contains(&place) {
            arrow = format!("{arrow}{} ", protocol::LATER_MARK);
        }
        // A machine that runs nothing has no session to name: the
        // entry is the way to start one there, not a "default"
        // that looks as if it had been made already.
        let shown = if look.empty.contains(&place) {
            NEW_SESSION_ENTRY.to_owned()
        } else {
            place.name.clone()
        };
        let item = menu::MenuItem {
            key: if i < 9 { digit_char(i + 1) } else { ' ' },
            title: match urgent {
                Some(state) => {
                    format!("{} {under}{arrow}{shown}{elsewhere}", state.symbol())
                }
                None => format!("  {under}{arrow}{shown}{elsewhere}"),
            },
            hint,
            danger: false,
            apart: false,
            color: urgent
                .and_then(|state| sidebar::state_style(state).fg)
                .or_else(|| keeper.then(|| theme::current().accent)),
            group: None,
            marks,
        };
        (place, item)
    }

    /// Grouped by machine under its name, which leaves the hints; what
    /// does not run is a group of its own at the end. In the archive view
    /// each entry goes in the group `archive_of` names for it.
    fn group_sessions(
        &self,
        places: Vec<Place>,
        items: Vec<menu::MenuItem>,
        groups: Vec<Option<String>>,
        archive_of: Option<&BTreeMap<ArchiveKey, String>>,
    ) -> Vec<(Place, menu::MenuItem)> {
        places
            .into_iter()
            .zip(items)
            .zip(groups)
            .map(|((place, mut item), group)| {
                let asleep = item.title.starts_with('◌');
                let machine = self.machine_label(group.as_deref());
                let archive = archive_of.and_then(|archive_of| {
                    archive_of
                        .get(&(
                            place.host.clone(),
                            place.name.clone(),
                            place.archive.clone(),
                        ))
                        .cloned()
                });
                if let Some(group) = archive {
                    item.group = Some(group);
                } else if asleep {
                    item.group = Some("◌ not running".into());
                } else if let Some(machine) = machine {
                    // Its own machine as well: a worker from another one
                    // names it in the title already.
                    let own = self.machine_label(place.host.as_deref());
                    for label in std::iter::once(&machine).chain(own.as_ref()) {
                        item.hint
                            .replace(&format!(" · {label}"), "")
                            .replace(label.as_str(), "")
                            .trim_start_matches(" · ")
                            .clone_into(&mut item.hint);
                    }
                    item.group = Some(machine);
                }
                (place, item)
            })
            .collect()
    }

    /// Where the user sits, as their client says: the active client's, if
    /// it tells everything, else that of a client that does. A client from
    /// before tells only session names and would make the sidebar poorer.
    pub(super) fn newest_origin(&self) -> Option<protocol::Origin> {
        let full = |o: &protocol::Origin| o.via.is_some();
        let active = self.active_caps().and_then(|caps| caps.origin);
        if active.as_ref().is_some_and(full) {
            return active;
        }
        self.clients
            .iter()
            .filter_map(|c| c.caps.origin.clone())
            .find(full)
            .or(active)
    }

    /// What the client whose input is handled now can do.
    pub(super) fn active_caps(&self) -> Option<Caps> {
        let client = match self.active {
            Some(id) => self.clients.iter().find(|c| c.id == id),
            None => None,
        };
        client.or(self.clients.first()).map(|c| c.caps.clone())
    }

    /// The hives menu's entries: every hive with its sessions and age.
    pub(super) fn hive_items(&self) -> (Vec<String>, Vec<menu::MenuItem>) {
        let infos = persist::hive_infos();
        let running = protocol::sessions();
        let active = persist::active_hive();
        let items = infos
            .iter()
            .enumerate()
            .map(|(i, info)| {
                let age = persist::now().saturating_sub(info.saved_at);
                let age = crate::sidebar::age(Duration::from_secs(age));
                let mut sessions: Vec<String> = info
                    .sessions
                    .iter()
                    .map(|s| {
                        if running.contains(s) {
                            format!("{s}●")
                        } else {
                            s.clone()
                        }
                    })
                    .collect();
                if !info.elsewhere.is_empty() {
                    sessions.push(format!("⇄ {}", info.elsewhere.join(", ")));
                }
                let auto = if info.name == persist::LAST {
                    " · ended sessions"
                } else {
                    ""
                };
                let title = if active.as_deref() == Some(info.name.as_str()) {
                    format!("{} ● active", info.name)
                } else {
                    info.name.clone()
                };
                menu::MenuItem {
                    key: digit_char((i + 1) % 10),
                    title,
                    hint: format!("{} · {age} ago{auto}", sessions.join(", ")),
                    danger: false,
                    apart: false,
                    color: None,
                    group: None,
                    marks: Vec::new(),
                }
            })
            .collect();
        (infos.into_iter().map(|i| i.name).collect(), items)
    }

    /// The session switcher: arrows or j/k choose, Enter or the digit
    /// switches, n starts a new session.
    pub(super) fn sessions_key(&mut self, key: KeyEvent, selected: usize) {
        let (places, items) = self.session_items();
        // Ending and renaming reach only the sessions on this machine.
        let names: Vec<String> = places
            .iter()
            .map(|p| match p.host {
                None => p.name.clone(),
                Some(_) => String::new(),
            })
            .collect();
        // The arrows stay on what runs: a new session takes n or a click.
        let count = items.iter().filter(|item| !item.apart).count().max(1);
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.show_archive = false;
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Sessions((selected + count - 1) % count);
                return;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Sessions((selected + 1) % count);
                return;
            }
            KeyCode::Enter => selected,
            KeyCode::Char('n') => names.len(),
            KeyCode::Char('o') => {
                self.hide_old = !self.hide_old;
                self.mode = Mode::Sessions(0);
                return;
            }
            KeyCode::Char('a') => {
                self.show_archive = !self.show_archive;
                self.mode = Mode::Sessions(0);
                return;
            }
            KeyCode::Char('x')
                if self.show_archive && places.get(selected).is_some_and(|p| p.host.is_some()) =>
            {
                if let Some(place) = places.get(selected) {
                    self.forget_elsewhere(place);
                }
                return;
            }
            KeyCode::Char('x') => {
                if let Some(name) = names.get(selected).filter(|n| !n.is_empty()) {
                    let place = Place {
                        host: None,
                        name: name.clone(),
                        ..Default::default()
                    };
                    let archived = !self.session_exists(&place)
                        && persist::archived().iter().any(|a| a.name == *name);
                    let asleep = self.dormant_of(&place).is_some() || archived;
                    self.confirm_target = Some(name.clone());
                    // In the archive: that entry, not every one of the name.
                    self.confirm_archive = places
                        .get(selected)
                        .filter(|_| self.show_archive)
                        .and_then(|p| p.archive.clone());
                    self.mode = Mode::Confirm(if asleep {
                        Action::ForgetSession
                    } else {
                        Action::EndSession
                    });
                }
                return;
            }
            KeyCode::Char('s') => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::SaveHive,
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
                return;
            }
            KeyCode::Char('h') => {
                self.mode = Mode::Hives(0);
                return;
            }
            // The flag ⚑ on or off, the list stays open.
            KeyCode::Char('f') if !self.show_archive => {
                if let Some(place) = places.get(selected).cloned() {
                    self.toggle_keeper(&place);
                    // Keepers come first: the selection goes along.
                    if let Some(i) = self.session_items().0.iter().position(|p| *p == place) {
                        self.mode = Mode::Sessions(i);
                    }
                }
                return;
            }
            // "Later at the computer" on or off, the list stays open.
            KeyCode::Char('l') if !self.show_archive => {
                if let Some(place) = places.get(selected).cloned() {
                    self.toggle_later(&place);
                }
                return;
            }
            KeyCode::Char('r') => {
                if let Some(name) = names.get(selected).filter(|n| !n.is_empty()) {
                    self.prompt = Some(Prompt {
                        purpose: PromptFor::RenameSession(name.clone()),
                        text: name.clone(),
                    });
                    self.mode = Mode::Prompt;
                }
                return;
            }
            KeyCode::Char(c) => match items.iter().position(|item| item.key == c) {
                Some(i) => i,
                None => return,
            },
            _ => return,
        };
        // In the archive only its entries are picked, nothing starts anew.
        let in_archive = self.show_archive;
        if in_archive && places.get(pick).is_none() {
            return;
        }
        self.mode = Mode::Normal;
        self.show_archive = false;
        match places.get(pick) {
            Some(place) if in_archive && place.host.is_some() => self.revive_elsewhere(place),
            Some(place) if place.host.is_none() && place.name == protocol::session_name() => {}
            // Nothing runs there: ask for a name, as `n` does, instead of
            // starting the stand-in's "default".
            Some(place)
                if place.name == protocol::DEFAULT_SESSION
                    && self
                        .empty_hosts()
                        .iter()
                        .any(|(host, _)| place.host.as_ref() == Some(host)) =>
            {
                self.ask_session_name(place.host.clone());
            }
            Some(place) => self.go_to(place),
            None if pick == places.len() => {
                self.new_session();
            }
            None => {}
        }
    }

    /// The hives menu: Enter or the digit brings a hive back, s saves the
    /// running sessions as a new one, u over the selected one, r renames,
    /// x deletes.
    pub(super) fn hives_key(&mut self, key: KeyEvent, selected: usize) {
        let (names, _) = self.hive_items();
        let count = names.len().max(1);
        let selected = selected.min(count - 1);
        let chosen = names.get(selected).cloned();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Normal,
            KeyCode::Up | KeyCode::Char('k') => {
                self.mode = Mode::Hives((selected + count - 1) % count);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.mode = Mode::Hives((selected + 1) % count);
            }
            KeyCode::Char('s') => {
                self.prompt = Some(Prompt {
                    purpose: PromptFor::SaveHive,
                    text: String::new(),
                });
                self.mode = Mode::Prompt;
            }
            KeyCode::Char('u') => {
                if let Some(name) = chosen {
                    self.confirm_target = Some(name);
                    self.mode = Mode::Confirm(Action::OverwriteHive);
                }
            }
            KeyCode::Char('r') => {
                if let Some(name) = chosen {
                    self.prompt = Some(Prompt {
                        purpose: PromptFor::RenameHive(name.clone()),
                        text: name,
                    });
                    self.mode = Mode::Prompt;
                }
            }
            KeyCode::Char('x') => {
                if let Some(name) = chosen {
                    self.confirm_target = Some(name);
                    self.mode = Mode::Confirm(Action::DeleteHive);
                }
            }
            KeyCode::Char('w') => {
                if let Some(name) = chosen {
                    self.confirm_list = self.hive_switch_ends(&name);
                    self.confirm_target = Some(name);
                    self.mode = Mode::Confirm(Action::SwitchHive);
                }
            }
            KeyCode::Enter => {
                if let Some(name) = chosen {
                    self.mode = Mode::Normal;
                    self.restore_hive(&name);
                }
            }
            KeyCode::Char(c) => {
                if let Some(i) = c.to_digit(10)
                    && let Some(name) = names.get((i as usize + 9) % 10)
                {
                    let name = name.clone();
                    self.mode = Mode::Normal;
                    self.restore_hive(&name);
                }
            }
            _ => {}
        }
    }

    /// What switching to hive `name` would end, as the session lists know
    /// it now: running sessions of its machines that it does not have. The
    /// switch itself asks the machines again.
    fn hive_switch_ends(&self, name: &str) -> Vec<String> {
        let Ok(Some(hive)) = persist::load_hive(name) else {
            return Vec::new();
        };
        let places = self.places.lock_ok().clone();
        let machines = crate::client::hive_hosts(hive, &[]);
        switch_ends(&machines, &protocol::session_name(), &places)
    }

    /// Switches to hive `name`: brings it back, ends what is not in it,
    /// this session last, on a thread that says how it went.
    pub(super) fn switch_hive(&mut self, name: &str) {
        let socket = self.socket.clone();
        let own = protocol::session_name();
        // This session's layout from here, as `save_hive` takes it.
        let layout = self.saved();
        let name = name.to_owned();
        self.flash = Some(format!("switching to hive {name}…"));
        thread::spawn(move || {
            let result = crate::client::hive_outsiders(&name, &[]).and_then(|outsiders| {
                let lines = crate::client::switch_hive(
                    &name,
                    &outsiders,
                    Some(&own),
                    Some((own.as_str(), layout)),
                    &[],
                )?;
                let ends_here = outsiders.iter().any(|(h, s)| h.is_none() && *s == own);
                Ok((lines, ends_here))
            });
            match result {
                Ok((lines, ends_here)) => {
                    let text = format!("hive {name}: {}", lines.join(" · "));
                    let _ = crate::client::request_at(&socket, Request::Flash { text });
                    // Its clients go on to a session of the hive.
                    if ends_here {
                        let _ = crate::client::kill_server_at(&socket);
                    }
                }
                Err(e) => {
                    let text = format!("not switched: {e:#}");
                    let _ = crate::client::request_at(&socket, Request::Flash { text });
                }
            }
        });
    }

    /// Brings hive `name` back on every machine in it, see
    /// `client::restore_hive`. Machines take a moment to answer, so it runs
    /// on a thread, which says how it went through the socket.
    pub(super) fn restore_hive(&mut self, name: &str) {
        let socket = self.socket.clone();
        let name = name.to_owned();
        self.flash = Some(format!("bringing back hive {name}…"));
        thread::spawn(move || {
            let text = match crate::client::restore_hive(&name, None, &[]) {
                Ok(lines) => format!("hive {name}: {}", lines.join(" · ")),
                Err(e) => format!("not restored: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Saves every running session as hive `name`, here and on every known
    /// machine, this one from memory: asking its own socket would wait on
    /// itself. Asking the other machines takes a moment, so it happens on
    /// a thread, which says how it went through the socket.
    pub(super) fn save_hive(&mut self, name: &str) {
        let own = (protocol::session_name(), self.saved());
        let socket = self.socket.clone();
        let name = name.to_owned();
        self.flash = Some(format!("saving hive {name}…"));
        thread::spawn(move || {
            let previous = persist::load_hive(&name).ok().flatten();
            let result = crate::client::snapshot_everywhere(
                Some((own.0.as_str(), own.1)),
                previous.as_ref(),
            )
            .and_then(|hive| {
                persist::write_hive(&name, &hive)?;
                // Every machine gets it, to bring back from anywhere.
                if name != persist::LAST {
                    crate::client::push_hive(&name, &hive);
                    persist::set_active_hive(Some(&name))?;
                }
                Ok(hive)
            });
            let text = match result {
                Ok(hive) => {
                    let elsewhere: usize = hive.machines.iter().map(|m| m.sessions.len()).sum();
                    format!(
                        "hive {name} saved: {} here, {elsewhere} on {} other machines",
                        hive.sessions.len(),
                        hive.machines.len()
                    )
                }
                Err(e) => format!("not saved: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Ends session `name`: this one like the quit menu does, another one
    /// through its socket. Either way it lands in the hive `last`.
    pub(super) fn end_session(&mut self, name: &str) {
        if name == protocol::session_name() {
            self.quit = true;
            return;
        }
        match protocol::session_socket(name) {
            Ok(socket) => {
                // Waiting for it to go would hold up this session's loop.
                thread::spawn(move || crate::client::kill_server_at(&socket));
                self.flash = Some(format!("session {name} ended, ^B H brings it back"));
            }
            Err(e) => self.flash = Some(format!("not ended: {e:#}")),
        }
    }

    /// Renames this session: its socket and saved state move to the new
    /// name, the old socket name stays as a link for the panes' hooks.
    pub(super) fn rename_session(&mut self, name: &str) -> std::result::Result<(), String> {
        if !protocol::valid_session_name(name) {
            return Err("session names use letters, digits, - and _".into());
        }
        if name == protocol::session_name() {
            return Ok(());
        }
        if std::env::var_os("IMKR_SOCKET").is_some() {
            return Err("a session on a socket from IMKR_SOCKET has no name to change".into());
        }
        // Before anything moves: the layout goes over what is there.
        persist::path_for(name).map_err(|e| format!("{e:#}"))?;
        let socket = protocol::session_socket(name).map_err(|e| e.to_string())?;
        if UnixStream::connect(&socket).is_ok() {
            return Err(format!("there is a session called {name} already"));
        }
        let old_name = protocol::session_name();
        let old = self.socket.clone();
        std::fs::rename(&old, &socket).map_err(|e| format!("cannot rename the socket: {e}"))?;
        let _ = std::fs::rename(old.with_extension("log"), socket.with_extension("log"));
        if std::os::unix::fs::symlink(&socket, &old).is_ok() {
            self.old_sockets.push(old);
        }
        protocol::set_session_name(name);
        self.socket = socket;
        let state = persist::path().ok();
        let from = self
            .state_path
            .take()
            .or_else(|| persist::own_over_kept(&old_name, &self.session_id));
        if let (Some(from), Some(to)) = (&from, &state) {
            // The history goes by the session id, it stays where it is.
            let _ = std::fs::rename(from, to);
        }
        self.state_path = state;
        self.last_saved.clear();
        move_keeper_folder(&old_name, name);
        tell_renamed(&old_name, name);
        Ok(())
    }

    /// Session `from` of this machine is now called `to`: when this session
    /// was started for one of its panes, it says so under the new name.
    pub(super) fn follow_rename(&mut self, from: &str, to: &str) {
        if let Some(by) = &self.by {
            self.by = Some(protocol::address_renamed(by, from, to));
        }
    }

    /// Asks the server of session `old` to be called `name`.
    pub(super) fn rename_other_session(&mut self, old: &str, name: &str) {
        let result = if old == protocol::session_name() {
            self.rename_session(name)
        } else {
            protocol::session_socket(old)
                .and_then(|socket| {
                    crate::client::request_at(
                        &socket,
                        Request::RenameSession {
                            name: name.to_owned(),
                        },
                    )
                })
                .map(|_| ())
                .map_err(|e| format!("{e:#}"))
        };
        self.flash = Some(match result {
            Ok(()) => format!("session {old} is now {name}"),
            Err(e) => format!("not renamed: {e}"),
        });
    }

    /// Opens the session list with this session selected.
    pub(super) fn open_sessions(&mut self) {
        self.show_archive = false;
        let current = protocol::session_name();
        let selected = self
            .session_items()
            .0
            .iter()
            .position(|p| p.host.is_none() && p.name == current)
            .unwrap_or(0);
        self.mode = Mode::Sessions(selected);
    }

    /// Brings back `place`, archived on another machine: there if it
    /// answers, else it asks whether to start it here.
    fn revive_elsewhere(&mut self, place: &Place) {
        let Some(host) = place.host.clone() else {
            return;
        };
        let answers = self
            .places
            .lock_ok()
            .hosts
            .iter()
            .any(|(h, sessions)| *h == host && sessions.is_ok());
        if !answers {
            self.confirm_target = Some(format!("{host}:{}", place.name));
            self.mode = Mode::Confirm(Action::StartArchivedHere);
            return;
        }
        let socket = self.socket.clone();
        let (name, target) = (place.name.clone(), place.target());
        self.flash = Some(format!("bringing {name} back on {host} …"));
        thread::spawn(move || {
            let request = match crate::client::remote_output(&host, &["revive", &name], "") {
                Ok(_) => {
                    let _ = persist::drop_from_replica(&host, &name);
                    Request::Go { target }
                }
                Err(e) => Request::Flash {
                    text: format!("{name} cannot come back on {host}: {e:#}"),
                },
            };
            let _ = crate::client::request_at(&socket, request);
        });
    }

    /// Starts here the archived session `host:name` of a machine that does
    /// not answer, from the layout kept of its archive.
    pub(super) fn start_archived_here(&mut self, target: &str) {
        let Some((host, name)) = target.split_once(':') else {
            return;
        };
        let entry = persist::replicas()
            .into_iter()
            .find(|r| r.host == host)
            .and_then(|r| r.sessions.into_iter().find(|a| a.name == name));
        let Some(entry) = entry else {
            self.flash = Some(format!("{name} is no longer in the archive of {host}"));
            return;
        };
        let here = Place {
            host: None,
            name: name.to_owned(),
            ..Default::default()
        };
        if self.session_exists(&here) || persist::archived().iter().any(|a| a.name == name) {
            self.flash = Some(format!("a session {name} is here already, rename it first"));
            return;
        }
        let socket = self.socket.clone();
        let (host, name) = (host.to_owned(), name.to_owned());
        self.flash = Some(format!("starting {name} here …"));
        thread::spawn(move || {
            let taken = entry.clone();
            let request = match crate::client::start_from(&name, entry.layout) {
                Ok(_) => {
                    // Its machine drops it from its archive once it answers.
                    let _ = persist::note_taken(&host, &taken);
                    let _ = persist::drop_from_replica(&host, &name);
                    Request::Go { target: name }
                }
                Err(e) => Request::Flash {
                    // Names the session and why, see `client::restore_sessions`.
                    text: format!("{e:#}"),
                },
            };
            let _ = crate::client::request_at(&socket, request);
        });
    }

    /// Forgets `place`, archived on another machine, there; that machine
    /// has to answer.
    fn forget_elsewhere(&mut self, place: &Place) {
        let Some(host) = place.host.clone() else {
            return;
        };
        let socket = self.socket.clone();
        let name = place.name.clone();
        self.flash = Some(format!("forgetting {name} on {host} …"));
        thread::spawn(move || {
            let text = match crate::client::remote_output(&host, &["forget", &name], "") {
                Ok(_) => {
                    let _ = persist::drop_from_replica(&host, &name);
                    format!("{name} forgotten on {host}")
                }
                Err(e) => format!("{name} stays: {host} does not answer ({e:#})"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// `f` in the session list: marks session `place` as a keeper's, or
    /// takes the mark off (`imkr keeper --mark|--unmark`); on another
    /// machine through ssh, in the background.
    fn toggle_keeper(&mut self, place: &Place) {
        let places = self.places.lock_ok().clone();
        let mark = !self.keeper_places(&places).contains(place);
        let said = move |name: &str| {
            if mark {
                format!("{} {name} is marked as a keeper", crate::keeper::MARK)
            } else {
                format!("{name} is no keeper any more")
            }
        };
        if self.dormant_of(place).is_some() {
            self.flash = Some(format!("{} does not run", place.name));
            return;
        }
        let Some(host) = place.host.clone() else {
            if place.name == protocol::session_name() {
                self.set_keeper(mark);
            } else {
                let sent = protocol::session_socket(&place.name)
                    .map_err(|e| format!("{e:#}"))
                    .and_then(|socket| {
                        crate::client::request_at(
                            &socket,
                            Request::Keeper {
                                mark,
                                spawned: false,
                            },
                        )
                        .map_err(|e| format!("{e:#}"))
                    });
                if let Err(e) = sent {
                    self.flash = Some(format!("{}: {e}", place.name));
                    return;
                }
                // Shown at once, not after the next look around.
                let mut places = self.places.lock_ok();
                if let Some(info) = Arc::make_mut(&mut places.local)
                    .iter_mut()
                    .find(|s| s.name == place.name)
                {
                    info.keeper = mark;
                }
            }
            self.flash = Some(said(&place.name));
            return;
        };
        let socket = self.socket.clone();
        let name = place.name.clone();
        let flag = if mark { "--mark" } else { "--unmark" };
        self.flash = Some(format!("{flag} {name} on {host} …"));
        thread::spawn(move || {
            let text = match crate::client::remote_output(&host, &["keeper", flag, &name], "") {
                Ok(_) => format!("{} on {host}", said(&name)),
                Err(e) => format!("{name} on {host}: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Marks this session as a keeper's, or takes the mark off, by hand:
    /// taken off, a bee started from here does not put it back.
    pub(super) fn set_keeper(&mut self, mark: bool) {
        self.keeper = mark;
        self.unmarked = !mark;
    }

    /// Marks the session at `place` "later at the computer", or takes the
    /// mark off: this one at once, another here through its socket, one on
    /// another machine through ssh, in the background.
    pub(super) fn toggle_later(&mut self, place: &Place) {
        let set = !self.later_places(&self.places.lock_ok()).contains(place);
        let said = move |name: &str| {
            if set {
                format!("{} {name}: later at the computer", protocol::LATER_MARK)
            } else {
                format!("{name} is not marked for later any more")
            }
        };
        if self.dormant_of(place).is_some() {
            self.flash = Some(format!("{} does not run", place.name));
            return;
        }
        let Some(host) = place.host.clone() else {
            let mark = set.then(|| protocol::Later {
                at: super::unix_now(),
                by: protocol::machine_name(),
            });
            if place.name == protocol::session_name() {
                self.later.clone_from(&mark);
            } else {
                let sent = protocol::session_socket(&place.name)
                    .map_err(|e| format!("{e:#}"))
                    .and_then(|socket| {
                        crate::client::request_at(&socket, Request::Later { set, by: None })
                            .map_err(|e| format!("{e:#}"))
                    });
                if let Err(e) = sent {
                    self.flash = Some(format!("{}: {e}", place.name));
                    return;
                }
            }
            // Shown at once, not after the next look around.
            let mut places = self.places.lock_ok();
            if let Some(info) = Arc::make_mut(&mut places.local)
                .iter_mut()
                .find(|s| s.name == place.name)
            {
                info.later = mark;
            }
            drop(places);
            self.flash = Some(said(&place.name));
            return;
        };
        let socket = self.socket.clone();
        let name = place.name.clone();
        self.flash = Some(format!("marking {name} on {host} …"));
        thread::spawn(move || {
            let mut args = vec!["-s", &name, "later"];
            if !set {
                args.push("--clear");
            }
            let text = match crate::client::remote_output(&host, &args, "") {
                Ok(_) => format!("{} on {host}", said(&name)),
                Err(e) => format!("{name} on {host}: {e:#}"),
            };
            let _ = crate::client::request_at(&socket, Request::Flash { text });
        });
    }

    /// Sends the active client to `place`, on this machine or another.
    pub(super) fn go_to(&mut self, place: &Place) {
        if let Some(id) = &place.archive {
            self.revive_archived(place, id);
            return;
        }
        if place.host.is_some() && !self.active_caps().is_some_and(|caps| caps.hosts) {
            self.flash =
                Some("this terminal's imkr is too old for other machines, reattach".into());
            return;
        }
        // One that ran before its name was refused (#2110).
        if place.host.is_none()
            && persist::kept_name(&place.name)
            && (self.dormant_of(place).is_some()
                || !self.session_exists(place)
                    && persist::archived().iter().any(|a| a.name == place.name))
        {
            match persist::rename_refused(&place.name) {
                Ok(name) => self.switch_session(
                    Place {
                        name,
                        ..place.clone()
                    }
                    .target(),
                ),
                Err(e) => self.flash = Some(format!("{} cannot come back: {e:#}", place.name)),
            }
            return;
        }
        // A session closed on purpose comes back from the hive `last` first,
        // an older one from the archive; a stopped one brings its layout
        // back by itself when it starts.
        let archived = place.host.is_none()
            && !self.session_exists(place)
            && persist::archived().iter().any(|a| a.name == place.name);
        if archived || self.dormant_of(place).as_deref() == Some("closed") {
            match place.host.clone() {
                None => {
                    if let Err(e) = persist::revive(&place.name) {
                        self.flash = Some(format!("{} cannot come back: {e:#}", place.name));
                        return;
                    }
                }
                Some(host) => {
                    let socket = self.socket.clone();
                    let (name, target) = (place.name.clone(), place.target());
                    self.flash = Some(format!("bringing {name} back on {host} …"));
                    thread::spawn(move || {
                        let request =
                            match crate::client::remote_output(&host, &["revive", &name], "") {
                                Ok(_) => Request::Go { target },
                                Err(e) => Request::Flash {
                                    text: format!("{name} cannot come back: {e:#}"),
                                },
                            };
                        let _ = crate::client::request_at(&socket, request);
                    });
                    return;
                }
            }
        }
        self.switch_session(place.target());
    }

    /// Brings the entry `id` of this machine's archive back and goes there:
    /// under its name, or with a number when a session has that name now —
    /// it never takes another's place.
    fn revive_archived(&mut self, place: &Place, id: &str) {
        let wanted = Place {
            archive: None,
            ..place.clone()
        };
        let name = self.free_session_name(&wanted);
        if let Err(e) = persist::revive_archived(id, &name) {
            self.flash = Some(format!("{} cannot come back: {e:#}", place.name));
            return;
        }
        if name != place.name {
            self.flash = Some(format!(
                "a session {} is here already: the archived one comes back as {name}",
                place.name
            ));
        }
        self.switch_session(name);
    }

    /// The session info of `place` as this server last heard of it.
    pub(super) fn session_info(&self, place: &Place) -> Option<protocol::SessionInfo> {
        self.with_session_info(place, Clone::clone)
    }

    /// `f` of the session info of `place`, without copying it: `boss`
    /// asks for every row of the sidebar.
    pub(super) fn with_session_info<R>(
        &self,
        place: &Place,
        f: impl FnOnce(&protocol::SessionInfo) -> R,
    ) -> Option<R> {
        fn find<'a>(
            infos: &'a [protocol::SessionInfo],
            name: &str,
        ) -> Option<&'a protocol::SessionInfo> {
            infos.iter().find(|s| s.name == name)
        }
        match &place.host {
            None => {
                // Not under the lock: `f` may want it.
                let local = Arc::clone(&self.places.lock_ok().local);
                find(&local, &place.name).map(f)
            }
            Some(host) => {
                if let Some(origin) = self.origin.as_ref().filter(|o| o.host == *host)
                    && let Some(info) = find(&origin.infos, &place.name)
                {
                    return Some(f(info));
                }
                let hosts = self.known_hosts_shared();
                let info = hosts
                    .iter()
                    .find(|(h, _)| h == host)
                    .and_then(|(_, sessions)| find(sessions.as_ref().ok()?, &place.name));
                info.map(f)
            }
        }
    }

    /// `stopped` or `closed` when session `place` does not run.
    pub(super) fn dormant_of(&self, place: &Place) -> Option<String> {
        self.session_info(place)?.dormant
    }

    /// Sends the active client on to session `name`; it starts it if
    /// needed. The other clients stay.
    pub(super) fn switch_session(&mut self, name: String) {
        let Some(id) = self.active else {
            return;
        };
        if let Some(mut client) = self.take_client(id) {
            client.say_goodbye(&ServerMsg::Switch(name));
            self.fit_screen(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_old_session;
    use crate::app::App;
    use crate::protocol;

    /// A layout with one pane, `agent` in it, saved under `id`.
    fn layout(id: &str, agent: Option<&str>) -> crate::persist::Saved {
        let pane = crate::persist::SavedPane {
            agent: agent.map(str::to_owned),
            ..Default::default()
        };
        let mut saved = crate::persist::Saved::new(
            1,
            std::collections::BTreeMap::from([(1, crate::workspace::Workspace::new(0))]),
            std::collections::BTreeMap::from([(0, pane)]),
        );
        saved.id = Some(id.to_owned());
        saved
    }

    /// #1983: a closed session of a name and an archived one of the same
    /// name looked alike in `Ctrl+B S`; the shell-only one was opened and
    /// the one with Claude stayed in the archive. Each says its id and
    /// whether an agent comes back with it.
    #[test]
    fn closed_and_archived_rows_of_one_name_say_their_id_and_agents() {
        let closed = protocol::SessionInfo {
            name: "umstellung".into(),
            windows: 1,
            dormant: Some("closed".into()),
            saved: layout("b4aca4b00da2", None).summary(),
            ..Default::default()
        };
        let place = super::Place {
            name: "umstellung".into(),
            ..Default::default()
        };
        let (.., dormant, _, _) = super::listed_entry(&[closed], place, String::new());
        assert_eq!(
            dormant.as_deref(),
            Some("closed · b4aca4b00da2 · shell only · 1 windows")
        );

        let archived = crate::persist::Archived {
            name: "umstellung".into(),
            hive: None,
            saved_at: 0,
            layout: layout("92a9fe743266", Some("claude")),
        };
        let mut groups = std::collections::BTreeMap::new();
        let entries = super::archive_entries(
            &super::Places::default(),
            vec![(None, archived)],
            &mut groups,
        );
        let (_, _, _, said, ..) = &entries[0];
        assert_eq!(said.as_deref(), Some("archived · 92a9fe743266 · claude"));
    }

    /// A session started for a pane of rusty-claw follows it when it is
    /// renamed, twice; one started for another session or machine stays.
    #[test]
    fn a_session_started_for_a_pane_follows_its_renames() {
        let here = protocol::machine_name();
        let (mut app, _rx) = App::for_test();
        app.by = Some(format!("{here}:rusty-claw/0"));
        app.follow_rename("rusty-claw", "rusty-nanoclaw");
        app.follow_rename("rusty-nanoclaw", "nanobee");
        assert_eq!(app.by, Some(format!("{here}:nanobee/0")));
        app.follow_rename("imkr", "other");
        assert_eq!(app.by, Some(format!("{here}:nanobee/0")));
        app.by = Some("elsewhere-not-here:nanobee/0".into());
        app.follow_rename("nanobee", "renamed");
        assert_eq!(app.by.as_deref(), Some("elsewhere-not-here:nanobee/0"));
        app.by = None;
        app.follow_rename("nanobee", "renamed");
        assert_eq!(app.by, None);
    }

    /// The machine is asked by the name it has here, whatever the hive calls
    /// it: the switch ended its sessions and the question did not say so.
    #[test]
    fn a_switch_names_what_it_ends_on_a_machine_the_hive_calls_otherwise() {
        let running = |name: &str| protocol::SessionInfo {
            name: name.into(),
            ..protocol::SessionInfo::default()
        };
        let places = super::Places {
            local: vec![running("here-too")].into(),
            hosts: vec![("desktop".to_owned(), Ok(vec![running("work")]))].into(),
            ..super::Places::default()
        };
        let desk = super::persist::HiveMachine {
            name: "desk".into(),
            ..super::persist::HiveMachine::default()
        };
        let machines = [
            (None, super::persist::HiveMachine::default()),
            (Some("desktop".into()), desk),
        ];
        assert_eq!(
            super::switch_ends(&machines, "own", &places),
            ["own (this one)", "here-too", "desktop: work"]
        );
    }

    /// `contacts` came back as `contacts-2`, its name being refused: a switch
    /// keeps that one, here and elsewhere. A number behind any other name is
    /// another session.
    #[test]
    fn a_switch_keeps_what_came_back_with_a_number() {
        let running = |names: &[&str]| -> Vec<protocol::SessionInfo> {
            let info = |name: &&str| protocol::SessionInfo {
                name: (*name).into(),
                ..protocol::SessionInfo::default()
            };
            names.iter().map(info).collect()
        };
        let run = ["contacts-2", "contacts-old", "web", "web-2"];
        let places = super::Places {
            local: running(&run).into(),
            hosts: vec![("desktop".to_owned(), Ok(running(&run)))].into(),
            ..super::Places::default()
        };
        let has = |name: &str| {
            let session = crate::persist::HiveSession {
                saved_at: 0,
                layout: layout("a", None),
            };
            (name.to_owned(), session)
        };
        let machine = super::persist::HiveMachine {
            sessions: [has("contacts"), has("web")].into(),
            ..super::persist::HiveMachine::default()
        };
        let machines = [(None, machine.clone()), (Some("desktop".into()), machine)];
        assert_eq!(
            super::switch_ends(&machines, "contacts-3", &places),
            [
                "contacts-old",
                "web-2",
                "desktop: contacts-old",
                "desktop: web-2"
            ]
        );
    }

    #[test]
    fn only_sessions_not_running_are_old() {
        // Running, its agents quiet for days: stays.
        assert!(!is_old_session(false, false, false));
        // Not running: hidden until `o`.
        assert!(is_old_session(false, false, true));
        // The session you are in, and a machine without one yet, never.
        assert!(!is_old_session(true, false, true));
        assert!(!is_old_session(false, true, true));
    }
}

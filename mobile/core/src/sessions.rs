//! The session list as imkr's sidebar shows it (`src/app/sidebar_view.rs`
//! `session_rows`, `src/app/mod.rs` `tree_order`): grouped by machine,
//! keepers first and always at the root, every other session started for
//! another right under it, and what does not run apart. Both apps draw this as it comes.

/// An agent's state, as imkr names it (`src/agent.rs` `AgentState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AgentState {
    Working,
    /// Its turn is over, but a job of its own still runs in the
    /// background; it goes on by itself when it ends. Not done, and
    /// nothing for the user to do.
    Background,
    /// Waits for an answer from the user.
    Blocked,
    Idle,
    /// Finished, not seen yet.
    Done,
    Failed,
}

impl AgentState {
    /// The state `name` names, `None` for a pane without an agent.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "working" => Some(Self::Working),
            "blocked" => Some(Self::Blocked),
            "idle" => Some(Self::Idle),
            "done" => Some(Self::Done),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    /// Where a session's agents come in its dots: waiting for the user
    /// first, then failed, still working, waiting in the background,
    /// finished, idle (`src/protocol.rs` `SESSION_ORDER`).
    fn rank(self) -> u8 {
        match self {
            Self::Blocked => 0,
            Self::Failed => 1,
            Self::Working => 2,
            Self::Background => 3,
            Self::Done => 4,
            Self::Idle => 5,
        }
    }
}

/// A machine and its sessions, as one group of the list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Machine {
    /// The name `State::hosts` knows it by, `None` for the machine asked.
    pub host: Option<String>,
    /// The name to show.
    pub name: String,
    /// Why its sessions are unknown (`offline`): it did not answer.
    pub problem: Option<String>,
    /// What runs, in the sidebar's order: keepers first, each session
    /// started for another right under it (`Session::depth`), workers from
    /// other machines under their keeper here.
    pub sessions: Vec<Session>,
    /// What is stopped or closed and can come back, by name.
    pub closed: Vec<Session>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Session {
    /// The machine it runs on, as `Machine::host`: to open its panes.
    pub host: Option<String>,
    pub name: String,
    /// Not running: `stopped` (with the machine, or a crash) or `closed`.
    pub dormant: Option<String>,
    /// A keeper's session: ⚑ before its name.
    pub keeper: bool,
    /// Marked "later at the computer", and when and from where; `None`
    /// also from an imkr too old to know the mark.
    pub later: Option<LaterMark>,
    /// Its open questions to the user: `?N` before its name.
    pub questions: u32,
    /// How far under the session that started it: 0 for one of its own,
    /// at most 3.
    pub depth: u8,
    /// Its own machine, when it sits in the group of another: a worker
    /// under a keeper elsewhere.
    pub elsewhere: Option<String>,
    /// Who had it started (`by laptop:imker/0`, `… — gone`), when that
    /// session is not right above it.
    pub by: Option<String>,
    /// A dot per agent, those that need the user first.
    pub dots: Vec<AgentDot>,
    pub panes: Vec<Pane>,
}

/// A session marked "later at the computer": something there waits for the
/// user, who would rather do it at a keyboard. It stays until taken off.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LaterMark {
    /// Seconds since 1970.
    pub at: u64,
    /// Where it was set: a device's name, or a machine's.
    pub by: String,
}

/// An agent of a session, for the dots after its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct AgentDot {
    pub state: AgentState,
    /// Its window's number.
    pub window: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Pane {
    pub id: u64,
    /// The program in it, e.g. `claude`, or the shell.
    pub program: String,
    /// Its window's number.
    pub window: u8,
    /// Its window's name, else its directory's.
    pub dir: String,
    /// The agent's state, `None` for a pane without an agent.
    pub agent: Option<AgentState>,
    /// Seconds in this state.
    pub since: u64,
    /// What it says it does.
    pub title: String,
    /// Where it sits in its window, to draw the window's layout small;
    /// `None` from an older imkr, which does not send it.
    pub rect: Option<PaneRect>,
    /// The notes on its notepad not handed to its agent yet; 0 from an
    /// older imkr.
    pub notes: u32,
}

/// A pane's place in its window, in the cells of the screen the session is
/// drawn on: from the window's top left, `w` wide and `h` high. Floating
/// panes come after the tiled ones of their window, over them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PaneRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// A machine as `/api/state` lists it, before it is arranged.
pub(crate) struct Listed {
    pub host: Option<String>,
    pub problem: Option<String>,
    pub sessions: Vec<Found>,
}

/// A session as `/api/state` lists it.
pub(crate) struct Found {
    pub name: String,
    pub dormant: Option<String>,
    /// How many panes it has: none for the stand-in of a machine where
    /// nothing runs (`SessionInfo::is_stand_in`).
    pub pane_count: usize,
    /// Who had it started, as an address (`laptop:imker/0`).
    pub by: String,
    pub keeper: bool,
    pub later: Option<LaterMark>,
    pub questions: u32,
    pub panes: Vec<Pane>,
}

/// Deeper than this, an indent would only eat width (as in the sidebar).
const MAX_DEPTH: u8 = 3;

/// The groups of the list: the machine asked (`machine`) first, then the
/// others in the order they came.
pub(crate) fn arrange(machine: &str, listed: Vec<Listed>) -> Vec<Machine> {
    let mut groups: Vec<Machine> = Vec::new();
    let mut running: Vec<Session> = Vec::new();
    let mut by: Vec<String> = Vec::new();
    // Which machines answered: an orchestrator missing on one of them is
    // gone, on one that did not answer only unknown.
    let mut answered: Vec<Option<String>> = Vec::new();
    for mut found in listed {
        if found.problem.is_none() {
            answered.push(found.host.clone());
        }
        // What runs first, keepers on top, as the sidebar sorts.
        found
            .sessions
            .sort_by(|a, b| (!a.keeper, &a.name).cmp(&(!b.keeper, &b.name)));
        let mut closed = Vec::new();
        for session in found.sessions {
            let dormant = session.dormant.is_some();
            if !dormant && session.pane_count == 0 {
                continue;
            }
            let row = Session {
                host: found.host.clone(),
                dots: dots(&session.panes),
                name: session.name,
                dormant: session.dormant,
                keeper: session.keeper,
                later: session.later,
                questions: session.questions,
                depth: 0,
                elsewhere: None,
                by: None,
                panes: session.panes,
            };
            if dormant {
                closed.push(row);
            } else {
                running.push(row);
                by.push(session.by);
            }
        }
        closed.sort_by(|a, b| a.name.cmp(&b.name));
        groups.push(Machine {
            name: found.host.clone().unwrap_or_else(|| machine.to_owned()),
            host: found.host,
            problem: found.problem,
            sessions: Vec::new(),
            closed,
        });
    }
    let bosses: Vec<Option<(Option<String>, String)>> = running
        .iter()
        .zip(&by)
        .map(|(row, by)| boss_place(by, row.host.as_deref(), machine))
        .collect();
    // Who started each, if it runs; it is the parent but of a keeper,
    // which heads its own tree, also one another keeper started.
    let found: Vec<Option<usize>> = bosses
        .iter()
        .enumerate()
        .map(|(i, boss)| {
            let (host, name) = boss.as_ref()?;
            running
                .iter()
                .position(|r| r.host == *host && r.name == *name)
                .filter(|&p| p != i)
        })
        .collect();
    let parent: Vec<Option<usize>> = found
        .iter()
        .zip(&running)
        .map(|(boss, row)| boss.filter(|_| !row.keeper))
        .collect();
    let mut root: Option<String> = None;
    let mut taken: Vec<Option<Session>> = running.into_iter().map(Some).collect();
    for (i, depth) in tree_order(&parent) {
        let Some(mut row) = taken[i].take() else {
            continue;
        };
        if depth == 0 {
            root.clone_from(&row.host);
        }
        row.depth = depth;
        if row.host != root {
            row.elsewhere = Some(row.host.clone().unwrap_or_else(|| machine.to_owned()));
        }
        if depth == 0 && !by[i].is_empty() {
            let gone = found[i].is_none()
                && bosses[i]
                    .as_ref()
                    .is_some_and(|(host, _)| answered.contains(host));
            row.by = Some(by_label(&by[i], machine, gone));
        }
        if let Some(group) = groups.iter_mut().find(|g| g.host == root) {
            group.sessions.push(row);
        }
    }
    groups
}

/// The session an address names, as (machine, session): `host` is the
/// machine of whoever wrote it — an address without one means that
/// machine, and `machine` is the one asked (`src/app/places.rs`
/// `by_place_from`).
fn boss_place(by: &str, host: Option<&str>, machine: &str) -> Option<(Option<String>, String)> {
    let by = by.rsplit_once('@').map_or(by, |(_, at)| at);
    let (written, rest) = match by.split_once(':') {
        Some((m, rest)) => (Some(m), rest),
        None => (None, by),
    };
    let (session, pane) = rest.split_once('/')?;
    if session.is_empty() || pane.is_empty() {
        return None;
    }
    let place = match written {
        None => host.map(str::to_owned),
        Some(m) if host == Some(m) => Some(m.to_owned()),
        Some(m) if m == machine => None,
        Some(m) => Some(m.to_owned()),
    };
    Some((place, session.to_owned()))
}

/// What the line under a session says about who started it
/// (`src/app/places.rs` `by_label`).
fn by_label(by: &str, machine: &str, gone: bool) -> String {
    let short = by.strip_prefix(&format!("{machine}:")).unwrap_or(by);
    if gone {
        format!("by {short} — gone")
    } else {
        format!("by {short}")
    }
}

/// Each item with its depth, every one right after the one it works for
/// and in its own order otherwise; those in a circle come last
/// (`src/app/mod.rs` `tree_order`).
fn tree_order(parent: &[Option<usize>]) -> Vec<(usize, u8)> {
    let mut order = Vec::with_capacity(parent.len());
    let mut done = vec![false; parent.len()];
    for root in 0..parent.len() {
        if parent[root].is_some() {
            continue;
        }
        let mut stack = vec![(root, 0u8)];
        while let Some((i, depth)) = stack.pop() {
            if done[i] {
                continue;
            }
            done[i] = true;
            order.push((i, depth));
            // Reversed, so that popping gives them back in their order.
            for kid in (0..parent.len()).rev().filter(|&k| parent[k] == Some(i)) {
                stack.push((kid, (depth + 1).min(MAX_DEPTH)));
            }
        }
    }
    order.extend(
        done.iter()
            .enumerate()
            .filter(|(_, done)| !**done)
            .map(|(i, _)| (i, 0)),
    );
    order
}

/// A dot per agent: in the order of `AgentState::rank`, then by window.
fn dots(panes: &[Pane]) -> Vec<AgentDot> {
    let mut dots: Vec<AgentDot> = panes
        .iter()
        .filter_map(|p| {
            Some(AgentDot {
                state: p.agent?,
                window: p.window,
            })
        })
        .collect();
    dots.sort_by_key(|d| (d.state.rank(), d.window));
    dots
}

/// A pane's agent state as `/api/state` names it: one waiting in the
/// background comes as `working` with `background` set (`src/protocol.rs`
/// `AgentInfo`), so that apps from before show it working.
pub(crate) fn agent(name: &str, background: bool) -> Option<AgentState> {
    match AgentState::from_name(name)? {
        AgentState::Working if background => Some(AgentState::Background),
        state => Some(state),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pane with an agent in `state`, as imkr names it; `background`
    /// as it comes over the wire, working with the flag.
    fn pane(id: u64, window: u8, state: &str) -> Pane {
        let background = state == "background";
        let state = if background { "working" } else { state };
        Pane {
            id,
            program: "claude".into(),
            window,
            dir: "imkr".into(),
            agent: agent(state, background),
            since: 0,
            title: String::new(),
            rect: None,
            notes: 0,
        }
    }

    fn found(name: &str, by: &str) -> Found {
        Found {
            name: name.into(),
            dormant: None,
            pane_count: 1,
            by: by.into(),
            keeper: false,
            later: None,
            questions: 0,
            panes: Vec::new(),
        }
    }

    fn keeper(name: &str) -> Found {
        Found {
            keeper: true,
            ..found(name, "")
        }
    }

    fn closed(name: &str) -> Found {
        Found {
            dormant: Some("closed".into()),
            ..found(name, "")
        }
    }

    fn here(sessions: Vec<Found>) -> Listed {
        Listed {
            host: None,
            problem: None,
            sessions,
        }
    }

    fn host(name: &str, sessions: Vec<Found>) -> Listed {
        Listed {
            host: Some(name.into()),
            problem: None,
            sessions,
        }
    }

    /// (name, depth) of each running session of a group.
    fn rows(group: &Machine) -> Vec<(&str, u8)> {
        group
            .sessions
            .iter()
            .map(|s| (s.name.as_str(), s.depth))
            .collect()
    }

    #[test]
    fn keepers_come_first_and_bees_sit_under_their_keeper() {
        let groups = arrange(
            "codingmachine",
            vec![here(vec![
                found("android4-design", "codingmachine:imkr/0"),
                found("apple", ""),
                keeper("imkr"),
                found("android4-review", "imkr/0"),
                found("sub", "codingmachine:android4-design/1"),
            ])],
        );
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "codingmachine");
        assert_eq!(
            rows(&groups[0]),
            [
                ("imkr", 0),
                ("android4-design", 1),
                ("sub", 2),
                ("android4-review", 1),
                ("apple", 0),
            ]
        );
        // Under its keeper the tree says who started it; no line for it.
        assert!(groups[0].sessions.iter().all(|s| s.by.is_none()));
        assert!(groups[0].sessions[0].keeper);
    }

    /// Measured on codingmachine: the keeper laravel-rust-starter, started
    /// by the keeper laravel-rust, hung under it. A keeper heads its own
    /// tree with its bees, and the line under it says who started it.
    #[test]
    fn a_keeper_started_by_a_keeper_is_a_root() {
        let groups = arrange(
            "codingmachine",
            vec![here(vec![
                keeper("laravel-rust"),
                Found {
                    keeper: true,
                    ..found("laravel-rust-starter", "codingmachine:laravel-rust/0")
                },
                found("starter-docs", "codingmachine:laravel-rust-starter/0"),
                found("site", "laravel-rust/0"),
            ])],
        );
        assert_eq!(
            rows(&groups[0]),
            [
                ("laravel-rust", 0),
                ("site", 1),
                ("laravel-rust-starter", 0),
                ("starter-docs", 1),
            ]
        );
        assert_eq!(
            groups[0].sessions[2].by.as_deref(),
            Some("by laravel-rust/0")
        );
    }

    #[test]
    fn a_bee_on_another_machine_sits_under_its_keeper_and_names_its_machine() {
        let groups = arrange(
            "codingmachine",
            vec![
                here(vec![keeper("imkr")]),
                host(
                    "laptop",
                    vec![found("site", "codingmachine:imkr/0"), found("own", "")],
                ),
            ],
        );
        assert_eq!(rows(&groups[0]), [("imkr", 0), ("site", 1)]);
        let bee = &groups[0].sessions[1];
        assert_eq!(bee.host.as_deref(), Some("laptop"));
        assert_eq!(bee.elsewhere.as_deref(), Some("laptop"));
        assert_eq!(rows(&groups[1]), [("own", 0)]);
        assert_eq!(groups[1].sessions[0].elsewhere, None);
    }

    #[test]
    fn a_bee_whose_keeper_is_not_listed_says_by_whom() {
        let groups = arrange(
            "codingmachine",
            vec![
                here(vec![found("orphan", "codingmachine:imkr/0")]),
                host("laptop", vec![found("far", "desktop:boss/0")]),
                Listed {
                    host: Some("desktop".into()),
                    problem: Some("offline".into()),
                    sessions: Vec::new(),
                },
            ],
        );
        // Its keeper's machine answered without it: gone.
        assert_eq!(
            groups[0].sessions[0].by.as_deref(),
            Some("by imkr/0 — gone")
        );
        // A machine that did not answer keeps its sessions to itself.
        assert_eq!(
            groups[1].sessions[0].by.as_deref(),
            Some("by desktop:boss/0")
        );
        assert_eq!(groups[2].problem.as_deref(), Some("offline"));
        assert_eq!(groups[2].sessions.len(), 0);
    }

    #[test]
    fn closed_sessions_go_apart_and_stand_ins_nowhere() {
        let stand_in = Found {
            pane_count: 0,
            ..found("main", "")
        };
        let groups = arrange(
            "codingmachine",
            vec![
                here(vec![closed("zeta"), found("live", ""), closed("alpha")]),
                host("desktop", vec![stand_in]),
            ],
        );
        assert_eq!(rows(&groups[0]), [("live", 0)]);
        let names: Vec<&str> = groups[0].closed.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["alpha", "zeta"]);
        assert!(groups[1].sessions.is_empty() && groups[1].closed.is_empty());
        assert_eq!(groups[1].problem, None);
    }

    #[test]
    fn sessions_in_a_circle_are_listed_all_the_same() {
        let groups = arrange("m", vec![here(vec![found("a", "b/0"), found("b", "a/0")])]);
        assert_eq!(rows(&groups[0]), [("a", 0), ("b", 0)]);
    }

    #[test]
    fn nesting_stops_at_three() {
        let groups = arrange(
            "m",
            vec![here(vec![
                keeper("k"),
                found("one", "k/0"),
                found("two", "one/0"),
                found("three", "two/0"),
                found("four", "three/0"),
            ])],
        );
        let depths: Vec<u8> = groups[0].sessions.iter().map(|s| s.depth).collect();
        assert_eq!(depths, [0, 1, 2, 3, 3]);
    }

    #[test]
    fn dots_put_who_needs_the_user_first() {
        let panes = [
            pane(1, 3, "idle"),
            pane(2, 1, "working"),
            pane(3, 2, "blocked"),
            pane(4, 1, "done"),
            pane(5, 4, "failed"),
            pane(6, 1, ""),
            pane(7, 5, "background"),
        ];
        let order: Vec<(AgentState, u8)> =
            dots(&panes).iter().map(|d| (d.state, d.window)).collect();
        assert_eq!(
            order,
            [
                (AgentState::Blocked, 2),
                (AgentState::Failed, 4),
                (AgentState::Working, 1),
                (AgentState::Background, 5),
                (AgentState::Done, 1),
                (AgentState::Idle, 3),
            ]
        );
    }

    #[test]
    fn states_are_read_by_imkrs_names() {
        for (name, state) in [
            ("working", AgentState::Working),
            ("blocked", AgentState::Blocked),
            ("idle", AgentState::Idle),
            ("done", AgentState::Done),
            ("failed", AgentState::Failed),
        ] {
            assert_eq!(agent(name, false), Some(state));
        }
        assert_eq!(agent("", false), None);
        assert_eq!(agent("waiting", false), None);
        // Waiting in the background comes as working with a flag, which
        // apps from before do not read: they show it working.
        assert_eq!(agent("working", true), Some(AgentState::Background));
        assert_eq!(agent("background", false), None);
        assert_eq!(agent("idle", true), Some(AgentState::Idle));
    }
}

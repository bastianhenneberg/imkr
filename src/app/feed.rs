//! The server's side of the machine's feed (`crate::feed`): reads it into
//! `Places` and, holding the lock, asks for every server of the machine.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::layout::PaneId;
use crate::locks::Recover;
use crate::persist;
use crate::protocol;

use super::lifecycle::{remote_change, sessions_in_hives, to_bring_back};
use super::{HostSessions, Places, RemoteAlert};
use crate::feed::{Feed, Found};

/// How often the one asking lists the sessions here, and the hosts.
/// Asked once for all, the sessions here can be asked more often than
/// the two seconds each server took for itself before: the sidebar
/// learns sooner than then although it reads them second hand.
const LOCAL_EVERY: Duration = Duration::from_secs(1);
const HOSTS_EVERY: Duration = Duration::from_secs(5);

/// How often hives saved on other machines are fetched, and the machines
/// of the VPN listed.
const HIVES_EVERY: Duration = Duration::from_secs(60);

/// How often messages from contacts through AI Brain are fetched.
const BRAIN_EVERY: Duration = Duration::from_secs(30);

/// How often the server asks AI Brain which of its events were ticked off
/// in the shared inbox. Its own interval and its own lock, next to
/// the contacts' fetch: the two ask different things and one may be off
/// while the other runs.
const BRAIN_READ_EVERY: Duration = Duration::from_secs(30);

/// How often every server looks whether `places.json` changed: one `stat`.
const READ_EVERY: Duration = Duration::from_millis(250);

/// How often every server looks at what is its own alone: its questions
/// and the phones that have `imkr remote` open.
const OWN_EVERY: Duration = Duration::from_secs(2);

/// Keeps `places` up to date from the machine's feed, and asks for the
/// machine when this server holds the lock, now or once the one holding
/// it ended. `hosts`: the hosts from the settings, which the asking server
/// asks with those `imkr --host` reached.
pub(super) fn watch_places(places: Arc<Mutex<Places>>, hosts: Arc<Mutex<Vec<String>>>) {
    let Ok(feed) = Feed::here() else {
        return;
    };
    // Before reading: what a server that ended left is gone first.
    if let Some(lock) = feed.try_lead() {
        ask_for_all(feed.clone(), lock, hosts);
    } else {
        let feed = feed.clone();
        let _ = thread::Builder::new()
            .name("places-wait".into())
            .spawn(move || {
                if let Some(lock) = feed.wait_to_lead() {
                    ask_for_all(feed, lock, hosts);
                }
            });
    }
    let _ = thread::Builder::new().name("places".into()).spawn(move || {
        let mut reader = Reader::default();
        let mut own_at: Option<Instant> = None;
        loop {
            reader.step(&feed, &places, crate::client::local_sessions);
            if own_at.is_none_or(|at| at.elapsed() >= OWN_EVERY) {
                own_at = Some(Instant::now());
                let remote_devices = crate::remote::connected();
                let own_questions = crate::question::open_count(&protocol::session_name());
                let mut places = places.lock_ok();
                places.remote_devices = remote_devices;
                places.own_questions = own_questions;
            }
            thread::sleep(READ_EVERY);
        }
    });
}

/// A server's look at the feed, kept between rounds.
#[derive(Default)]
struct Reader {
    /// The file as last looked at, and what the feed was then.
    seen: crate::seen::Contents,
    last: Option<Found>,
    /// What changes what counts of `last`: whether the one asking keeps
    /// up with the sessions here, whether the hosts are old.
    counted: Option<(bool, bool)>,
    /// When this server listed the sessions here itself, the one asking
    /// hanging.
    listed_at: Option<Instant>,
    /// The state each agent elsewhere was last seen in.
    states: HashMap<(String, String, PaneId), String>,
}

impl Reader {
    /// Takes what changed in `feed` into `places`. While the one asking
    /// hangs, lists the sessions here itself (`list`), every `OWN_EVERY`.
    fn step(
        &mut self,
        feed: &Feed,
        places: &Mutex<Places>,
        list: impl FnOnce() -> Vec<protocol::SessionInfo>,
    ) {
        let own = protocol::session_name();
        let now = crate::feed::unix_now();
        let local_fresh = feed.local_fresh();
        let mut changed = false;
        if let Some(found) = feed.changed(&mut self.seen) {
            self.last = Some(found);
            changed = true;
        }
        if let Some(last) = &self.last {
            let counted = (local_fresh, last.hosts_stale(now));
            if changed || self.counted != Some(counted) {
                self.counted = Some(counted);
                let found = last.clone().counting(local_fresh, now);
                take_in(&mut places.lock_ok(), &found, &own, &mut self.states);
            }
        }
        if !local_fresh && self.listed_at.is_none_or(|at| at.elapsed() >= OWN_EVERY) {
            self.listed_at = Some(Instant::now());
            let found = Found {
                local: Some(list()),
                ..Found::default()
            };
            take_in(&mut places.lock_ok(), &found, &own, &mut self.states);
        }
    }
}

/// Takes what the feed `found` into `places`: the sessions here but `own`,
/// the hosts and what changed there since `states` (the state each agent
/// elsewhere was last seen in) as alerts.
pub(super) fn take_in(
    places: &mut Places,
    found: &Found,
    own: &str,
    states: &mut HashMap<(String, String, PaneId), String>,
) {
    if let Some(local) = &found.local {
        let others: Vec<_> = local.iter().filter(|s| s.name != own).cloned().collect();
        if *places.local != others {
            places.local = Arc::new(others);
        }
        places.polled = true;
    }
    if let Some(tailnet) = &found.tailnet {
        places.tailnet.clone_from(tailnet);
    }
    if let Some(unreached) = &found.unreached {
        places.unreached.clone_from(unreached);
    }
    let Some(found) = &found.hosts else {
        return;
    };
    if **places.hosts == *found {
        return;
    }
    let mut now = HashMap::new();
    for (host, sessions) in found {
        for session in sessions.iter().flatten() {
            for agent in &session.agent_panes {
                let key = (host.clone(), session.name.clone(), agent.pane);
                if let Some(what) = remote_change(states.get(&key), &agent.state) {
                    let kind = match agent.state.as_str() {
                        "blocked" => "blocked",
                        "failed" => "failed",
                        _ => "done",
                    };
                    let desktop =
                        crate::desktop::remote_alert(host, &session.name, agent, kind, what);
                    places.alerts.push(RemoteAlert {
                        host: host.clone(),
                        title: format!("{} {what}", agent.program),
                        body: format!("⇄ {host} · {} · window {}", session.name, agent.workspace),
                        desktop,
                    });
                }
                now.insert(key, agent.state.clone());
            }
        }
        match sessions {
            Ok(sessions) => {
                let names = sessions.iter().map(|s| s.name.clone()).collect();
                places.last_seen.insert(host.clone(), names);
            }
            // Never seen from here: what the newest hive knows.
            Err(_) if !places.last_seen.contains_key(host) => {
                if let Some(names) = sessions_in_hives(host) {
                    places.last_seen.insert(host.clone(), names);
                }
            }
            Err(_) => {}
        }
    }
    *states = now;
    places.hosts = Arc::new(found.clone());
}

/// Asks for every server of the machine while holding `lock`: the sessions
/// here every `LOCAL_EVERY`, in one thread, and the hosts every
/// `HOSTS_EVERY` in another, so a host slow to answer does not hold up the
/// sessions here. Each writes the feed when what it found changed.
fn ask_for_all(feed: Feed, lock: File, hosts: Arc<Mutex<Vec<String>>>) {
    let found = Arc::new(Mutex::new(Found::default()));
    let last = Arc::new(Mutex::new(String::new()));
    let lock = Arc::new(lock);
    {
        let (feed, found, last, lock) = (
            feed.clone(),
            Arc::clone(&found),
            Arc::clone(&last),
            Arc::clone(&lock),
        );
        let _ = thread::Builder::new()
            .name("places-local".into())
            .spawn(move || {
                let _lock = lock;
                ask_here(&feed, &found, &last);
            });
    }
    let _ = thread::Builder::new()
        .name("places-hosts".into())
        .spawn(move || {
            let _lock = lock;
            ask_hosts(&feed, &found, &last, &hosts);
        });
}

/// Writes what `found` holds now to the feed.
fn publish(feed: &Feed, found: &Mutex<Found>, last: &Mutex<String>) {
    let found = found.lock_ok().clone();
    feed.publish(&found, &mut last.lock_ok());
}

/// The sessions here, every `LOCAL_EVERY`; what is noted for bringing them
/// back after a restart, and AI Brain's messages, as often as before.
fn ask_here(feed: &Feed, found: &Mutex<Found>, last: &Mutex<String>) {
    let mut noted: Vec<String> = Vec::new();
    let mut brain_at: Option<Instant> = None;
    let mut seen_at: Option<Instant> = None;
    loop {
        let local = crate::client::local_sessions();
        // What runs, for bringing it all back after a restart. Only the
        // sessions of the user's own runtime directory, not tests'.
        let own = protocol::session_name();
        let running = to_bring_back(&own, &local, &persist::were_running());
        if running != noted && std::env::var_os("IMKR_SOCKET").is_none() {
            let _ = persist::note_running(&running);
            noted = running;
        }
        found.lock_ok().local = Some(local);
        publish(feed, found, last);
        feed.beat();
        // Contacts' messages through AI Brain (none without such a
        // contact); test servers leave them to the user's own.
        if brain_at.is_none_or(|at| at.elapsed() >= BRAIN_EVERY)
            && std::env::var_os("IMKR_SOCKET").is_none()
        {
            brain_at = Some(Instant::now());
            let _ = crate::contacts::fetch_brain();
        }
        // What was ticked off in AI Brain's inbox, so the ✦ goes
        // here too. `brain::read` leaves test worlds and machines
        // without a harness alone by itself.
        if seen_at.is_none_or(|at| at.elapsed() >= BRAIN_READ_EVERY) {
            seen_at = Some(Instant::now());
            if let Err(e) = crate::brain::read() {
                eprintln!("what AI Brain says was seen: {e:#}");
            }
        }
        thread::sleep(LOCAL_EVERY);
    }
}

/// The hosts from the settings and from `imkr --host` every `HOSTS_EVERY`,
/// one after the other, through ssh without prompting; one that does not
/// answer only says so. Once a minute the machines of the VPN and those
/// the others know, and the hives saved there.
fn ask_hosts(feed: &Feed, found: &Mutex<Found>, last: &Mutex<String>, hosts: &Mutex<Vec<String>>) {
    let mut hives_at: Option<Instant> = None;
    let mut found_at: Option<Instant> = None;
    loop {
        let started = Instant::now();
        if hives_at.is_none_or(|at| at.elapsed() >= HIVES_EVERY) {
            let online = crate::client::tailnet_peers()
                .into_iter()
                .filter(|p| p.online)
                .map(|p| p.name)
                .collect();
            found.lock_ok().tailnet = Some(online);
        }
        if found_at.is_none_or(|at| at.elapsed() >= HIVES_EVERY) {
            found_at = Some(Instant::now());
            // Machines found since, through the register of the
            // others, become hosts here; the next round asks them.
            found.lock_ok().unreached = Some(crate::machines::settle());
        }
        let here = protocol::machine_name();
        let mut all = hosts.lock_ok().clone();
        all.extend(crate::client::remembered_hosts());
        let mut seen = HashSet::new();
        all.retain(|h| *h != here && seen.insert(h.clone()));
        // Once a minute with the machines each one knows, which
        // become candidates here.
        let ask = |learn: bool| {
            let asked: HostSessions = all
                .into_iter()
                .map(|host| {
                    let at = crate::machines::Asked::now(&host);
                    let sessions = crate::client::remote_sessions_asking(&host, learn, None);
                    if let Ok(sessions) = &sessions {
                        crate::machines::learn_from(&at, sessions);
                    }
                    (host, sessions.map_err(|e| format!("{e:#}")))
                })
                .collect();
            {
                let mut found = found.lock_ok();
                found.hosts = Some(asked.clone());
                found.hosts_at = crate::feed::unix_now();
            }
            publish(feed, found, last);
            // Messages there for agents here, from machines that cannot
            // reach this one (see `client::fetch_outbox`).
            for (host, sessions) in &asked {
                if sessions.is_ok() {
                    let _ = crate::client::fetch_outbox(host);
                }
            }
            asked
        };
        // Hives saved elsewhere come here too, from those that answer.
        let fetch = |asked: HostSessions| {
            for (host, sessions) in &asked {
                if sessions.is_ok() {
                    let _ = crate::client::pull_hives(host);
                    let _ = crate::client::pull_archive(host);
                }
            }
        };
        round(&mut hives_at, Instant::now, ask, fetch);
        thread::sleep(HOSTS_EVERY.saturating_sub(started.elapsed()));
    }
}

/// One round of asking the hosts, `at` the last one that was for more than their
/// sessions, as every `HIVES_EVERY` one is: `ask` is told so, and `fetch` comes
/// after. Decided once: a machine that is off holds the round up, and a second
/// look at the clock behind it took the minute for done although `ask` had not
/// been told.
fn round<T>(
    at: &mut Option<Instant>,
    now: impl Fn() -> Instant,
    ask: impl FnOnce(bool) -> T,
    fetch: impl FnOnce(T),
) {
    let more = at.is_none_or(|at| now().duration_since(at) >= HIVES_EVERY);
    let asked = ask(more);
    if more {
        *at = Some(now());
        fetch(asked);
    }
}

#[cfg(test)]
mod tests {
    use super::{round, take_in};
    use crate::app::Places;
    use crate::feed::Found;
    use crate::protocol::{AgentInfo, SessionInfo};
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    /// With a machine off a round takes its seconds, and the register of this
    /// one went out once and never again.
    #[test]
    fn a_machine_that_is_off_does_not_keep_the_others_from_the_register() {
        let start = Instant::now();
        let passed = Cell::new(Duration::ZERO);
        let now = || start + passed.get();
        let (mut at, mut told, mut fetched) = (None, 0, 0);
        while passed.get() < Duration::from_secs(600) {
            let ask = |more: bool| {
                told += i32::from(more);
                passed.set(passed.get() + Duration::from_secs(7));
            };
            round(&mut at, now, ask, |()| fetched += 1);
        }
        assert_eq!(told, fetched);
        assert!((8..=10).contains(&told), "{told} times in ten minutes");
    }

    /// Each server takes the sessions but its own, and rings for an agent
    /// elsewhere that came to need the user, once.
    #[test]
    fn each_server_takes_in_the_others_and_alerts_once() {
        let session = |name: &str| SessionInfo {
            name: name.into(),
            ..SessionInfo::default()
        };
        let far = |state: &str| {
            let agent = AgentInfo {
                pane: 3,
                program: "claude".into(),
                state: state.into(),
                ..AgentInfo::default()
            };
            Some(vec![(
                "far".to_owned(),
                Ok(vec![SessionInfo {
                    agent_panes: vec![agent],
                    ..session("web")
                }]),
            )])
        };
        let mut found = Found {
            local: Some(vec![session("api"), session("imkr")]),
            hosts: far("working"),
            ..Found::default()
        };
        let (mut places, mut states) = (Places::default(), HashMap::new());
        take_in(&mut places, &found, "imkr", &mut states);
        assert!(places.polled);
        assert_eq!(places.local.len(), 1);
        assert_eq!(places.local[0].name, "api");
        assert!(places.alerts.is_empty(), "first seen rings");
        assert_eq!(places.last_seen["far"], ["web"]);
        found.hosts = far("blocked");
        take_in(&mut places, &found, "imkr", &mut states);
        take_in(&mut places, &found, "imkr", &mut states);
        let titles: Vec<_> = places.alerts.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["claude needs you"]);
    }

    /// A server reads the feed while the one asking keeps up, lists the
    /// sessions here itself while it hangs, and shows the hosts as without
    /// news once they were not asked for long.
    #[test]
    fn a_hanging_watcher_does_not_freeze_the_sidebar() {
        use super::Reader;
        use crate::feed::{Feed, HOSTS_STALE, unix_now};
        use std::sync::Mutex;
        let dir = crate::testdir::root().join("feed-reader");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let feed = Feed::at(&dir);
        let session = |name: &str| SessionInfo {
            name: name.into(),
            ..SessionInfo::default()
        };
        let mut found = Found {
            local: Some(vec![session("api")]),
            hosts: Some(vec![("far".into(), Ok(vec![session("web")]))]),
            hosts_at: unix_now(),
            ..Found::default()
        };
        let mut last = String::new();
        feed.publish(&found, &mut last);
        feed.beat();
        let places = Mutex::new(Places::default());
        let mut reader = Reader::default();
        reader.step(&feed, &places, || panic!("listed itself while fed"));
        let names = |places: &Mutex<Places>| -> Vec<String> {
            places
                .lock()
                .unwrap()
                .local
                .iter()
                .map(|s| s.name.clone())
                .collect()
        };
        assert_eq!(names(&places), ["api"]);

        // The one asking stops: no beat for longer than it may take.
        std::fs::remove_file(dir.join("places.beat")).unwrap();
        reader.step(&feed, &places, || vec![session("api"), session("new")]);
        assert_eq!(names(&places), ["api", "new"]);

        // Its hosts were asked long ago.
        found.hosts_at = unix_now() - HOSTS_STALE.as_secs() - 1;
        feed.publish(&found, &mut last);
        reader.step(&feed, &places, Vec::new);
        let hosts = places.lock().unwrap().hosts.clone();
        assert_eq!(
            *hosts,
            vec![("far".to_owned(), Err(crate::protocol::NO_NEWS.to_owned()))]
        );
    }
}

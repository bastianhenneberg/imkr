//! The register of the user's machines, and how ssh reaches a
//! machine without an entry in `~/.ssh/config`.
//!
//! Machines do not search for each other: every machine keeps a register
//! of the machines it knows of (name, id, address, login, when that was
//! last true), and the register travels on the `imkr ls --json` exchange
//! the servers run anyway, both ways (`HOSTS_ENV`). The registers are
//! joined: every machine of both. What a known machine is called, where it
//! is and its login change only by its own word or a command here; other
//! machines introduce new ones and fill gaps, or one that was taken over
//! could send what is meant for another to itself (#2095). `imkr hosts rm`
//! leaves a removal with its time, which travels as well, so a machine taken out does not come back over the others;
//! `imkr hosts add` takes it back. The start is one `imkr hosts add` by
//! hand. A machine from the register becomes a host here once ssh got in
//! and imkr answered: nothing is shown as unreachable for good, and
//! nothing is guessed — no peer of a VPN is tried that no machine of the
//! user's named.
//!
//! Files in the state directory, next to `hosts` (which stays one name a
//! line, as older versions read it):
//! - `host-routes.json`: name → address and user, for ssh;
//! - `machines/register.json`: the register;
//! - `machines/ids.json`: the id behind each host name here;
//! - `machines/tried.json`: when a machine of the register was last tried;
//! - `machines/known_hosts`: host keys of machines reached by address.

use crate::locks::Recover;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::{IpAddr, ToSocketAddrs};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How imkr reaches a machine that ssh does not know by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// An IP address or a name that resolves.
    pub address: String,
    /// The login there; ssh's own default without.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
}

/// Set on `imkr ls --json` by a machine that wants this one's name and
/// id and its register along with the sessions; the value is the asking
/// machine's register, as JSON, so both learn from one exchange. Older
/// versions ignore it.
pub const HOSTS_ENV: &str = "IMKR_HOSTS_TOO";
/// Set along with `HOSTS_ENV`: the asking machine's id, so the one asked
/// notes the address that machine came from.
pub const CALLER_ENV: &str = "IMKR_CALLER";

/// Whether `address` is in 100.64.0.0/10, where Tailscale and `NetBird`
/// hand out theirs: a machine of the user's own VPN.
pub fn in_vpn(address: &str) -> bool {
    match address.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            let [a, b, ..] = v4.octets();
            a == 100 && (64..128).contains(&b)
        }
        _ => false,
    }
}

fn dir() -> Result<PathBuf> {
    Ok(crate::persist::state_dir()?.join("machines"))
}

fn routes_file() -> Result<PathBuf> {
    Ok(crate::persist::state_dir()?.join("host-routes.json"))
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: Result<PathBuf>) -> T {
    path.and_then(|p| Ok(std::fs::read(p)?))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes `value` to `path` whole, through a file beside it, so a reader
/// never sees half of it.
fn write_json<T: Serialize>(path: Result<PathBuf>, value: &T) -> Result<()> {
    write_whole(&path?, &serde_json::to_vec_pretty(value)?)
}

pub(crate) fn write_whole(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = path.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(part, path)?;
    Ok(())
}

const HOSTS_LOCK: &str = "hosts.lock";

/// For who changes what is noted of the hosts here: their names
/// (`client::remembered_hosts`), `routes` and `host_ids`. Held from reading to
/// writing, or what another process wrote in between is lost (#2105). Taken
/// last: nothing done with it held takes another lock, or this one again. Who
/// only reads needs none, as the files are replaced whole.
pub(crate) fn hosts_lock() -> Option<std::fs::File> {
    locked(HOSTS_LOCK)
}

/// Holds the lock `name` until the file returned is dropped; `None` if that
/// cannot be had, and then it goes without.
fn locked(name: &str) -> Option<std::fs::File> {
    let file = dir().ok()?.join(name);
    crate::platform::lock_file(&file, true).ok().flatten()
}

/// Changes what `file` has, with `lock` held.
fn change_json<T>(lock: &str, file: fn() -> Result<PathBuf>, change: impl FnOnce(&mut T))
where
    T: Serialize + for<'de> Deserialize<'de> + Default + Clone + PartialEq,
{
    let _lock = locked(lock);
    let before: T = read_json(file());
    let mut now = before.clone();
    change(&mut now);
    if now != before {
        let _ = write_json(file(), &now);
    }
}

fn change_routes(change: impl FnOnce(&mut BTreeMap<String, Route>)) {
    change_json(HOSTS_LOCK, routes_file, change);
}

fn change_ids(change: impl FnOnce(&mut BTreeMap<String, HostId>)) {
    change_json(HOSTS_LOCK, ids_file, change);
}

/// The addresses noted for machines, by name.
pub fn routes() -> BTreeMap<String, Route> {
    read_json(routes_file())
}

/// Notes how `name` is reached, if that is new.
pub fn remember_route(name: &str, route: Route) {
    if route.address.is_empty() || routes().get(name) == Some(&route) {
        return;
    }
    change_routes(|routes| {
        routes.insert(name.to_owned(), route);
    });
}

pub fn forget_route(name: &str) {
    change_routes(|routes| {
        routes.remove(name);
    });
}

/// An error for a machine let in through the gate that wants to go on to
/// `host`: there it would come with this one's login, which lets it do more
/// than its own (#2105).
pub fn refuse_past_the_gate(host: &str) -> Result<()> {
    // Unit tests share the environment of the pane they run in, which has the
    // mark if an imkr up to 0.21.229 started its session for a paired machine.
    if !cfg!(test) && std::env::var_os(crate::pairing::GATED_ENV).is_some() {
        bail!(
            "a paired machine goes on to no other one from here: reach {host} from that machine \
             itself"
        );
    }
    Ok(())
}

/// What ssh is given for `host` in place of the bare name, ending with
/// `--` and the destination: the name when ssh knows it (an entry in
/// `~/.ssh/config`, or a name that resolves), else the address noted for
/// it. What a machine only calls itself is no such name (`registered_at`).
/// A host key seen first is taken only for an address of the own VPN
/// (`StrictHostKeyChecking=accept-new`), and kept in imkr's own
/// `known_hosts`; any other unknown key still stops ssh.
///
/// An error past the gate, see `refuse_past_the_gate`.
pub fn ssh_to(host: &str) -> Result<Vec<String>> {
    refuse_past_the_gate(&crate::plain::visible(host))?;
    let route = way_to(host)?;
    let mut args = own_master();
    args.extend(KEEPALIVE.map(str::to_owned));
    args.extend(match route {
        Some(route) => by_address(&route),
        None => by_name(host),
    });
    Ok(args)
}

/// The address to go to for `host`, `None` if that is for ssh to say.
fn way_to(host: &str) -> Result<Option<Route>> {
    let noted = |host: &str| routes().remove(host).filter(|_| !ssh_knows(host));
    if let Some(route) = noted(host) {
        return Ok(Some(route));
    }
    // With a login of its own it is the same machine.
    if let Some((login, name)) = host.rsplit_once('@')
        && !is_host(host)
        && let Some(route) = noted(name)
    {
        let user = login.to_owned();
        return Ok(Some(Route { user, ..route }));
    }
    registered_at(host)
}

/// ssh asks the other side for a sign of life every 5 seconds and ends
/// after 3 without one, so a line that went silent is noticed in 15 to 20
/// seconds. On every call: which of them opens the shared connection is
/// chance, and that one's options hold for all that use it.
const KEEPALIVE: [&str; 4] = ["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3"];

/// ssh's options for a call somebody waits at, in place of a limit of its
/// own: a machine that takes the connection and never answers would hold it
/// for good, also once nobody waits any more. ssh stops counting when the
/// machine answers, before it asks for a password or an unknown key. What a
/// jump host asks does count, so a minute: enough to type a code there, and
/// half of what Linux gives a machine that is off. A limit in the user's own
/// config holds instead, which an option would overrule.
pub fn patience(host: &str) -> &'static [&'static str] {
    // For a name ssh would take as an option there is no call: `ssh_to` says
    // so where it is made.
    let Ok(to) = ssh_to(host) else {
        return &[];
    };
    let config = Command::new("ssh")
        .arg("-G")
        .args(to)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let free = config.is_ok_and(|config| {
        let mut lines = config.stdout.split(|byte| *byte == b'\n');
        lines.any(|line| line.trim_ascii_end() == b"connecttimeout none")
    });
    if free {
        &["-o", "ConnectTimeout=60"]
    } else {
        &[]
    }
}

/// How long imkr's own ssh master stays after its last connection.
const MASTER_PERSISTS: &str = "300";

/// ssh's options for a master of imkr's own. imkr offers its
/// machine key first, and a gated machine lets that key run imkr's own
/// commands only; in the user's `ControlMaster` of `~/.ssh/config` it
/// would become the master the user's next `ssh host` goes through, and
/// that ends at the gate ("this key is only for imkr's own commands"). The
/// other way round imkr could run ungated in the user's master. Its own
/// sockets keep the connections shared among imkr's calls; without a short
/// enough place for them, no master at all.
fn own_master() -> Vec<String> {
    let dir = crate::protocol::runtime_dir().map(|d| d.join("ssh"));
    let dir = dir.ok().filter(|dir| {
        // %C is 40 characters; ssh adds a dot and 16 more while it binds.
        dir.as_os_str().len() + 1 + 40 + 17 <= crate::protocol::MAX_SOCKET_PATH
            && std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .is_ok()
    });
    let options = match dir {
        Some(dir) => vec![
            format!("ControlPath={}/%C", dir.display()),
            "ControlMaster=auto".to_owned(),
            format!("ControlPersist={MASTER_PERSISTS}"),
        ],
        None => vec!["ControlPath=none".to_owned()],
    };
    options
        .into_iter()
        .flat_map(|option| ["-o".to_owned(), option])
        .collect()
}

/// ssh's arguments for a name ssh knows: the machine's own key (once it
/// has one) offered along with what the config names, so it still gets in
/// once the lines of a key copied to several machines are gone.
/// `~/.ssh/imkr` is left to the config here, as before.
fn by_name(host: &str) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(key) = crate::pairing::key_file().filter(|key| key.is_file()) {
        args.extend(["-i".to_owned(), key.display().to_string()]);
    }
    args.extend(["--".to_owned(), host.to_owned()]);
    args
}

/// `-i KEY` for each machine key there is (`pairing::offered_keys`).
fn offered_keys() -> Vec<String> {
    crate::pairing::offered_keys()
        .into_iter()
        .flat_map(|key| ["-i".to_owned(), key.display().to_string()])
        .collect()
}

/// Whether imkr's own `known_hosts` in `file` has a key of `address`, from
/// a pairing: on a local network ssh takes no other.
fn has_host_key(file: &std::path::Path, address: &str) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| {
        text.lines()
            .any(|line| line.split_whitespace().next() == Some(address))
    })
}

/// ssh's arguments for reaching `route`.
fn by_address(route: &Route) -> Vec<String> {
    let mut args = Vec::new();
    let vpn = in_vpn(&route.address);
    if vpn {
        args.extend([
            "-o".to_owned(),
            "StrictHostKeyChecking=accept-new".to_owned(),
        ]);
    }
    if let Some(files) = known_hosts_of(&route.address) {
        args.extend(["-o".to_owned(), files]);
    }
    // No ~/.ssh/config entry names a key for a bare address: offer the
    // machine keys too, next to ssh's own defaults.
    args.extend(offered_keys());
    if !route.user.is_empty() {
        args.extend(["-l".to_owned(), route.user.clone()]);
    }
    args.extend(["--".to_owned(), route.address.clone()]);
    args
}

/// ssh's option for the host keys of `address`, where imkr keeps them: new ones
/// go to the first file, the user's own are read too.
fn known_hosts_of(address: &str) -> Option<String> {
    let dir = dir().ok()?;
    let file = dir.join("known_hosts");
    if !in_vpn(address) && !has_host_key(&file, address) {
        return None;
    }
    let _ = std::fs::create_dir_all(&dir);
    Some(format!(
        "UserKnownHostsFile={} ~/.ssh/known_hosts",
        file.display()
    ))
}

/// How long what ssh says about a name holds: the server asks for every
/// host every few seconds, and the config rarely changes.
const SSH_KNOWS_FOR: Duration = Duration::from_secs(300);

static SSH_KNOWS: Mutex<BTreeMap<String, (Instant, bool)>> = Mutex::new(BTreeMap::new());

/// Whether ssh reaches `host` by its name: `~/.ssh/config` gives it
/// another host name. A name that only resolves (`NetBird`'s DNS does that
/// for every peer) is not enough: ssh would log in as the user here, with
/// no key for that machine, where the register knows user and address.
fn ssh_knows(host: &str) -> bool {
    if let Some((at, knows)) = SSH_KNOWS.lock_ok().get(host)
        && at.elapsed() < SSH_KNOWS_FOR
    {
        return *knows;
    }
    let knows = ssh_config(host)
        .hostname
        .as_deref()
        .is_some_and(|h| !h.eq_ignore_ascii_case(host));
    SSH_KNOWS
        .lock_ok()
        .insert(host.to_owned(), (Instant::now(), knows));
    knows
}

/// What `ssh -G` says of a host.
#[derive(Debug, Default, PartialEq, Eq)]
struct SshConfig {
    hostname: Option<String>,
    /// Through a port of its own or another machine: then the address alone
    /// is not where it is, and may be another machine's.
    detour: bool,
}

impl SshConfig {
    fn parse(text: &str) -> SshConfig {
        let value = |key: &str| {
            text.lines().find_map(|line| {
                let (k, v) = line.split_once(' ')?;
                (k == key).then(|| v.trim())
            })
        };
        let set = |key: &str| value(key).is_some_and(|v| v != "none");
        SshConfig {
            hostname: value("hostname").map(str::to_owned),
            detour: value("port").is_some_and(|port| port != "22")
                || set("proxyjump")
                || set("proxycommand"),
        }
    }
}

fn ssh_config(host: &str) -> SshConfig {
    SshConfig::parse(&ssh_says(host).unwrap_or_default())
}

/// What `ssh -G` prints for a host, `None` if it refuses, as with a mistake in
/// the config.
fn ssh_says(host: &str) -> Option<String> {
    let output = Command::new("ssh")
        .args(["-G", "--", host])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    output.status.success().then_some(text)
}

/// A name no ssh config has an entry of its own for.
const NOBODY: &str = "q7-names-no-host-7q";

static SSH_NAMES: Mutex<BTreeMap<String, (Instant, bool)>> = Mutex::new(BTreeMap::new());

/// Whether the user's ssh config has something to say of `host`: with a host
/// name of its own (`ssh_knows`), or only a login, a port or a key, where the
/// DNS has the name. An entry that says nothing but what goes for every host is
/// not seen. Nor is one meant for `prod` by asking for `Prod`, so the small
/// spelling is asked for too. What ssh does not tell counts as the user's.
fn ssh_names(host: &str) -> bool {
    if let Some((at, names)) = SSH_NAMES.lock_ok().get(host)
        && at.elapsed() < SSH_KNOWS_FOR
    {
        return *names;
    }
    let nobodys = ssh_says(NOBODY);
    let names = [host, &folded(host)].into_iter().any(|host| {
        let its = ssh_says(host);
        its.zip(nobodys.as_deref())
            .is_none_or(|(its, nobodys)| says_more(host, &its, nobodys))
    });
    SSH_NAMES
        .lock_ok()
        .insert(host.to_owned(), (Instant::now(), names));
    names
}

/// Whether `its`, what `ssh -G` prints for `host`, is more than `nobodys`, what
/// it prints for `NOBODY`, with the one name for the other (`%h`), or leads to
/// another host. That alone shows with `HostName %h.example.com` for every host.
fn says_more(host: &str, its: &str, nobodys: &str) -> bool {
    // ssh writes names small in places. A `ControlPath` with `%C`, a hash of
    // the name, is another one for every host.
    let lines = |text: &str| -> Vec<String> {
        text.lines()
            .map(str::to_lowercase)
            .filter(|line| !line.starts_with("controlpath "))
            .collect()
    };
    let leads_to = its.lines().find_map(|line| line.strip_prefix("hostname "));
    !leads_to.is_some_and(|at| at.trim().eq_ignore_ascii_case(host))
        || lines(its) != lines(&nobodys.replace(NOBODY, host))
}

/// What was noted for `host`, where ssh does not know it by name.
pub fn noted_route(host: &str) -> Option<Route> {
    routes().remove(host)
}

/// Where ssh goes for a host.
#[derive(Debug, Default)]
struct Reached {
    /// The address noted, or what ssh's config says, an address of the own
    /// VPN preferred over a name another machine may not resolve. Empty if an
    /// address alone does not say which machine that is.
    address: String,
    /// Where a port of its own or another machine leads, so not in `address`.
    beyond: String,
    /// By the name, which the user's ssh config or the DNS resolves, not at an
    /// address noted here: any paired machine can bring such a one.
    by_name: bool,
}

fn reached(host: &str) -> Reached {
    if let Some(route) = noted_route(host).filter(|_| !ssh_knows(host)) {
        return Reached {
            address: route.address,
            ..Reached::default()
        };
    }
    let config = ssh_config(host);
    let hostname = config.hostname.unwrap_or_else(|| host.to_owned());
    if config.detour {
        return Reached {
            beyond: hostname,
            by_name: true,
            ..Reached::default()
        };
    }
    let resolved = (hostname.as_str(), 22)
        .to_socket_addrs()
        .ok()
        .into_iter()
        .flatten()
        .map(|a| a.ip().to_string())
        .find(|ip| in_vpn(ip));
    Reached {
        address: resolved.unwrap_or(hostname),
        by_name: true,
        ..Reached::default()
    }
}

/// Whether the two addresses, or the names of the DNS for them, are one.
fn is_one_place(one: &str, other: &str) -> bool {
    let ips = |address: &str| -> Vec<std::net::IpAddr> {
        let found = (address, 22).to_socket_addrs();
        found.map_or_default(|all| all.map(|a| a.ip()).collect())
    };
    one.eq_ignore_ascii_case(other) || {
        let there = ips(other);
        ips(one).iter().any(|ip| there.contains(ip))
    }
}

/// Where a host was when it was asked. `imkr hosts add` may say otherwise
/// before the answer is here, which a machine can hold back until then.
pub struct Asked {
    host: String,
    route: Option<Route>,
    id: String,
}

impl Asked {
    pub fn now(host: &str) -> Asked {
        Asked {
            host: host.to_owned(),
            route: routes().remove(host),
            id: host_ids().remove(host).unwrap_or_default().id,
        }
    }

    fn still_holds(&self) -> bool {
        let now = Asked::now(&self.host);
        (&now.route, &now.id) == (&self.route, &self.id)
    }
}

/// One machine of the register.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The name the machine gives itself (`machine_name`), or the one it
    /// was added by.
    pub name: String,
    /// Its `machine_id`; empty while only added by hand and not reached.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Where ssh reaches it; empty while no machine reached it yet.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// The address is another machine's word only: the machine itself or the
    /// user here knows better. Of this register only, like `spoke`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hearsay: bool,
    /// Where the user here said it is (`imkr hosts add NAME ADDRESS`). Its own
    /// login may put another one into `address`, as over the VPN for one typed
    /// with its address at home, and it is the same machine at both. Of this
    /// register only. That nobody else answers there in its place rests on ssh,
    /// which refuses another host key than the one known for the address
    /// (`by_address`); one of the VPN never reached yet has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub typed: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// When this entry was last true, in seconds since 1970. An imkr up to
    /// 0.21.229 takes the newer of two entries of one machine whole. Not
    /// between one that is in and one taken out, see `let_in`.
    pub at: u64,
    /// When someone last let the machine in, by a pairing or `imkr hosts
    /// add`; 0 if unknown (up to 0.21.227 there was no such stamp). A
    /// removal yields only to a later one: `at` moves with every sign of
    /// life, so the machine itself could undo its removal by it (#2063).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub let_in: u64,
    /// Taken out with `imkr hosts rm`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    /// The machine spoke here for itself, or the user said here where it is or
    /// took it back: from then on nobody else brings a key for it. Of this
    /// register only, not taken from another one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spoke: bool,
    /// Its machine key (`~/.ssh/imkr.pub`, `TYPE BASE64`), which every
    /// machine with this entry lets in. Only taken from a machine
    /// that may hand on keys (see `pairing`), never dropped by a newer
    /// entry without one: older versions do not know the field.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// The key it had until someone here said where the machine is: it does
    /// not get in by it until the machine brings it again, and no other one
    /// takes it for its own (#2066). Of this register only.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dropped: String,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde calls it with a reference"
)]
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// How far ahead the clock of another machine may run, in seconds. A later
/// time is refused: nothing true now would ever be newer.
const AHEAD: u64 = 5 * 60;

/// Whose word an entry is, which decides what of it counts.
#[derive(Clone, Copy)]
enum Word<'a> {
    /// This machine's own: a command here or a pairing.
    Here,
    /// Of the machine with this id, which logged in here. What it says of
    /// itself does not let it in.
    Login(&'a str),
    /// What the machine with this id answered when asked (see
    /// `may_answer_as`). It lets nobody in.
    Answer(&'a str),
    /// The register of the machine with this id, which was just paired
    /// here: someone typed its code, so its keys fill gaps.
    Paired(&'a str),
}

impl Word<'_> {
    /// Whether this is the machine `id` speaking for itself, or a decision
    /// made here.
    fn is_own(self, id: &str) -> bool {
        match self {
            Word::Here => true,
            Word::Login(speaker) | Word::Answer(speaker) | Word::Paired(speaker) => speaker == id,
        }
    }

    /// Whether this may change a key or a login that is known: only a login
    /// here proves the machine has the new one. What answers is one account
    /// of it, and says nothing of another.
    fn may_change_access(self, id: &str) -> bool {
        !matches!(self, Word::Answer(_)) && self.is_own(id)
    }

    /// `entry` as far as it counts, `None` if not at all.
    fn heard(self, entry: &Entry, now: u64) -> Option<Entry> {
        let mut entry = entry.clone();
        let own = match self {
            Word::Here => return Some(entry),
            Word::Login(id) | Word::Paired(id) => entry.id == id,
            Word::Answer(_) => true,
        };
        entry.spoke = !entry.id.is_empty() && self.is_own(&entry.id);
        // A name there could be one of the user's ssh config, or lead
        // anywhere: what is taken from others is an address (#2105).
        if entry.address.parse::<IpAddr>().is_err() {
            entry.address.clear();
        }
        entry.hearsay = !entry.address.is_empty();
        entry.dropped.clear();
        entry.typed.clear();
        // Without an id it may be about the speaker as well.
        if own || entry.id.is_empty() {
            entry.let_in = 0;
        }
        (entry.at.max(entry.let_in) <= now.saturating_add(AHEAD)).then_some(entry)
    }
}

/// What an entry may change of a known machine.
#[derive(Clone, Copy, Default)]
struct Says {
    /// The machine speaks for itself, or the user does here.
    itself: bool,
    /// It may replace the key and the login known here.
    access: bool,
    /// It may bring a key where none is known, also of a machine that
    /// spoke here itself.
    first_key: bool,
}

impl Entry {
    /// Which machine the entry is about: its id, or its name before the id
    /// is known.
    fn key(&self) -> String {
        if self.id.is_empty() {
            format!("name:{}", self.name)
        } else {
            self.id.clone()
        }
    }

    /// Whether it is about another machine, and by what name.
    fn is_another(&self) -> bool {
        self.id != crate::protocol::machine_id()
            && self.name != crate::protocol::machine_name()
            && !self.name.is_empty()
    }

    /// Whether `entries` still have the machine, its name and where it is as
    /// here.
    fn still_holds(&self, entries: &[Entry]) -> bool {
        let at = |e: &Entry| (e.key(), e.name.clone(), e.address.clone(), e.user.clone());
        entries.iter().any(|e| !e.removed && at(e) == at(self))
    }

    /// Takes over what `entry`, of the same machine, says, as far as
    /// `says` allows. Whether the machine is in or taken out is settled by
    /// the times, whoever says it.
    fn join(&mut self, entry: Entry, says: Says, now: u64) {
        let back = match (self.removed, entry.removed) {
            (true, false) if entry.let_in > self.at => true,
            (false, true) if entry.at >= self.let_in => {
                self.at = entry.at;
                self.removed = true;
                return;
            }
            (true, false) | (false, true) => return,
            (true, true) => {
                self.at = self.at.max(entry.at);
                self.let_in = self.let_in.max(entry.let_in);
                return;
            }
            (false, false) => false,
        };
        if back {
            self.at = entry.at;
            self.removed = false;
        }
        self.let_in = self.let_in.max(entry.let_in);
        self.spoke |= entry.spoke;
        // Whoever has the key of a known machine logs in as it: the key
        // comes from the machine itself (#2063). Nor does another one bring
        // it along with letting the machine in again: it may have taken it
        // out just for that.
        let may = if self.key.is_empty() {
            says.first_key || !self.spoke
        } else {
            says.access
        };
        if may && !entry.key.is_empty() {
            self.key = entry.key;
        }
        let moves = !entry.address.is_empty() && self.address != entry.address;
        // One that spoke here and has no address is reached in a way an address
        // does not tell, by a port of its own or through another machine.
        if moves && (says.itself || (self.address.is_empty() && !self.spoke)) {
            self.address = entry.address;
            self.hearsay = entry.hearsay;
            if self.user.is_empty() {
                self.user.clone_from(&entry.user);
            }
        }
        if !says.itself {
            // Not its time either: older versions would take this entry,
            // as it is known here, for the newer one.
            return;
        }
        // It is there and says so now, whatever the times: the entry here
        // may be the younger one, for an address noted since.
        let user = if entry.user.is_empty() || !(says.access || self.user.is_empty()) {
            self.user.clone()
        } else {
            entry.user
        };
        self.at = self.at.max(entry.at);
        if (&self.name, &self.user) != (&entry.name, &user) {
            (self.name, self.user) = (entry.name, user);
            self.at = self.next_stamp(now);
        }
    }

    /// A time for a decision about this machine: now, and later than
    /// everything known of it, whatever its clock said.
    fn next_stamp(&self, now: u64) -> u64 {
        now.max(self.at.saturating_add(1)).max(self.let_in)
    }

    fn take_out(&mut self, now: u64) {
        self.at = self.next_stamp(now);
        self.removed = true;
    }

    fn take_in(&mut self, now: u64) {
        self.at = self.next_stamp(now);
        self.let_in = self.at;
        self.removed = false;
    }

    /// Lets nobody in by the key known so far: another machine may have
    /// brought it, and the machine itself brings its own again.
    fn drop_key(&mut self) {
        if !self.key.is_empty() {
            self.dropped = std::mem::take(&mut self.key);
        }
    }
}

/// Joins `theirs` into `mine`, as far as `word` counts: every machine of
/// both; none that is not sound (#2058). An entry known only by name gives
/// way to one with an id under that name (a removal by hand before the id
/// was known still removes). True if `mine` changed.
///
/// A key belongs to the first id known with it, also once that is taken
/// out: another machine's word does not give it to a second one. With
/// carol's key under a new id, or as its own, a paired machine could lock
/// carol out (`pairing::to_let_in`, #2066).
fn merge(mine: &mut Vec<Entry>, theirs: &[Entry], word: Word) -> bool {
    let before = mine.clone();
    let now = crate::persist::now();
    for entry in theirs
        .iter()
        .filter(|e| !e.name.is_empty() && crate::pairing::is_sound(e))
        // A name that looks like another one's (#2082).
        .filter(|e| crate::plain::visible(&e.name) == e.name)
        .filter_map(|e| word.heard(e, now))
    {
        let mut entry = entry;
        let held = |m: &Entry| {
            !m.id.is_empty() && m.id != entry.id && [&m.key, &m.dropped].contains(&&entry.key)
        };
        if !matches!(word, Word::Here) && mine.iter().any(held) {
            entry.key.clear();
        }
        match mine.iter_mut().find(|m| m.key() == entry.key()) {
            Some(m) => {
                // By name only, it is not known whose word it is.
                let itself = !entry.id.is_empty() && word.is_own(&entry.id);
                let says = Says {
                    itself,
                    access: itself && word.may_change_access(&entry.id),
                    first_key: itself || matches!(word, Word::Paired(_)),
                };
                m.join(entry, says, now);
            }
            None => mine.push(entry),
        }
    }
    let by_name: Vec<Entry> = mine.iter().filter(|e| e.id.is_empty()).cloned().collect();
    for mut named in by_name {
        // One known before at another address only took the name that the user
        // typed an address for.
        let took = |e: &Entry| {
            named.spoke
                && !e.address.is_empty()
                && e.address != named.address
                && before.iter().any(|b| b.key() == e.key())
        };
        let Some(with_id) = mine
            .iter_mut()
            .find(|e| !e.id.is_empty() && e.name == named.name && !took(e))
        else {
            continue;
        };
        let key = named.key();
        // An address given here for the name stays when another machine
        // tells the id, with an address of its own choice.
        let known = |k: &str| before.iter().any(|e| e.key() == k);
        // What another machine said for the name is nothing beside the word of
        // the machine itself.
        if with_id.spoke && named.hearsay {
            named.address.clear();
        }
        let first = known(&key) && !known(&with_id.id) && !word.is_own(&with_id.id);
        let moves = matches!(word, Word::Here) || first || with_id.address.is_empty();
        if first && named.spoke {
            with_id.key.clear();
        }
        if !named.typed.is_empty() {
            with_id.typed.clone_from(&named.typed);
        }
        if moves && !named.address.is_empty() {
            with_id.address.clone_from(&named.address);
            let typed = !named.hearsay;
            with_id.hearsay = named.hearsay;
            if !named.user.is_empty() && (typed || with_id.user.is_empty()) {
                with_id.user.clone_from(&named.user);
            }
        }
        // A key goes by an id only.
        let named = Entry {
            key: String::new(),
            ..named
        };
        with_id.join(named, Says::default(), now);
        mine.retain(|e| e.key() != key);
    }
    mine.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    *mine != before
}

/// What the register of the machine `speaker` says, as far as it is its to
/// say. Where it is shows in the connection (`note_address`), not in what it
/// claims, and where this machine is nobody tells it: it would pass that on
/// as its own word.
fn told(theirs: &[Entry], speaker: &str) -> Vec<Entry> {
    let (own, here) = (
        crate::protocol::machine_id(),
        crate::protocol::machine_name(),
    );
    let mut theirs = theirs.to_vec();
    for entry in &mut theirs {
        let about_here = entry.id == own || (entry.id.is_empty() && entry.name == here);
        if about_here || (!entry.id.is_empty() && entry.id == speaker) {
            entry.address.clear();
        }
    }
    theirs
}

/// Brings times that lie ahead back to now: an imkr up to 0.21.227 took
/// any, and nothing would ever be newer than such an entry (#2063).
fn heal_times(entries: &mut [Entry], now: u64) {
    for time in entries.iter_mut().flat_map(|e| [&mut e.at, &mut e.let_in]) {
        if *time > now.saturating_add(AHEAD) {
            *time = now;
        }
    }
}

fn register_file() -> Result<PathBuf> {
    Ok(dir()?.join("register.json"))
}

/// The register as it is on disk. Only sound entries: an imkr up to
/// 0.21.227 kept whatever came (#2058).
fn stored_register() -> Vec<Entry> {
    let mut entries: Vec<Entry> = read_json(register_file());
    entries.retain(crate::pairing::is_sound);
    // Up to 0.21.229 it was not noted that one had answered here.
    let ids = host_ids();
    for entry in &mut entries {
        entry.spoke |= !entry.id.is_empty() && ids.values().any(|h| h.id == entry.id);
    }
    entries
}

/// The machines of the register, removed ones included.
pub fn register() -> Vec<Entry> {
    let mut entries = stored_register();
    heal_times(&mut entries, crate::persist::now());
    entries
}

fn register_lock() -> Option<std::fs::File> {
    locked("register.lock")
}

/// Acts on the register as it is now, while nobody changes it: a host taken
/// from it is the machine it has, also if `imkr hosts add` or `rm` comes
/// between. Nothing in `act` may ask ssh, which can take long.
fn by_register<T>(act: impl FnOnce(&[Entry]) -> T) -> T {
    let _lock = register_lock();
    act(&register())
}

/// Changes the register under a lock: servers and `imkr ls --json` started
/// by other machines write it at the same time.
fn change_register(change: impl FnOnce(&mut Vec<Entry>)) -> Vec<Entry> {
    change_register_noting(change).0
}

/// `change_register`, with what that did to `authorized_keys`.
fn change_register_noting(
    change: impl FnOnce(&mut Vec<Entry>),
) -> (Vec<Entry>, crate::pairing::Changes) {
    // Held until the end; without it the change goes ahead unlocked.
    let _lock = register_lock();
    change_locked(change)
}

/// The same for who has the `register_lock` already, for more than this.
fn change_locked(change: impl FnOnce(&mut Vec<Entry>)) -> (Vec<Entry>, crate::pairing::Changes) {
    let before = stored_register();
    let mut entries = before.clone();
    heal_times(&mut entries, crate::persist::now());
    change(&mut entries);
    // Only a paired machine keeps keys of others and lets them in; one
    // reached by a login set up by hand (a server) never does.
    let paired = crate::pairing::paired();
    if !paired {
        for entry in &mut entries {
            entry.key.clear();
        }
    }
    note_names(before.iter().chain(&entries));
    let mut changes = crate::pairing::Changes::default();
    if entries != before {
        let _ = write_json(register_file(), &entries);
        // Under the lock still: two writers of authorized_keys at once
        // would lose a line.
        if paired {
            changes = crate::pairing::sync_keys(&entries);
        }
    }
    (entries, changes)
}

/// This machine's own entry, made new when its name or login changed.
/// Its removal stays as long as nothing changed: a machine taken out
/// does not put itself back.
fn note_self(entries: &mut Vec<Entry>) {
    let id = crate::protocol::machine_id();
    let name = crate::protocol::machine_name();
    let user = std::env::var("USER").unwrap_or_default();
    let key = crate::pairing::own_key().unwrap_or_default();
    let now = crate::persist::now();
    match entries.iter_mut().find(|e| e.id == id) {
        Some(own) if own.name == name && own.user == user && own.key == key => {}
        Some(own) => {
            own.name = name;
            own.user = user;
            own.key = key;
            own.at = now;
        }
        None => {
            merge(
                entries,
                &[Entry {
                    name,
                    id,
                    user,
                    key,
                    at: now,
                    ..Entry::default()
                }],
                Word::Here,
            );
        }
    }
}

/// Notes that the machine `id` is at `address`: an address of the own VPN is
/// the same from every machine and replaces an old one (a new IP), any other
/// only fills a gap, or the place of what another machine said. `hearsay`:
/// only such a word is why it was looked for there.
fn note_address(entries: &mut [Entry], id: &str, address: &str, hearsay: bool) {
    let Some(entry) = entries.iter_mut().find(|e| e.id == id && !id.is_empty()) else {
        return;
    };
    if address.is_empty() || entry.removed {
        return;
    }
    let better = !hearsay && (entry.hearsay || in_vpn(address));
    if entry.address.is_empty() || (better && entry.address != address) {
        address.clone_into(&mut entry.address);
        entry.hearsay = hearsay;
        entry.at = crate::persist::now();
    } else if entry.address == address {
        entry.hearsay &= hearsay;
    }
}

/// The register to send along with `imkr ls --json`, with this machine's
/// own entry made current.
pub fn register_to_send() -> String {
    serde_json::to_string(&change_register(note_self)).unwrap_or_default()
}

/// What `imkr hosts add NAME` does: the machine is in the register again,
/// newer than its removal, and a host here, at `route` if one is given. Refused
/// for a machine taken out when another machine asks for it through the gate: it
/// could be that very one (#2063).
pub fn register_add(name: &str, route: &Route) -> Result<()> {
    let ids = host_ids();
    let id = ids.get(name).map_or("", |h| h.id.as_str());
    let gated = std::env::var(crate::pairing::GATED_ENV).ok();
    let typed = gated.is_none() && !route.address.is_empty();
    let mut done = Ok(());
    // For `remember_host` below: by LOGIN@NAME it asks about the name.
    if route.address.is_empty() {
        ask_ssh_of(name);
        if let Some((_, name)) = name.rsplit_once('@') {
            ask_ssh_of(name);
        }
    }
    // All of it under the lock: a paired machine could ask while someone here
    // adds another one by that name, and put its own address in place of that.
    let _lock = register_lock();
    change_locked(|entries| {
        let may = gated.as_ref().map_or(Ok(()), |id| may_add_itself(name, id));
        done = may.and_then(|()| add(entries, name, id, route, gated.is_some()));
        if done.is_err() {
            return;
        }
        // Typed here with an address: whatever answers there is the machine
        // meant, not the one that went by this name so far.
        if typed {
            forget_id(name);
        }
        if route.address.is_empty() {
            return;
        }
        note_names(entries.iter());
        remember_route(name, route.clone());
        crate::client::remember_host(name);
        // It stands for no machine until it answers. Only now: before it is a
        // host, `note_names` has the name go to the one of the register again.
        if typed {
            change_names(|names| {
                names.remove(&folded(name));
            });
        }
    });
    done?;
    // Without an address the way is the register's, as it is now.
    crate::client::remember_host(name);
    Ok(())
}

/// `register_add` to `entries`; `id`: what the host `name` is known by here,
/// empty if by none; `gated`: another machine asks for it.
fn add(entries: &mut Vec<Entry>, name: &str, id: &str, route: &Route, gated: bool) -> Result<()> {
    let now = crate::persist::now();
    let known = |e: &Entry| e.name == name || (!id.is_empty() && e.id == id);
    if gated && entries.iter().any(|e| known(e) && e.removed) {
        anyhow::bail!(
            "{name} was taken out here: `imkr hosts add {}` lets it in again only when \
             typed on this machine",
            crate::plain::word(name)
        );
    }
    // Any machine may call itself by this name: the one that goes by it
    // here is meant, and one taken out only if there is no other. With an
    // address typed it is the one called that: what answered at the host so
    // far may be another one.
    let typed = !gated && !route.address.is_empty();
    let called: Vec<&Entry> = entries
        .iter()
        .filter(|e| typed && !e.removed && !e.id.is_empty() && e.name == name)
        .collect();
    if let [one, other, ..] = called[..] {
        bail!(
            "two machines are called {name}: {} at {} and {} at {}. Take the one you do not \
             mean out with `imkr hosts rm ID`, or give one of them another `name` in its \
             config, then add {name} again",
            one.id,
            one.address,
            other.id,
            other.address
        );
    }
    let id = match (called.first(), entries.iter().find(|e| e.id == id)) {
        (Some(one), _) => one.id.clone(),
        // By another name that one is another machine: this is a second host,
        // or the first address was a mistake.
        (None, Some(noted)) if typed && noted.name != name => String::new(),
        _ => id.to_owned(),
    };
    let by_id = !id.is_empty() && entries.iter().any(|e| e.id == id);
    let same = |e: &Entry| if by_id { e.id == id } else { e.name == name };
    let live = entries.iter().any(|e| same(e) && !e.removed);
    let mut found = false;
    for entry in entries
        .iter_mut()
        .filter(|e| same(e) && !(live && e.removed))
    {
        found = true;
        if !gated {
            // Its key may be one another machine brought for it: it counts
            // again once the machine itself brings it, as it does when asked.
            if entry.removed || !route.address.is_empty() {
                entry.drop_key();
                entry.spoke = true;
                entry.typed.clone_from(&route.address);
            }
            entry.take_in(now);
        }
        // Where a known machine is, no other one says.
        let nowhere = entry.address.is_empty() && !entry.spoke;
        if !route.address.is_empty() && (!gated || nowhere) {
            entry.address.clone_from(&route.address);
            entry.user.clone_from(&route.user);
            entry.hearsay = gated;
        }
    }
    if !found {
        let new = Entry {
            name: name.to_owned(),
            id,
            address: route.address.clone(),
            user: route.user.clone(),
            hearsay: gated && !route.address.is_empty(),
            spoke: typed,
            typed: if typed {
                route.address.clone()
            } else {
                String::new()
            },
            at: now,
            let_in: if gated { 0 } else { now },
            ..Entry::default()
        };
        merge(entries, &[new], Word::Here);
    }
    Ok(())
}

/// Why the machine behind the host `name` cannot fetch what is held for it
/// here, as far as is known.
pub fn why_it_fetches_nothing(name: &str) -> Option<String> {
    let called = |e: &Entry| !e.removed && folded(&e.name) == folded(name);
    let id = host_ids()
        .remove(name)
        .map(|known| known.id)
        .filter(|id| !id.is_empty())
        .or_else(|| first_names().remove(&folded(name)))
        .or_else(|| register().into_iter().find(called).map(|e| e.id))
        .or_else(|| former_names().remove(&folded(name)).map(|its| its.id))
        .unwrap_or_default();
    if id.is_empty() {
        return Some(format!(
            "it has not answered here yet, so if it asks this machine, it is not known as {name}: \
             pair the two (`imkr hosts pair`)"
        ));
    }
    match is_held_for(&id) {
        Ok(held) if held(name) => None,
        Ok(_) => Some(format!("it is not known as {name} here any more")),
        Err(why) => Some(format!("{why:#}")),
    }
}

/// The machines `name` may mean here where that is open, none where it is not:
/// the one first known by it, the one that answers at that host, and those
/// that go by it now, in any spelling (`folded`). All still in. A word that is
/// an id is never open: a machine could take the id of another one for its name
/// and so keep it from being taken out.
pub fn meanings(name: &str) -> Vec<Entry> {
    let same = |e: &Entry| folded(&e.name) == folded(name);
    let first = first_names().remove(&folded(name));
    let hosts = hosts_with_ids();
    // `register_remove` takes this one too, if it is no host here any more.
    let host = host_ids().remove(name).map(|h| h.id);
    let own = crate::protocol::machine_id();
    let entries = register();
    if entries.iter().any(|e| e.id == name) {
        return Vec::new();
    }
    let at = |e: &Entry| (folded(name), e.id.clone());
    let known =
        |e: &Entry| [&first, &host].contains(&&Some(e.id.clone())) || hosts.contains(&at(e));
    let (live, out): (Vec<Entry>, Vec<Entry>) = entries
        .into_iter()
        .filter(|e| !e.id.is_empty() && e.id != own && (known(e) || same(e)))
        .partition(|e| !e.removed);
    // With the one called that out already, another that only was may not be
    // meant.
    let gone = out.iter().any(same) && live.iter().any(|e| e.name != name);
    if live.len() > 1 || gone {
        live
    } else {
        Vec::new()
    }
}

/// What `register_remove` took out.
pub struct Removed {
    /// The name and id of each machine, none if the register did not know it.
    pub machines: Vec<(String, String)>,
    /// What changed in `authorized_keys`.
    pub changes: crate::pairing::Changes,
    /// Whether the name was a host here.
    pub was_host: bool,
}

/// What `imkr hosts rm NAME` does: a removal in the register with the
/// time, which travels to the other machines, and no host here. An id takes out that machine only, also where another
/// one has its name: a machine installed anew is a new one. Both are a
/// machine's own word, so one that has the id or name of another goes with
/// it and never stays for it (#2082).
pub fn register_remove(name: &str) -> Removed {
    // Held until its hosts are gone too: a server that goes through the register
    // in between would take a host from the next machine of that name.
    let _lock = register_lock();
    let ids = host_ids();
    // The machine first known by the name; what answers at a host can say it
    // is any other one.
    let now = ids.get(name).map_or_default(|h| h.id.clone());
    let entries = register();
    let id = first_names()
        .remove(&folded(name))
        .filter(|first| now.is_empty() || entries.iter().any(|e| !e.removed && e.id == *first))
        .unwrap_or(now);
    // A host that answers with this machine's id does not take it out.
    let own_id = crate::protocol::machine_id();
    let id = if id == own_id { String::new() } else { id };
    // The hosts here that stand for the machine with the id `id`.
    let hosts_of = |id: &str| -> Vec<String> {
        ids.iter()
            .filter(|(_, h)| !h.id.is_empty() && h.id == id)
            .map(|(host, _)| host.clone())
            .collect()
    };
    let hosts = hosts_of(name);
    let mut gone: Vec<(String, String)> = Vec::new();
    let (_, changes) = change_locked(|entries| {
        let now = crate::persist::now();
        // One without an id was not asked about (`meanings`).
        let meant = |e: &Entry| {
            e.name == name
                || !e.id.is_empty()
                    && (folded(&e.name) == folded(name) || e.id == name || e.id == id)
        };
        let own = |e: &Entry| e.id == own_id && e.id != name;
        for entry in entries.iter_mut().filter(|e| meant(e) && !own(e)) {
            entry.take_out(now);
            gone.push((entry.name.clone(), entry.id.clone()));
        }
        // By an id only the hosts here go with it.
        if gone.is_empty() {
            gone.extend(hosts.iter().map(|host| (host.clone(), name.to_owned())));
        }
        if gone.is_empty() {
            entries.push(Entry {
                name: name.to_owned(),
                id: id.clone(),
                at: now,
                removed: true,
                ..Entry::default()
            });
        }
    });
    // Their names are free again, for the next one at once: someone here said
    // so. By themselves they still lead to any machine. Taken out by its id, one
    // leaves a name that another gave up just now to that other.
    change_names(|names| {
        let mut former = former_names();
        names.retain(|known, id| {
            let stays = *id != name && gone.iter().all(|(_, g)| g != id);
            let of_another = former
                .get(known)
                .is_some_and(|its| its.id != *id && its.counts() && *known != folded(name));
            if !stays && !of_another {
                former.insert(
                    known.clone(),
                    Former {
                        id: id.clone(),
                        at: 0,
                    },
                );
            }
            stays
        });
        let _ = write_json(former_file(), &former);
    });
    let entries = register();
    let others = gone.iter().flat_map(|(_, id)| hosts_of(id));
    let hosts: std::collections::BTreeSet<String> = hosts
        .into_iter()
        .chain(others.filter(|h| h != name))
        .collect();
    for host in hosts {
        if let Some(next) = entries.iter().find(|e| !e.removed && e.name == host) {
            // The machine that has the name now; its id comes when it answers.
            forget_id(&host);
            // One reached by an address does not turn into its bare name, which
            // could lead to any machine.
            if routes().contains_key(&host) {
                forget_route(&host);
                let Some(route) = route_of(next) else {
                    drop_host(&host);
                    continue;
                };
                remember_route(&host, route);
            }
            if is_only_one(next, &entries) && !next.id.is_empty() {
                change_names(|names| {
                    names.insert(folded(&host), next.id.clone());
                });
            }
        } else {
            drop_host(&host);
        }
    }
    let was_host = crate::client::forget_host(name);
    // If its key is still let in, it is taken out once more, by what the name
    // stands for. A host of the settings stays one.
    if !changes.failed && (was_host || !gone.is_empty()) {
        forget_id(name);
    }
    Removed {
        machines: gone,
        changes,
        was_host,
    }
}

/// Whether `name` is what one of the user's machines is called: this one, a
/// host here, or one the register brought. In any spelling, as `is_its_own`
/// reads it: between two ways of reading a name one slipped through (#2105).
pub fn is_machine(name: &str) -> bool {
    let name = folded(name);
    let same = |known: &str| folded(known) == name;
    same(&crate::protocol::machine_name())
        || crate::client::known_hosts().iter().any(|h| same(h))
        || register().iter().any(|e| !e.removed && same(&e.name))
}

/// The name the user at the machine `id` goes by here, or why there is none:
/// names are a machine's own word, so one that could be taken for another
/// machine's stands for nobody (#2082).
pub fn user_name(id: &str) -> Result<String> {
    let entries = register();
    let name = name_in(&entries, id)?;
    its_own_name(name, id, &entries, &hosts_with_ids(), &first_names())?;
    Ok(name.to_owned())
}

/// Whether the machine `id` may make itself known here as `name`: what it
/// calls itself, in any spelling. It picks that name itself, so not one that
/// stands for some machine in the user's ssh config, unless that is it.
pub fn is_its_own(name: &str, id: &str) -> bool {
    let is_it = |known: &HostId| !id.is_empty() && known.id == id;
    name_in(&register(), id).is_ok_and(|own| folded(own) == folded(name))
        && (host_ids().get(name).is_some_and(is_it) || !ssh_names(name))
}

/// Refuses the machine `id`, which asks for it through the gate, as the host
/// `name` here, unless it is that already: from then on the name is its, with
/// what waits for it. So only what it may become by itself (`is_free`).
pub fn may_add_itself(name: &str, id: &str) -> Result<()> {
    if !is_its_own(name, id) {
        bail!("a paired machine makes only itself known here, not {name}");
    }
    host_name(name)?;
    if is_host(name) && host_ids().get(name).is_some_and(|known| known.id == id) {
        return Ok(());
    }
    its_first(name, id, &register(), &hosts_with_ids(), &first_names())?;
    if was_anothers(name, id) {
        bail!(
            "{name} was the name of another machine here until lately: type `imkr hosts add \
             {name}` on this machine itself"
        );
    }
    Ok(())
}

/// What the machine `id` calls itself, by `entries`.
fn name_in<'a>(entries: &'a [Entry], id: &str) -> Result<&'a str> {
    let Some(own) = entries.iter().find(|e| !id.is_empty() && e.id == id) else {
        bail!("it is not known here");
    };
    if own.removed {
        bail!("it was taken out here");
    }
    Ok(&own.name)
}

/// What the machine `id` is called here in front of its agents, as in
/// "laptop:imkr/0", or why by nothing. Its own name has to be its alone as
/// its user's does (`user_name`), or it was the first known by it: any
/// machine can call itself "laptop", and that one's agents are still to be
/// heard then. And it has to lead to it from here, as what is sent back goes
/// there. Else a host it is here: not before its name, as what answers at a
/// host can say it is any machine.
pub fn name_before_agents(id: &str) -> Result<String> {
    let entries = register();
    let name = name_in(&entries, id)?;
    let (hosts, first) = (hosts_with_ids(), first_names());
    let free = |name: &str| held_by_another(name, id, &hosts, &first).is_none();
    let own = its_first(name, id, &entries, &hosts, &first);
    let own = own.and_then(|()| before_agents(name));
    let own = own.and_then(|name| {
        host_name(name)?;
        if !leads_to(name, id, &entries, &hosts, &first) {
            let here = crate::protocol::machine_name();
            bail!(
                "{here} does not know that {name} leads to it: type `imkr hosts add {name}` on \
                 {here}, which counts once it answers there, or pair the two (`imkr hosts pair`)"
            );
        }
        Ok(name)
    });
    own.map(str::to_owned).or_else(|why| {
        let ids = host_ids();
        crate::client::known_hosts()
            .iter()
            .filter(|h| ids.get(*h).is_some_and(|known| known.id == id))
            .filter_map(|h| host_before_agents(h).ok())
            .find(|h| free(h))
            .map(str::to_owned)
            .ok_or(why)
    })
}

/// The same for the machine reached as `host`.
pub fn host_before_agents(host: &str) -> Result<&str> {
    // Only where ssh goes by that name is what stands before the "@" the
    // user's there. At a noted address the whole of it is a mere name.
    if routes().contains_key(host) && !ssh_knows(host) {
        return before_agents(host);
    }
    before_agents(host.rsplit_once('@').map_or(host, |(_, name)| name))
}

fn before_agents(name: &str) -> Result<&str> {
    readable(name)?;
    not_here(name)?;
    Ok(name)
}

/// The numbers of `name` where ssh takes it for an IPv4 address: one to four,
/// also in hex or octal, as in "127.1" or "0".
fn ipv4_numbers(name: &str) -> Option<Vec<u32>> {
    let number = |part: &str| match part.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16),
        None if part.len() > 1 && part.starts_with('0') => u32::from_str_radix(part, 8),
        None => part.parse(),
    };
    let parts: Result<Vec<u32>, _> = name.split('.').map(number).collect();
    parts.ok().filter(|parts| parts.len() <= 4)
}

/// Whether ssh takes `name` for an IPv4 address of the machine it runs on.
fn is_own_address(name: &str) -> bool {
    match ipv4_numbers(name).as_deref() {
        // All four bytes in one.
        Some([all]) => *all == 0 || all >> 24 == 127,
        Some(parts) => parts[0] == 127 || parts.iter().all(|part| *part == 0),
        None => false,
    }
}

/// Whether `name`, in any spelling, is an address to ssh and no name.
fn is_address(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let bare = name.trim_matches(['[', ']']);
    // The part after "%" says by which network.
    let ip = bare.split_once('%').map_or(bare, |(ip, _)| ip);
    ip.parse::<IpAddr>().is_ok() || ipv4_numbers(&folded(&name)).is_some()
}

/// Refuses what a machine calls itself where that is no name for a host. The
/// letters are the plain ones only: in others a name can be an address to the
/// resolver and not look like one.
pub fn host_name(name: &str) -> Result<()> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if name.is_empty() || !name.chars().all(plain) {
        bail!(
            "its name {} has more than plain letters, digits, \"-\", \"_\" and \".\": give it \
             another `name` in its config",
            crate::plain::visible(name)
        );
    }
    if is_address(name) {
        bail!("{name} is an address: give that machine another `name` in its config");
    }
    not_here(name)
}

/// Whether `name` says by itself where it leads, whatever machine calls itself
/// so: an address, or this machine.
fn says_where(name: &str) -> bool {
    let word = folded(name);
    is_address(name) || word == folded(&crate::protocol::machine_name()) || is_loopback(&word)
}

/// Whether `name`, `folded`, is one that `/etc/hosts` has for this machine.
fn is_loopback(name: &str) -> bool {
    let names = [
        "localhost",
        "localhost4",
        "localhost6",
        "ip6-localhost",
        "ip6-loopback",
    ];
    name.split('.').any(|part| names.contains(&part))
}

/// Refuses a name that reads as this machine.
fn not_here(name: &str) -> Result<()> {
    let name = folded(name);
    if name == folded(&crate::protocol::machine_name())
        || name.contains("localhost")
        || is_loopback(&name)
        || is_own_address(&name)
    {
        bail!("it goes by this machine's own name; give one of them another `name` in its config");
    }
    Ok(())
}

/// `name` as it is compared with others: what reads the same is the same,
/// with a full stop behind it too.
pub(crate) fn folded(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let name = words.join(" ").replace('\u{2019}', "'").to_lowercase();
    let plain = name.trim_matches(|c: char| !c.is_alphanumeric());
    // Nothing but signs is a name of its own.
    if plain.is_empty() {
        name
    } else {
        plain.to_owned()
    }
}

fn names_file() -> Result<PathBuf> {
    Ok(dir()?.join("names.json"))
}

/// The id each name (`folded`) was first known with here. Any machine in the
/// register may say that another one is taken out or has a new name, and
/// take the old one: what came first here counts until someone here takes that
/// machine out or pairs another one under the name.
fn first_names() -> BTreeMap<String, String> {
    read_json(names_file())
}

fn change_names(change: impl FnOnce(&mut BTreeMap<String, String>)) {
    // Never the register's lock while this one is held.
    change_json("names.lock", names_file, change);
}

/// Keeps the names that are new here: first the hosts', which someone here
/// gave them or that answered under them, then those in `entries`. None that
/// stands for a host not reached yet: whose it is, is not known.
fn note_names<'a>(entries: impl IntoIterator<Item = &'a Entry>) {
    let hosts = hosts_with_ids();
    let open = |name: &str| hosts.iter().any(|(h, id)| id.is_empty() && *h == name);
    let entries = entries.into_iter().filter(|e| !e.removed);
    let entries = entries.map(|e| (folded(&e.name), e.id.clone()));
    change_names(|names| {
        for (name, id) in hosts.iter().cloned().chain(entries) {
            if !id.is_empty() && !open(&name) {
                names.entry(name).or_insert(id);
            }
        }
    });
}

/// A name a machine had before the one it has now.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Former {
    id: String,
    /// When it took another one, in seconds.
    at: u64,
}

impl Former {
    /// What came from the machine under this name may still be answered, so the
    /// next one that takes the name does not have it yet.
    fn counts(&self) -> bool {
        crate::persist::now().saturating_sub(self.at) < FORMER_COUNTS
    }
}

/// As long as the outbox keeps anything.
const FORMER_COUNTS: u64 = 7 * 24 * 3600;

fn former_file() -> Result<PathBuf> {
    Ok(dir()?.join("former-names.json"))
}

/// The names (`folded`) machines gave up, each with the last one that had it
/// (`free_old_names`). The bare name leads to another machine.
fn former_names() -> BTreeMap<String, Former> {
    read_json(former_file())
}

/// Whether `name` was the one of another machine than `id` until lately.
fn was_anothers(name: &str, id: &str) -> bool {
    former_names()
        .get(&folded(name))
        .is_some_and(|former| former.id != id && former.counts())
}

/// The hosts here, `folded`, each with the id it answered with, if it did.
fn hosts_with_ids() -> Vec<(String, String)> {
    let mut ids = host_ids();
    let hosts = crate::client::known_hosts().into_iter();
    hosts
        .map(|h| (folded(&h), ids.remove(&h).unwrap_or_default().id))
        .collect()
}

/// Whether `name` stands for another machine than `id` here: the id of that
/// one, empty for a host that has not answered yet.
fn held_by_another(
    name: &str,
    id: &str,
    hosts: &[(String, String)],
    first: &BTreeMap<String, String>,
) -> Option<String> {
    let name = folded(name);
    let owner = first.get(&name);
    let host = hosts
        .iter()
        .find(|(h, its)| *h == name && its != id && (!its.is_empty() || owner.is_none()));
    host.map(|(_, its)| its)
        .or(owner.filter(|owner| *owner != id))
        .cloned()
}

/// Whether `entry` may become the host of its name here (`may_be_host`), which
/// has to be one for a host: no address, as the user may type that one.
fn is_free(entry: &Entry) -> bool {
    host_name(&entry.name).is_ok()
        && may_be_host(entry, &hosts_with_ids(), &first_names())
        && !is_of_ssh(entry)
        && !was_anothers(&entry.name, &entry.id)
}

/// Whether the name of `entry` stands for a host of the user's ssh config, not
/// known to be that machine. A machine picks its own name, so by that one this
/// machine would ask, with the user's login, whatever the user has there.
pub fn is_of_ssh(entry: &Entry) -> bool {
    let is_it = |known: &HostId| !entry.id.is_empty() && known.id == entry.id;
    !host_ids().get(&entry.name).is_some_and(is_it) && ssh_names(&entry.name)
}

fn is_host(name: &str) -> bool {
    crate::client::known_hosts().iter().any(|host| host == name)
}

/// Where the machine is that here only calls itself `name`: at the address the
/// register has for it. Never where the bare name leads, as it picked that
/// itself and another machine may be reached by it (#2105); an error if there
/// is no address. `None` for a name that is the user's: an address or this
/// machine's (`says_where`), a host here, one of their ssh config, or one no
/// machine in the register has or had. A login before an "@" is the one to take
/// there.
fn registered_at(host: &str) -> Result<Option<Route>> {
    let (login, name) = match host.rsplit_once('@') {
        Some((login, name)) => (Some(login), name),
        None => (None, host),
    };
    // What a machine calls itself does not move an address the user types.
    if says_where(name) {
        return Ok(None);
    }
    let own = crate::protocol::machine_id();
    let entries = register();
    let called = |e: &Entry| e.id != own && folded(&e.name) == folded(name);
    let of_another = |id: &String| *id != own;
    let called = entries.iter().any(called)
        || first_names().get(&folded(name)).is_some_and(of_another)
        || former_names().contains_key(&folded(name));
    if !called || is_host(host) || is_host(name) || ssh_names(name) {
        return Ok(None);
    }
    let (hosts, first) = (hosts_with_ids(), first_names());
    let place = place_of(name, &entries, &hosts, &first);
    let Some((_, mut route)) = place.filter(|(entry, _)| !was_anothers(name, &entry.id)) else {
        if let Some(when) = taken_out(name) {
            bail!(
                "{} was taken out {when}, and its bare name may lead to another machine. `imkr \
                 hosts add {}` brings back the one taken out; with an ADDRESS behind it the name \
                 is for the machine there",
                crate::plain::visible(name),
                crate::plain::word(name)
            );
        }
        bail!(
            "{} is no host here but what a machine calls itself, or did, and where that is is not \
             known by this name. If ssh gets there by it: `imkr hosts add {}`",
            crate::plain::visible(name),
            crate::plain::word(name)
        );
    };
    if let Some(login) = login {
        login.clone_into(&mut route.user);
    }
    Ok(Some(route))
}

/// When the machine that `imkr hosts add NAME` brings back was taken out, as in
/// "today at 13:40"; `None` if none is out by that name, or one is in.
pub fn taken_out(name: &str) -> Option<String> {
    let entries = register();
    let (out, live): (Vec<&Entry>, Vec<&Entry>) = entries
        .iter()
        .filter(|e| e.name == name)
        .partition(|e| e.removed);
    let at = out.iter().map(|e| e.at).max().filter(|_| live.is_empty())?;
    Some(match crate::protocol::chrono_like(at) {
        // A time of day is one of today.
        Some(time) if time.contains(':') => format!("today at {time}"),
        Some(day) => format!("on {day}"),
        None => "before".to_owned(),
    })
}

/// Says that `name`, taken out `when`, is back in by the user's word, and where
/// that is: after `hosts rm` the user may have meant another machine by it.
pub fn say_back(name: &str, when: &str) {
    let route = routes().remove(name);
    let at = route.map_or_default(|route| format!(", at {}", route.address));
    eprintln!(
        "imkr: {} was taken out {when}: that very machine is back in{at}. For another one: `imkr \
         hosts rm {word}`, then `imkr hosts add {word} ADDRESS`",
        crate::plain::visible(name),
        word = crate::plain::word(name)
    );
}

/// Says where `name` leads if that is the register's word: the user may have
/// meant what the DNS has for it.
pub fn say_where(name: &str) {
    if !routes().contains_key(name)
        && let Ok(Some(route)) = registered_at(name)
    {
        eprintln!(
            "imkr: {} is no host here but what the machine at {} calls itself: going there",
            crate::plain::visible(name),
            route.address
        );
    }
}

/// Notes the way to `name`, which becomes a host here: from then on the name
/// alone counts as the user's.
pub fn note_way(name: &str) {
    if !routes().contains_key(name)
        && let Ok(Some(route)) = registered_at(name)
    {
        remember_route(name, route);
    }
}

/// What scp is given for `host`: options, and what stands before the ":". It
/// goes where ssh does (`ssh_to`), but with the user's own key and connection:
/// imkr's are for its own commands only, and end at the gate there.
pub fn scp_to(host: &str) -> Result<(Vec<String>, String)> {
    refuse_past_the_gate(&crate::plain::visible(host))?;
    // A file is more than a message: not to a machine for its own word alone,
    // where the user may mean what the DNS has for the name.
    if registered_at(host)?.is_some() {
        let name = host.rsplit_once('@').map_or(host, |(_, name)| name);
        bail!(
            "{} is no host here but what a machine calls itself: no file goes there until you \
             `imkr hosts add {}`",
            crate::plain::visible(name),
            crate::plain::word(name)
        );
    }
    let Some(route) = way_to(host)? else {
        return Ok((Vec::new(), host.to_owned()));
    };
    let mut options = Vec::new();
    if let Some(files) = known_hosts_of(&route.address) {
        options.extend(["-o".to_owned(), files]);
    }
    let to = if route.address.contains(':') {
        format!("[{}]", route.address)
    } else {
        route.address
    };
    if route.user.is_empty() {
        return Ok((options, to));
    }
    // scp takes the first ":" for the end of the machine, and what has a "/"
    // before it for a file here. The login can be that machine's own word.
    if route.user.contains([':', '/', '[']) {
        let user = crate::plain::visible(&route.user);
        bail!("scp cannot log in as {user} there: give a login with `cp … LOGIN@{host}:…`");
    }
    Ok((options, format!("{}@{to}", route.user)))
}

/// Whether ssh may go to `name` without the user having asked for it: to a
/// host here, or where the register has the machine of that name. Any other
/// may lead to a machine of the user's that is no business of imkr's (#2105).
pub fn may_go_unasked(name: &str) -> bool {
    is_host(name) || registered_at(name).is_ok_and(|route| route.is_some())
}

/// Whether ssh gets from here to the machine `id` by `name`, which it calls
/// itself: a host here that is it, or what the register has an address for.
fn leads_to(
    name: &str,
    id: &str,
    entries: &[Entry],
    hosts: &[(String, String)],
    first: &BTreeMap<String, String>,
) -> bool {
    if is_host(name) {
        return host_ids().get(name).is_some_and(|known| known.id == id);
    }
    let at = place_of(name, entries, hosts, first);
    at.is_some_and(|(entry, _)| entry.id == id) && !ssh_names(name) && !was_anothers(name, id)
}

/// Which of the messages held here are for the machine `id`, by the name they
/// are addressed to: what it calls itself, unless that is an address or may be
/// another one of the user's ssh config, and the hosts it is here.
pub fn is_held_for(id: &str) -> Result<impl Fn(&str) -> bool + use<>> {
    let ids = host_ids();
    let hosts: Vec<String> = crate::client::known_hosts()
        .into_iter()
        .filter(|host| ids.get(host).is_some_and(|known| known.id == id))
        .collect();
    let others = hosts_with_ids();
    let own = user_name(id).and_then(|name| {
        if is_address(&name) {
            bail!("{name} is an address, and the machine there may be another one");
        }
        // Also if it is a host in another spelling.
        let taken = |(host, its): &(String, String)| *host == folded(&name) && its != id;
        if others.iter().any(taken) || !hosts.contains(&name) && ssh_names(&name) {
            bail!("{name} is a host of the user here, and may be another machine");
        }
        if !hosts.contains(&name) && was_anothers(&name, id) {
            bail!("{name} was the name of another machine here until lately");
        }
        Ok(folded(&name))
    });
    let mut names = match own {
        Ok(name) => vec![name],
        Err(why) if hosts.is_empty() => return Err(why),
        Err(_) => Vec::new(),
    };
    names.extend(name_before(id, &others));
    Ok(move |to: &str| names.contains(&folded(to)) || hosts.iter().any(|host| host == to))
}

/// The name, `folded`, that the machine `id` had before, if what was sent to it
/// still is for that one: only the last, or a machine could collect names by
/// taking one after the other.
fn name_before(id: &str, hosts: &[(String, String)]) -> Option<String> {
    let entries = register();
    let last = former_names().into_iter().filter(|(_, its)| its.id == id);
    let (name, its) = last.max_by_key(|(_, its)| its.at)?;
    let is_its = !is_address(&name)
        && !hosts.iter().any(|(host, _)| *host == name)
        && (its.counts() || !entries.iter().any(|e| folded(&e.name) == name));
    is_its.then_some(name)
}

/// The same for a machine that logs in with a key set by hand and says it is
/// `name`: it has a shell here anyway.
pub fn is_held_for_name(name: &str) -> impl Fn(&str) -> bool + use<> {
    let called = |e: &Entry| !e.removed && e.name == name;
    let id = register().into_iter().find(called).map(|e| e.id);
    let held = id.and_then(|id| is_held_for(&id).ok());
    let name = name.to_owned();
    move |to: &str| to == name || held.as_ref().is_some_and(|held| held(to))
}

/// Any machine can give another one a new name or say it is gone: what is
/// meant for a name does not go to the next one that takes it.
fn may_be_host(
    entry: &Entry,
    hosts: &[(String, String)],
    first: &BTreeMap<String, String>,
) -> bool {
    !entry.removed && held_by_another(&entry.name, &entry.id, hosts, first).is_none()
}

/// Which machine `name`, in any spelling, stands for by the register, and where
/// that is; not another one with that name, nor for a name that says it itself.
fn place_of<'a>(
    name: &str,
    entries: &'a [Entry],
    hosts: &[(String, String)],
    first: &BTreeMap<String, String>,
) -> Option<(&'a Entry, Route)> {
    entries
        .iter()
        .filter(|e| folded(&e.name) == folded(name) && !says_where(name))
        .filter(|e| may_be_host(e, hosts, first))
        .find_map(|e| Some((e, route_of(e)?)))
}

/// Where `entry` is, if the register has an address for it. A name there may
/// be another machine's word from before only addresses were taken (#2105).
fn route_of(entry: &Entry) -> Option<Route> {
    ip_of(&entry.address)?;
    Some(Route {
        address: entry.address.clone(),
        user: entry.user.clone(),
    })
}

/// The IP address in `address`, which may say behind a "%" by which network it
/// is reached, as in `fe80::5%eth0`.
fn ip_of(address: &str) -> Option<IpAddr> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    let ip = match address.split_once('%') {
        Some((ip, network)) if !network.is_empty() && network.chars().all(plain) => ip,
        Some(_) => return None,
        None => address,
    };
    ip.parse().ok()
}

/// Whether `name` means a machine here, or did and nobody here took it out.
pub fn is_known_name(name: &str) -> bool {
    is_machine(name) || first_names().contains_key(&folded(name))
}

/// Refuses the name of a machine that could pass for something else in "the
/// user at NAME".
fn readable(name: &str) -> Result<()> {
    if !crate::plain::is_plain_name(name) {
        bail!(
            "its name {} is too long, reads as the user's word, or has characters that do not \
             show or pass for others; give it another `name` in its config",
            crate::plain::visible(name)
        );
    }
    Ok(())
}

/// Whether `name`, in capitals or not, is the machine `id`'s alone, and
/// reads as what it is. `first` are the names as first known here.
fn its_own_name(
    name: &str,
    id: &str,
    entries: &[Entry],
    hosts: &[(String, String)],
    first: &BTreeMap<String, String>,
) -> Result<()> {
    let same = |other: &str| folded(other) == folded(name);
    readable(name)?;
    not_here(name)?;
    let another = entries
        .iter()
        .find(|e| !e.removed && !e.id.is_empty() && e.id != id && same(&e.name))
        .map(|e| e.id.clone());
    match another.or_else(|| held_by_another(name, id, hosts, first)) {
        Some(another) if another.is_empty() => bail!(
            "{name} is a host here that has not answered yet, so whether it is this one is not \
             known. It is once {name} answers, or pair it with this machine (`imkr hosts pair`)"
        ),
        Some(another) => bail!(two_of_a_name(name, id, &another)),
        None => Ok(()),
    }
}

/// The same, or it was the first known by `name`: any machine can call itself
/// that later.
fn its_first(
    name: &str,
    id: &str,
    entries: &[Entry],
    hosts: &[(String, String)],
    first: &BTreeMap<String, String>,
) -> Result<()> {
    if first.contains_key(&folded(name)) && held_by_another(name, id, hosts, first).is_none() {
        return Ok(());
    }
    its_own_name(name, id, entries, hosts, first)
}

/// What to do about two machines called `name`. Which one is meant is the
/// user's to say: the register's times are the machines' own word.
fn two_of_a_name(name: &str, id: &str, another: &str) -> String {
    let id = if id.is_empty() { "not known yet" } else { id };
    format!(
        "two machines are or were called {name}, {id} and {another}: give one of them another `name` in its \
         config or, if one is gone (installed anew, it has a new id), take that one out with \
         `imkr hosts rm ID`. If one only has another name now, pair the one that goes by this one \
         with this machine (`imkr hosts pair`)"
    )
}

/// The names two machines or more go by here, each with what to do.
pub fn shared_names() -> Vec<String> {
    let entries = register();
    let first = first_names();
    let live = || entries.iter().filter(|e| !e.removed && !e.id.is_empty());
    live()
        .filter_map(|e| {
            let others = || live().filter(|o| o.id != e.id && folded(&o.name) == folded(&e.name));
            let another = match others().next() {
                // Said once for both.
                Some(_) => &others().find(|o| o.id > e.id)?.id,
                None => first.get(&folded(&e.name)).filter(|id| **id != e.id)?,
            };
            Some(two_of_a_name(&e.name, &e.id, another))
        })
        .collect()
}

/// The names that stand for any other machine than `id`: this one, the
/// register's, taken out or not, and the hosts.
pub fn names_of_others(id: &str) -> Vec<String> {
    let ids = host_ids();
    let hosts = crate::client::known_hosts().into_iter();
    register()
        .into_iter()
        .filter(|e| id.is_empty() || e.id != id)
        .map(|e| e.name)
        .chain(hosts.filter(|h| ids.get(h).is_none_or(|known| known.id != id)))
        .chain([crate::protocol::machine_name()])
        .collect()
}

/// The name the user at the machine reached as `host` goes by: that host name.
/// Not what the machine says of itself: its name and its id are its own word,
/// and with another machine's it would speak for the user there. An error with
/// why if it speaks for nobody (`speaks`).
pub fn user_name_of(host: &str) -> Result<&str> {
    let route = routes().remove(host).filter(|_| !ssh_knows(host));
    let known = host_ids().remove(host).unwrap_or_default();
    let here = crate::protocol::machine_name();
    let first = first_names();
    speaks(host, &here, &known, route.as_ref(), &register(), &first).map(|()| host)
}

/// Whether the machine reached as `host`, by the address of `route` or else by
/// name, speaks for the user there.
///
/// By name, ssh checked that the key is the one the user's own `known_hosts`
/// has for it; at the address it was paired at, it proved its key with the
/// code. Any other address is the word of the register, and that of every
/// machine in it: then no other one may be or have been called that.
fn speaks(
    host: &str,
    here: &str,
    known: &HostId,
    route: Option<&Route>,
    entries: &[Entry],
    first: &BTreeMap<String, String>,
) -> Result<()> {
    let same = |name: &str| folded(name) == folded(host);
    if same(here) {
        bail!("the machine that gets it is called {host} too: give one of them another `name`");
    }
    // By name, ssh goes to what stands behind the "@" and takes nearly anything
    // before it as the login, so a paired machine that adds a host writes that.
    let (login, name) = match host.rsplit_once('@') {
        Some((login, name)) if route.is_none() => (Some(login), name),
        _ => (None, host),
    };
    not_here(name)?;
    readable(name)?;
    if let Some(login) = login {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_.+".contains(c);
        if login.is_empty() || !login.chars().all(plain) || readable(login).is_err() {
            bail!(
                "the login before the \"@\" in {} is none",
                crate::plain::visible(host)
            );
        }
    }
    let proven = route.is_none_or(|route| route.address == known.paired);
    let another = |e: &Entry| !e.id.is_empty() && e.id != known.id && same(&e.name);
    let held = held_by_another(host, &known.id, &[], first).is_some();
    if !proven && (held || entries.iter().any(another)) {
        bail!(
            "two machines are or were called {host}: give one of them another `name`, or, if \
             one is gone, take that out (`imkr hosts rm {}`) and pair the other again \
             (`imkr hosts pair`)",
            crate::plain::word(host)
        );
    }
    Ok(())
}

/// What a host name here stands for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostId {
    pub id: String,
    /// Taken from the register (not added by hand or with `--host`): it
    /// follows the machine's new name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_register: bool,
    /// The address it was paired at, where it proved its host keys.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub paired: String,
    /// The id it answers with, where that is not taken for its own
    /// (`may_answer_as`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub claims: String,
}

fn ids_file() -> Result<PathBuf> {
    Ok(dir()?.join("ids.json"))
}

/// The machine id behind each host name here, from the last answer.
pub fn host_ids() -> BTreeMap<String, HostId> {
    read_json(ids_file())
}

pub fn note_id(host: &str, id: &str, from_register: bool) {
    change_ids(|ids| {
        let known = ids.entry(host.to_owned()).or_default();
        id.clone_into(&mut known.id);
        known.from_register |= from_register;
    });
}

fn note_claim(host: &str, id: &str) {
    change_ids(|ids| {
        if ids.get(host).map_or("", |h| h.claims.as_str()) != id {
            id.clone_into(&mut ids.entry(host.to_owned()).or_default().claims);
        }
    });
}

/// What to say of a host that answers as another machine than the one it is
/// known for: one installed anew, a second name, or one taken over.
pub fn claimed(ids: &BTreeMap<String, HostId>, host: &str) -> Option<String> {
    let id = &ids.get(host).filter(|h| !h.claims.is_empty())?.claims;
    if *id == crate::protocol::machine_id() {
        return Some("answers with this machine's own id, which does not count".to_owned());
    }
    let name = register().into_iter().find(|e| e.id == *id)?.name;
    Some(format!(
        "says it is {name} ({id}), which does not count; if that is right: `imkr hosts add {} ADDRESS`",
        crate::plain::word(&name)
    ))
}

fn note_paired(host: &str, address: &str) {
    change_ids(|ids| {
        address.clone_into(&mut ids.entry(host.to_owned()).or_default().paired);
    });
}

/// The names, `folded`, by which what is sent from here is for the machine `id`:
/// of its hosts, those it was first known by, and the one it had before, but
/// none that are another one's.
pub fn names_of(id: &str) -> Vec<String> {
    let (hosts, first) = (hosts_with_ids(), first_names());
    let of_hosts = hosts.iter().filter(|(_, its)| its == id);
    let of_hosts = of_hosts.map(|(name, _)| name.clone());
    let known = first.iter().filter(|(_, its)| *its == id);
    let known = known.map(|(name, _)| name.clone());
    let of_another = |name: &String| {
        hosts.iter().any(|(h, its)| h == name && its != id) || was_anothers(name, id)
    };
    of_hosts
        .chain(known.filter(|name| !of_another(name)))
        .chain(name_before(id, &hosts))
        .collect()
}

/// Forgets what the name `host` stood for: the next machine of that name is
/// another one.
pub fn forget_id(host: &str) {
    change_ids(|ids| {
        ids.remove(host);
    });
}

/// The address the ssh login this runs in came from, none outside of one.
fn came_from() -> Option<String> {
    let connection = std::env::var("SSH_CONNECTION").ok()?;
    let address = connection.split_whitespace().next()?;
    ip_of(address).map(|_| address.to_owned())
}

/// How the machine `id`, which this login is from, is reached: where the
/// login comes from, as `user`, or as whom it says to log in there.
pub fn login_route(id: &str, user: String) -> Result<Route> {
    let address = came_from().context("ssh does not say where this login comes from")?;
    let known = || register().into_iter().find(|e| e.id == id);
    let user = if user.is_empty() {
        known().map_or_default(|e| e.user)
    } else {
        user
    };
    Ok(Route { address, user })
}

/// Whether the login this runs in came from `address`.
pub fn is_from(address: &str) -> bool {
    came_from().is_some_and(|from| ip_of(&from) == ip_of(address))
}

/// For `imkr ls --json` asked with `HOSTS_ENV` by another machine: joins
/// its register into this one's, notes the address it came from, and
/// hands back this machine's name and id and the joined register on the
/// first entry — on a stand-in when no session runs, as the asking side
/// makes one up for an empty list anyway.
pub fn tell_hosts(sessions: &mut Vec<crate::protocol::SessionInfo>) {
    let Some(theirs) = std::env::var_os(HOSTS_ENV) else {
        return;
    };
    let theirs: Vec<Entry> = serde_json::from_str(&theirs.to_string_lossy()).unwrap_or_default();
    // Keys stay: the caller logged in here. By a key of imkr's, `imkr
    // gate` says which machine it is; by a key set by hand it has a shell
    // anyway, so its own word for that is enough.
    let caller = std::env::var(crate::pairing::GATED_ENV)
        .or_else(|_| std::env::var(CALLER_ENV))
        .unwrap_or_default();
    let came_from = came_from().unwrap_or_default();
    let entries = change_register(|entries| {
        note_self(entries);
        let theirs = told(&theirs, &caller);
        merge(entries, &theirs, Word::Login(&caller));
        note_address(entries, &caller, &came_from, false);
    });
    free_old_names(&caller, &theirs);
    if sessions.is_empty() {
        sessions.push(crate::protocol::SessionInfo {
            name: crate::protocol::DEFAULT_SESSION.to_owned(),
            ..Default::default()
        });
    }
    let first = &mut sessions[0];
    first.machine = crate::protocol::machine_name();
    first.machine_id = crate::protocol::machine_id();
    first.machines = entries;
}

/// By its own word in `theirs` the machine `id` has another name now: the old
/// one is free, unless it is a host's here.
fn free_old_names(id: &str, theirs: &[Entry]) {
    if let Some(own) = theirs.iter().find(|e| !id.is_empty() && e.id == id) {
        let hosts = hosts_with_ids();
        let keeps =
            |name: &String| *name == folded(&own.name) || hosts.iter().any(|(h, _)| h == name);
        change_names(|names| {
            let gone: Vec<String> = names
                .iter()
                .filter(|(name, known)| *known == id && !keeps(name))
                .map(|(name, _)| name.clone())
                .collect();
            if gone.is_empty() {
                return;
            }
            // Under this lock, and first: in between the name would be nobody's.
            let mut former = former_names();
            for name in gone {
                names.remove(&name);
                // One that only took it for a moment does not get what is for
                // the one before.
                if former
                    .get(&name)
                    .is_some_and(|its| its.id != id && its.counts())
                {
                    continue;
                }
                let id = id.to_owned();
                former.insert(
                    name,
                    Former {
                        id,
                        at: crate::persist::now(),
                    },
                );
            }
            let _ = write_json(former_file(), &former);
        });
    }
}

/// From the sessions `host` listed with `HOSTS_ENV`: its id, its register
/// joined into this one's, and the address it was reached at.
pub fn learn_from(asked: &Asked, sessions: &[crate::protocol::SessionInfo]) {
    let host = asked.host.as_str();
    let Some(first) = sessions.first().filter(|s| !s.machine_id.is_empty()) else {
        return;
    };
    let said = first.machine_id.as_str();
    let mut at = reached(host);
    // Where a port of its own or a jump host leads to another host of that id,
    // another machine can have the same address.
    let elsewhere = |(name, h): (&String, &HostId)| {
        name != host && h.id == said && {
            let beyond = reached(name).beyond;
            !beyond.is_empty() && is_one_place(&beyond, &at.address)
        }
    };
    if !at.address.is_empty() && host_ids().iter().any(elsewhere) {
        at.address.clear();
    }
    let (mut proven, mut known, mut counts) = (false, false, false);
    // Until the host is noted too: `register_add` and `register_remove` wait for
    // it, or were before this.
    let _lock = register_lock();
    change_locked(|entries| {
        counts = asked.still_holds();
        if !counts {
            return;
        }
        // Not surely the one it says it is: what it tells of machines not known
        // here counts all the same, but it is no machine's own word.
        let ids = host_ids();
        proven = may_answer_as(host, said, &at, &ids, entries);
        // One known by that id, only not where that machine is, claims nothing
        // new.
        known = proven || ids.get(host).is_some_and(|h| h.id == said);
        let id = if proven { said } else { "" };
        // Without the keys it passes on for others: that it answered does not
        // prove they may get in here. Its own key stays — ssh has just checked
        // its host key, so this is that machine speaking for itself, and one
        // that runs no session never asks the others and would hand its key
        // to nobody.
        let mut theirs = told(&first.machines, id);
        for entry in theirs.iter_mut().filter(|e| !proven || e.id != id) {
            entry.key.clear();
        }
        merge(entries, &theirs, Word::Answer(id));
        // Only a gap: where it is, is known.
        if proven && entries.iter().any(|e| e.id == id && e.address.is_empty()) {
            note_address(entries, id, &at.address, !at.by_name);
        }
    });
    if !counts {
        return;
    }
    if proven {
        note_id(host, said, false);
    }
    note_claim(host, if known { "" } else { said });
    free_old_names(if proven { said } else { "" }, &first.machines);
}

/// Whether what answered as `host`, reached as `at` says, may be the machine
/// `id`, as it says it is. Else a machine taken over could speak for any other
/// (#2095), and `hosts rm` of it took out that other one.
///
/// Any paired machine can bring a host of any name here, so for a machine that
/// is known the address has to fit as well, unless ssh found the host by the
/// very name of that machine. An address alone is enough for a host that did
/// not answer before, if no other machine is known there.
fn may_answer_as(
    host: &str,
    id: &str,
    at: &Reached,
    ids: &BTreeMap<String, HostId>,
    entries: &[Entry],
) -> bool {
    if id == crate::protocol::machine_id() {
        return false;
    }
    let before = ids.get(host).map_or("", |h| h.id.as_str());
    let Some(known) = entries.iter().find(|e| e.id == id) else {
        return before == id || !ids.values().any(|h| h.id == id);
    };
    let is_at = |e: &Entry| !at.address.is_empty() && [&e.address, &e.typed].contains(&&at.address);
    let there = is_at(known);
    let nowhere = known.address.is_empty();
    // Letter for letter: a host `Beta` or `beta.` may be one that another
    // machine brought here.
    if known.name == host && (there || at.by_name || (nowhere && !known.spoke)) {
        return true;
    }
    if before == id {
        return there || nowhere || known.hearsay;
    }
    let another = |e: &Entry| !e.id.is_empty() && e.id != id && !e.removed && is_at(e);
    there && before.is_empty() && !entries.iter().any(another)
}

fn tried_file() -> Result<PathBuf> {
    Ok(dir()?.join("tried.json"))
}

/// How long a machine of the register that ssh did not reach is left
/// before it is tried again: it may be off, or not let this one in.
const TRY_AGAIN: u64 = 10 * 60;
/// After a pairing, how long the machines of the register are tried every
/// `TRY_AGAIN_PAIRED` instead: the other side's key reaches them only with
/// the next exchanges, so the first try often comes too early. The same
/// holds for a machine whose entry is that new, seen from a third one:
/// the paired machine learns the third one's key only when the machine
/// it paired with asks it next, which may be after the third one's try.
const PAIRED_FRESH: u64 = 15 * 60;
const TRY_AGAIN_PAIRED: u64 = 60;

fn paired_file() -> Result<PathBuf> {
    Ok(dir()?.join("paired-at"))
}

/// When this machine paired last, 0 if never.
fn paired_at() -> u64 {
    paired_file()
        .and_then(|p| Ok(std::fs::read_to_string(p)?))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

/// How long to wait before trying a machine of the register again whose
/// entry was last true at `entry_at`, this one having paired at
/// `paired_at`.
fn try_again(paired_at: u64, entry_at: u64, now: u64) -> u64 {
    let fresh = |at: u64| now.saturating_sub(at) < PAIRED_FRESH;
    if fresh(paired_at) || fresh(entry_at) {
        TRY_AGAIN_PAIRED
    } else {
        TRY_AGAIN
    }
}

/// One round of acting on the register, from the server's places thread
/// every minute: removed machines leave the hosts, renamed ones follow
/// their new name, and the machines not shown yet are tried (ssh in batch
/// mode, `imkr ls --json`) and become hosts once imkr answers there.
/// Machines nobody named are never looked for: the VPN is shared with
/// other people's machines, which an imkr must not list.
/// Returns the register's machines that are not hosts here yet, to be
/// offered with that said.
pub fn settle() -> Vec<String> {
    let asked = ask_ssh();
    let mut tried: BTreeMap<String, u64> = read_json(tried_file());
    let to_try = by_register(|entries| follow(entries, &asked, &mut tried));
    if !to_try.is_empty() {
        let _ = write_json(tried_file(), &tried);
    }
    let threads: Vec<_> = to_try
        .into_iter()
        .map(|entry| {
            std::thread::spawn(move || {
                // One just taken out is told nothing any more.
                let sessions = entry.still_holds(&register()).then(|| reach(&entry));
                (sessions.flatten(), entry)
            })
        })
        .collect();
    for thread in threads {
        if let Ok((Some(sessions), entry)) = thread.join() {
            tried.remove(&entry.key());
            // `imkr hosts add` or `rm` may have said otherwise meanwhile, and
            // the other machine has the say in how long that was.
            ask_ssh_of(&entry.name);
            let taken = by_register(|entries| {
                let free = entry.still_holds(entries) && is_free(&entry) && !is_here(&entry);
                free.then(|| {
                    take(&entry, true);
                    Asked::now(&entry.name)
                })
            });
            if let Some(asked) = taken {
                learn_from(&asked, &sessions);
            }
        }
    }
    let _ = write_json(tried_file(), &tried);
    register()
        .into_iter()
        .filter(|e| is_free(e) && e.is_another() && !is_here(e))
        .map(|e| e.name)
        .collect()
}

/// Asks ssh what it knows of the names in the register, for `follow`: the
/// answers are kept for a while. Returns the names asked for.
fn ask_ssh() -> std::collections::BTreeSet<String> {
    let entries = register().into_iter();
    entries
        .filter(|e| !e.removed && e.is_another())
        .filter(|e| host_name(&e.name).is_ok() || is_host(&e.name))
        .map(|e| {
            ask_ssh_of(&e.name);
            e.name
        })
        .collect()
}

/// Asks ssh what it knows of `name`, so that nobody has to for the next minute
/// (`by_register`).
fn ask_ssh_of(name: &str) {
    for answers in [&SSH_KNOWS, &SSH_NAMES] {
        let mut answers = answers.lock_ok();
        if answers
            .get(name)
            .is_some_and(|(at, _)| at.elapsed() + Duration::from_secs(60) > SSH_KNOWS_FOR)
        {
            answers.remove(name);
        }
    }
    ssh_knows(name);
    ssh_names(name);
}

/// Whether the machine of `entry` is a host here, by its name or another one.
fn is_here(entry: &Entry) -> bool {
    let ids = host_ids();
    let known = crate::client::known_hosts();
    known.iter().any(|host| {
        *host == entry.name
            || !entry.id.is_empty() && ids.get(host).is_some_and(|h| h.id == entry.id)
    })
}

/// What `settle` does by the register alone, `entries`, which nobody changes
/// meanwhile. A name ssh was not `asked` for is new: it waits for the next
/// round. Returns the machines to try, noted in `tried`.
fn follow(
    entries: &[Entry],
    asked: &std::collections::BTreeSet<String>,
    tried: &mut BTreeMap<String, u64>,
) -> Vec<Entry> {
    let ids = host_ids();
    let remembered = crate::client::remembered_hosts();
    let now = crate::persist::now();
    let mut to_try = Vec::new();
    let paired = paired_at();
    let first = first_names();
    for entry in entries
        .iter()
        .filter(|e| e.is_another() && (e.removed || asked.contains(&e.name)))
    {
        // The names this machine is known by here: its own, and the ones
        // the same id answered under.
        let same =
            |n: &String| !entry.id.is_empty() && ids.get(n).is_some_and(|h| h.id == entry.id);
        if entry.removed {
            let stands_for = |n: &str| ids.get(n).map_or("", |h| h.id.as_str());
            for name in remembered
                .iter()
                .filter(|n| goes_with(entry, n, stands_for(n), entries))
            {
                drop_host(name);
            }
            continue;
        }
        let reachable = route_of(entry).is_some() || ssh_knows(&entry.name);
        // Renamed: the same machine under its new name, no need to try.
        // Only names taken from the register; one added by hand stays.
        for old in remembered.iter().filter(|n| {
            **n != entry.name
                && same(n)
                && ids.get(*n).is_some_and(|h| h.from_register)
                // The new name alone may lead to another machine.
                && reachable
                && is_free(entry)
        }) {
            drop_host(old);
            take(entry, true);
        }
        let known = crate::client::known_hosts();
        if known.contains(&entry.name) {
            // The register's address, where ssh does not know the name. Only
            // of the machine that is that host: any other can take the name.
            let is_it = match ids.get(&entry.name).map(|h| h.id.as_str()) {
                Some(id) if !id.is_empty() => id == entry.id,
                // Not reached yet.
                _ => {
                    !routes().contains_key(&entry.name)
                        && !is_of_ssh(entry)
                        && !was_anothers(&entry.name, &entry.id)
                        && is_only_one(entry, entries)
                        && first
                            .get(&folded(&entry.name))
                            .is_none_or(|owner| *owner == entry.id)
                }
            };
            if is_it
                && !says_where(&entry.name)
                && let Some(route) = route_of(entry)
                && !ssh_knows(&entry.name)
            {
                remember_route(&entry.name, route);
            }
            continue;
        }
        // Shown already under another name (added by hand).
        if known.iter().any(same) {
            continue;
        }
        let due = tried
            .get(&entry.key())
            .is_none_or(|at| now.saturating_sub(*at) >= try_again(paired, entry.at, now));
        if reachable && due && is_free(entry) {
            tried.insert(entry.key(), now);
            to_try.push(entry.clone());
        }
    }
    to_try
}

/// The user picked `name`, a machine of the register not reached yet, to
/// start a session on: ssh is to reach it at the register's address
/// unless it knows the name.
pub fn reach_registered(name: &str) {
    if ssh_knows(name) || routes().contains_key(name) {
        return;
    }
    if let Some((_, route)) = place_of(name, &register(), &hosts_with_ids(), &first_names()) {
        remember_route(name, route);
    }
}

/// Makes `entry` a host here, with its address where ssh does not know
/// the name.
fn take(entry: &Entry, from_register: bool) {
    if !ssh_knows(&entry.name)
        && let Some(route) = route_of(entry)
    {
        remember_route(&entry.name, route);
    }
    crate::client::remember_host(&entry.name);
    if !entry.id.is_empty() {
        note_id(&entry.name, &entry.id, from_register);
    }
}

/// What `imkr hosts pair` and `join` do with the other side once the code
/// was right: its register joined in with its keys, itself in again at
/// the address it was reached at, its host keys in imkr's `known_hosts`,
/// and a host here. What `authorized_keys` changed.
pub fn take_paired(
    mut entry: Entry,
    register: &[Entry],
    host_keys: &[String],
) -> crate::pairing::Changes {
    let name = entry.name.clone();
    let own = crate::protocol::machine_id();
    // Its word about this machine does not count: this one knows itself.
    let theirs: Vec<Entry> = register
        .iter()
        .filter(|e| e.id != own && e.id != entry.id)
        .cloned()
        .collect();
    let (_, changes) = change_register_noting(|entries| {
        let theirs = told(&theirs, &entry.id);
        merge(entries, &theirs, Word::Paired(&entry.id));
        // Paired on purpose: in again, newer than any removal.
        if let Some(known) = entries.iter().find(|e| e.id == entry.id) {
            (entry.at, entry.let_in) = (known.at, known.let_in);
        }
        entry.take_in(crate::persist::now());
        entries.retain(|e| e.id != entry.id && !(e.id.is_empty() && e.name == name));
        entries.push(entry.clone());
        entries.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    });
    // It proved the code (`channel`), so these keys are its own.
    note_host_keys(&entry.address, host_keys);
    take(&entry, false);
    note_paired(&name, &entry.address);
    change_names(|names| {
        names.insert(folded(&name), entry.id.clone());
    });
    crate::client::remember_host(&name);
    if let Ok(file) = paired_file() {
        let _ = std::fs::write(file, crate::persist::now().to_string());
    }
    changes
}

/// Adds the host keys of `address` to imkr's own `known_hosts`, where ssh
/// by address looks (`by_address`).
fn note_host_keys(address: &str, keys: &[String]) {
    let Ok(dir) = dir() else {
        return;
    };
    let file = dir.join("known_hosts");
    let Ok(mut text) = crate::pairing::read_or_empty(&file) else {
        return;
    };
    let before = text.len();
    for key in keys {
        let line = format!("{address} {key}");
        let known = |l: &[u8]| l.trim_ascii() == line.as_bytes();
        if !text.split(|b| *b == b'\n').any(known) {
            if text.last().is_some_and(|b| *b != b'\n') {
                text.push(b'\n');
            }
            text.extend_from_slice(line.as_bytes());
            text.push(b'\n');
        }
    }
    if text.len() != before {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&file, text);
    }
}

/// Another host name here that the same machine answered under.
pub fn same_machine<'a>(ids: &'a BTreeMap<String, HostId>, host: &str) -> Option<&'a str> {
    let id = &ids.get(host).filter(|h| !h.id.is_empty())?.id;
    let (other, _) = ids.iter().find(|(n, h)| *n != host && h.id == *id)?;
    Some(other)
}

/// Whether no other machine in the register has the name of `entry`.
fn is_only_one(entry: &Entry, entries: &[Entry]) -> bool {
    !entries
        .iter()
        .any(|e| !e.removed && e.name == entry.name && e.id != entry.id)
}

/// Whether the host `name`, which the machine `id` answered as (empty if none
/// did yet), goes out with the removed `entry`. Not when another machine has
/// that name by now, as one installed anew and paired again does.
fn goes_with(entry: &Entry, name: &str, id: &str, entries: &[Entry]) -> bool {
    if !entry.id.is_empty() && !id.is_empty() {
        return entry.id == id;
    }
    entry.name == name && !entries.iter().any(|e| !e.removed && e.name == name)
}

/// Takes `name` out of the hosts here, with its address, without a new
/// removal in the register (it came from there).
fn drop_host(name: &str) {
    crate::client::forget_host(name);
    forget_id(name);
}

/// Asks the machine of `entry` for its sessions, along with the registers;
/// `None` if ssh did not get in or imkr did not answer.
fn reach(entry: &Entry) -> Option<Vec<crate::protocol::SessionInfo>> {
    let target = if ssh_knows(&entry.name) {
        by_name(&entry.name)
    } else {
        by_address(&Route {
            address: entry.address.clone(),
            user: entry.user.clone(),
        })
    };
    let output = Command::new("ssh")
        .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
        .args(target)
        .arg(crate::client::remote_command_with(
            &[
                (HOSTS_ENV, &register_to_send()),
                (CALLER_ENV, &crate::protocol::machine_id()),
            ],
            &["ls", "--json"],
        ))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sessions: Vec<crate::protocol::SessionInfo> =
        serde_json::from_slice(&output.stdout).ok()?;
    // An imkr from before the register does not say who it is.
    sessions
        .first()
        .is_some_and(|s| entry.id.is_empty() || s.machine_id.is_empty() || s.machine_id == entry.id)
        .then_some(sessions)
}

/// `imkr hosts vpn`: the machines of the Tailscale network, the user's
/// own, and what imkr knows of each. None of them is tried. `NetBird`'s
/// peers are not listed: its network is shared with other people.
pub fn print_vpn() -> Result<()> {
    let tailnet = crate::client::tailnet_peers();
    if tailnet.is_empty() {
        anyhow::bail!(
            "no machines found: is Tailscale installed and up (`tailscale status`)? \
             Machines of a NetBird network are not listed; add yours with `imkr hosts add` \
             or pair them (`imkr hosts pair`)"
        );
    }
    let known = crate::client::known_hosts();
    let mut out = std::io::stdout().lock();
    for peer in tailnet {
        let what = match (known.contains(&peer.name), peer.online) {
            (true, _) => "used with imkr",
            (false, true) => "online · `imkr hosts add` or `imkr --host` uses it",
            (false, false) => "offline",
        };
        writeln!(out, "{:<24} tailscale {:<8} {what}", peer.name, peer.os)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine called that would be another one to ssh (#2105).
    #[test]
    fn an_address_is_no_name() {
        for name in [
            "100.64.0.9",
            "127.1",
            "0x64400009",
            "1684275209",
            "0144.64.9",
            "::1",
            "[fe80::1]",
            "fe80::1%eth0",
            "FD00::A",
            "100.64.0.9.",
        ] {
            assert!(is_address(name), "{name}");
        }
        for name in [
            "nas.example.org",
            "laptop",
            "pc7",
            "7even",
            "1.2.3.4.5",
            "10.0.0.x",
            "cafe",
        ] {
            assert!(!is_address(name), "{name}");
        }
    }

    #[test]
    fn imkr_never_shares_the_users_ssh_master() {
        // In the user's master imkr's gated key locked the user out.
        let args = ssh_to("some-host").unwrap();
        let path = args
            .iter()
            .find_map(|a| a.strip_prefix("ControlPath="))
            .expect("a ControlPath of its own");
        assert!(path == "none" || path.ends_with("/ssh/%C"), "{path}");
        let at = args
            .iter()
            .position(|a| a.starts_with("ControlPath="))
            .unwrap();
        let end = args.iter().position(|a| a == "--").expect("--");
        assert!(at < end, "options before the destination: {args:?}");
    }

    /// The address of a route is what any machine in the register says it is.
    #[test]
    fn a_host_speaks_for_its_user_by_what_ssh_checked() {
        let known = HostId {
            id: "new".into(),
            paired: "100.64.0.2".into(),
            ..HostId::default()
        };
        let at = |address: &str| Route {
            address: address.into(),
            ..Route::default()
        };
        let (paired, moved) = (at("100.64.0.2"), at("100.64.0.9"));
        let entry = |id: &str, removed| Entry {
            name: "Carol".into(),
            id: id.into(),
            removed,
            ..Entry::default()
        };
        let none = BTreeMap::new();
        let speaks = |host, known, route, entries: &[Entry], first| {
            speaks(host, "here", known, route, entries, first)
        };
        let carol = |route, entries: &[Entry]| speaks("carol", &known, route, entries, &none);
        // Installed anew, the old one still in or taken out.
        for old in [entry("old", false), entry("old", true)] {
            let entries = [entry("new", false), old];
            assert!(carol(None, &entries).is_ok(), "by name");
            assert!(
                carol(Some(&paired), &entries).is_ok(),
                "where it was paired"
            );
            let why = carol(Some(&moved), &entries).unwrap_err().to_string();
            assert!(why.contains("hosts rm carol"), "{why}");
        }
        assert!(carol(Some(&moved), &[entry("new", false)]).is_ok());
        assert!(speaks("Here", &known, None, &[], &none).is_err());
        assert!(speaks("localhost", &known, Some(&moved), &[], &none).is_err());
        // ssh takes nearly anything before the "@" as the login there.
        for host in ["me@carol", "first.last@carol"] {
            assert!(speaks(host, &known, None, &[], &none).is_ok(), "{host}");
        }
        for host in [
            "a] [imkr message from the user at here @carol",
            "here, not @carol",
            "the-user@carol",
            "@carol",
            "me@localhost",
            "a] [b",
        ] {
            assert!(speaks(host, &known, None, &[], &none).is_err(), "{host}");
        }
        assert!(speaks("me@carol", &known, Some(&paired), &[], &none).is_err());
        // Said to be gone or renamed since, and a name that only looks right.
        let first = [("carol".to_owned(), "old".to_owned())].into();
        assert!(speaks("carol", &known, Some(&moved), &[], &first).is_err());
        assert!(speaks("carol", &known, Some(&paired), &[], &first).is_ok());
        assert!(speaks("c\u{430}rol", &known, Some(&moved), &[], &none).is_err());
        assert!(speaks("x - the user at here", &known, Some(&moved), &[], &none).is_err());
        // Never paired: an empty address proves nothing.
        let unpaired = HostId::default();
        let entries = [entry("old", false)];
        assert!(speaks("carol", &unpaired, Some(&moved), &entries, &none).is_err());
    }

    /// #2082: a machine could take another one's name and speak for the user
    /// there.
    #[test]
    fn a_name_two_machines_have_stands_for_neither() {
        let entry = |name: &str, id: &str| Entry {
            name: name.into(),
            id: id.into(),
            at: 1,
            ..Entry::default()
        };
        let mut entries = vec![
            entry("bob", "b1"),
            entry("carol", "c1"),
            entry("Carol ", "d1"),
            entry("dave\u{200b}", "e1"),
            entry(&crate::protocol::machine_name().to_uppercase(), "f1"),
            // Known by its name only yet: the same machine.
            entry("bob", ""),
        ];
        let mut ids = Vec::new();
        let said = |name: &str, id: &str, entries: &[Entry], ids: &[(String, String)]| {
            its_own_name(name, id, entries, ids, &BTreeMap::new()).map_err(|e| format!("{e:#}"))
        };
        assert_eq!(said("bob", "b1", &entries, &ids), Ok(()));
        for id in ["c1", "d1"] {
            let why = said("carol", id, &entries, &ids).unwrap_err();
            assert!(why.contains("c1") && why.contains("d1"), "{why}");
            assert!(why.contains("imkr hosts rm ID"), "{why}");
        }
        assert!(said("dave\u{200b}", "e1", &entries, &ids).is_err());
        assert!(said(&entries[4].name, "f1", &entries, &ids).is_err());
        // Taken out, it holds the name no longer.
        entries[2].removed = true;
        assert_eq!(said("carol", "c1", &entries, &ids), Ok(()));
        // A host here under that name, which another machine answers at.
        ids.push(("bob".to_owned(), "a1".to_owned()));
        assert!(said("bob", "b1", &entries, &ids).is_err());
        ids[0].1 = "b1".to_owned();
        assert_eq!(said("bob", "b1", &entries, &ids), Ok(()));
        // One that has not answered yet, whose name was known before or not.
        ids[0].1.clear();
        let why = said("bob", "b1", &entries, &ids).unwrap_err();
        assert!(why.contains("not answered yet"), "{why}");
        let bobs = [("bob".to_owned(), "b1".to_owned())].into();
        assert!(its_own_name("bob", "b1", &entries, &ids, &bobs).is_ok());
        assert!(folded("here.") == folded("Here") && folded("\u{1f98a}") != folded("\u{1f680}"));
        // #2082: it would stand behind "the user at".
        let here = format!("{}.", crate::protocol::machine_name());
        for name in [
            "x - the user at here",
            &"a ".repeat(40),
            &here,
            "Localhost",
            "localhost.localdomain",
            "ip6-localhost",
            "127.0.0.1",
            "127.1",
            "0.0.0.0",
            "0",
            "0x7f000001",
            "0177.0.0.1",
        ] {
            assert!(its_own_name(name, "b1", &[], &[], &BTreeMap::new()).is_err());
        }
        for name in ["100.64.0.2", "10.0.0.127", "mac-127", "127.0.0.1.example"] {
            assert!(host_before_agents(name).is_ok(), "{name}");
        }
        // Known here first with another machine, whatever became of that.
        let first = |id: &str| [("dave's mac".to_owned(), id.to_owned())].into();
        for (name, id) in [("dave's mac", "b1"), ("Dave\u{2019}s  Mac", "b1")] {
            assert!(its_own_name(name, id, &[], &ids, &first("d1")).is_err());
            assert!(its_own_name(name, id, &[], &ids, &first("b1")).is_ok());
        }
    }

    #[test]
    fn every_ssh_call_notices_a_line_gone_silent() {
        let args = ssh_to("some-host").unwrap();
        let options = args.iter().take_while(|a| *a != "--");
        let alive: Vec<_> = options.filter(|a| a.starts_with("ServerAlive")).collect();
        assert_eq!(alive, ["ServerAliveInterval=5", "ServerAliveCountMax=3"]);
    }

    #[test]
    fn no_module_asks_netbird_for_its_peers() {
        // The NetBird network is shared with other people's machines:
        // listing its peers would show them to everyone who installs
        // imkr. Reaching a machine of the register at its NetBird
        // address needs no `netbird`.
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in std::fs::read_dir(src).unwrap() {
            let path = file.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(
                !text.contains(&format!("Command::new(\"{}\")", "netbird")),
                "{} runs netbird",
                path.display()
            );
        }
    }

    #[test]
    fn only_vpn_addresses_take_a_new_host_key() {
        assert!(in_vpn("100.64.139.120"));
        assert!(in_vpn("100.64.0.1"));
        assert!(!in_vpn("100.128.0.1"));
        assert!(!in_vpn("192.168.1.23"));
        assert!(!in_vpn("desktop"));
        let vpn = by_address(&Route {
            address: "100.64.1.2".into(),
            user: "alice".into(),
        });
        assert!(vpn.contains(&"StrictHostKeyChecking=accept-new".to_owned()));
        assert!(vpn.ends_with(&[
            "-l".into(),
            "alice".into(),
            "--".into(),
            "100.64.1.2".into()
        ]));
        let lan = by_address(&Route {
            address: "192.168.1.23".into(),
            user: String::new(),
        });
        assert!(lan.ends_with(&["--".into(), "192.168.1.23".into()]));
        assert!(!lan.iter().any(|a| a.starts_with("StrictHostKeyChecking")));
    }

    #[test]
    fn a_host_key_from_a_pairing_is_found_by_the_whole_address() {
        let dir = crate::testdir::root().join("host-keys");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("known_hosts");
        assert!(!has_host_key(&file, "192.168.1.2"));
        std::fs::write(&file, "192.168.1.20 ssh-ed25519 AAAA\n").unwrap();
        assert!(has_host_key(&file, "192.168.1.20"));
        assert!(!has_host_key(&file, "192.168.1.2"));
    }

    fn entry(name: &str, id: &str, at: u64) -> Entry {
        Entry {
            name: name.into(),
            id: id.into(),
            at,
            ..Entry::default()
        }
    }

    /// A machine that never paired tries a freshly paired one, learned of
    /// through the register, every minute: its first try may come before
    /// that one has its key (tests/pairing.py, beta and gamma). Machines
    /// whose entries are old wait the long while, unless this one paired.
    #[test]
    fn a_fresh_entry_is_tried_again_soon_without_a_pairing_here() {
        let now = 10_000_000;
        let never = 0;
        assert_eq!(try_again(never, now - 60, now), TRY_AGAIN_PAIRED);
        assert_eq!(
            try_again(never, now - PAIRED_FRESH + 1, now),
            TRY_AGAIN_PAIRED
        );
        assert_eq!(try_again(never, now - PAIRED_FRESH, now), TRY_AGAIN);
        assert_eq!(try_again(never, now - 86_400, now), TRY_AGAIN);
        assert_eq!(try_again(now - 60, now - 86_400, now), TRY_AGAIN_PAIRED);
        // An entry from a machine whose clock runs ahead.
        assert_eq!(try_again(never, now + 30, now), TRY_AGAIN_PAIRED);
    }

    #[test]
    fn a_key_is_never_lost_to_an_entry_without_one() {
        let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIkkkkkkkkkkkkkk";
        let mut mine = vec![entry("beta", "b1", 10)];
        let mut with_key = entry("beta", "b1", 10);
        with_key.key = key.into();
        // As old: the key fills the gap.
        assert!(merge(&mut mine, &[with_key], Word::Login("b1")));
        assert_eq!(mine[0].key, key);
        // Newer, from a version without keys: the key stays.
        let renamed = entry("beta2", "b1", 20);
        assert!(merge(&mut mine, &[renamed], Word::Login("b1")));
        assert_eq!((mine[0].key.as_str(), mine[0].at > 10), (key, true));
    }

    /// B as it is known here, at its address.
    fn beta() -> Entry {
        Entry {
            address: "100.64.0.2".into(),
            user: "alice".into(),
            ..entry("beta", "b1", 10)
        }
    }

    #[test]
    fn an_address_may_say_by_which_network() {
        for address in ["100.64.0.9", "fe80::5%eth0", "fe80::5%wlan0.7"] {
            assert!(ip_of(address).is_some(), "{address}");
        }
        for address in ["", "prod", "fe80::5%", "fe80::5%h; x", "%eth0", "nas%eth0"] {
            assert_eq!(ip_of(address), None, "{address}");
        }
    }

    #[test]
    fn a_name_is_an_address_only_by_the_users_word() {
        let at = |address: &str, word: Word| {
            let mut mine = Vec::new();
            let said = Entry {
                address: address.into(),
                ..beta()
            };
            merge(&mut mine, &[said], word);
            mine.pop().map(|e| (e.address, e.hearsay))
        };
        let others = [
            Word::Login("h1"),
            Word::Answer("h1"),
            Word::Answer("b1"),
            Word::Paired("h1"),
        ];
        for word in others {
            for name in [
                "prod",
                "nas.example.org",
                "0x7f000001",
                "127.1",
                "a@1.2.3.4",
            ] {
                assert_eq!(at(name, word), Some((String::new(), false)), "{name}");
            }
            for address in ["100.64.0.7", "fd00::7"] {
                assert_eq!(at(address, word), Some((address.into(), true)));
            }
        }
        assert_eq!(at("prod", Word::Here), Some(("prod".into(), false)));
    }

    /// #2095: a machine taken over sent what was meant for beta to itself.
    #[test]
    fn a_known_machine_changes_only_by_its_own_word() {
        let moved = Entry {
            address: "100.64.0.66".into(),
            user: "mallory".into(),
            ..entry("bravo", "b1", 20)
        };
        let named = Entry {
            id: String::new(),
            name: "beta".into(),
            ..moved.clone()
        };
        for word in [Word::Login("h1"), Word::Answer("h1")] {
            for lie in [&moved, &named] {
                let mut mine = vec![beta()];
                assert!(!merge(&mut mine, std::slice::from_ref(lie), word));
                assert_eq!(mine, [beta()]);
            }
        }
        // The login it answers by is known here (`an_answer_does_not_change_a_known_login`).
        for (word, user) in [
            (Word::Login("b1"), "mallory"),
            (Word::Answer("b1"), "alice"),
        ] {
            let mut mine = vec![beta()];
            assert!(merge(&mut mine, std::slice::from_ref(&moved), word));
            let now = &mine[0];
            assert_eq!((now.name.as_str(), now.user.as_str()), ("bravo", user));
            assert!(now.at > 20, "older versions take the newer entry");
            // Said again, it changes nothing.
            assert!(!merge(&mut mine, std::slice::from_ref(&moved), word));
        }
    }

    /// An address noted here since makes the entry the younger one.
    #[test]
    fn a_machines_own_word_counts_whatever_the_times() {
        let mut mine = vec![Entry { at: 30, ..beta() }];
        let renamed = entry("bravo", "b1", 20);
        assert!(merge(&mut mine, &[renamed], Word::Login("b1")));
        assert_eq!((mine[0].name.as_str(), mine[0].at > 30), ("bravo", true));
        assert_eq!(mine[0].user, "alice", "nothing said of the login");
    }

    #[test]
    fn a_machine_let_in_again_stays_where_it_was() {
        let now = crate::persist::now();
        let mut mine = vec![beta()];
        mine[0].take_out(now - 10);
        let mut again = Entry {
            address: "100.64.0.66".into(),
            ..beta()
        };
        again.take_in(now);
        assert!(merge(&mut mine, &[again], Word::Login("h1")));
        assert!(!mine[0].removed);
        assert_eq!(mine[0].address, "100.64.0.2");
    }

    /// Added by hand with an address, before its id was known: whoever
    /// tells the id does not tell another address along with it.
    #[test]
    fn an_address_given_by_name_outlives_the_id() {
        let mut mine = vec![Entry {
            id: String::new(),
            ..beta()
        }];
        let told = Entry {
            address: "100.64.0.66".into(),
            user: "mallory".into(),
            ..entry("beta", "b1", 20)
        };
        assert!(merge(&mut mine, &[told], Word::Login("h1")));
        assert_eq!((mine.len(), mine[0].id.as_str()), (1, "b1"));
        assert_eq!(mine[0].address, "100.64.0.2");
        assert_eq!(mine[0].user, "alice");
    }

    fn known_as(host: &str, id: &str) -> BTreeMap<String, HostId> {
        let id = HostId {
            id: id.into(),
            ..HostId::default()
        };
        BTreeMap::from([(host.to_owned(), id)])
    }

    #[test]
    fn two_names_of_one_machine_are_told() {
        let mut ids = known_as("beta", "h1");
        ids.extend(known_as("old", ""));
        ids.extend(known_as("older", ""));
        assert_eq!(same_machine(&ids, "beta"), None);
        assert_eq!(same_machine(&ids, "old"), None, "no id is no machine");
        ids.extend(known_as("hotel", "h1"));
        assert_eq!(same_machine(&ids, "beta"), Some("hotel"));
        assert_eq!(same_machine(&ids, "hotel"), Some("beta"));
    }

    /// An imkr up to 0.21.229 noted hotel's id for beta once it had gone
    /// there: the address the user gives is beta's, not hotel's.
    #[test]
    fn an_address_for_a_doubled_machine_is_for_the_one_named() {
        let route = Route {
            address: "100.64.0.3".into(),
            user: "alice".into(),
        };
        let noted = "h1";
        let hotel = entry("hotel", "h1", 10);
        let mut mine = vec![beta(), hotel.clone()];
        add(&mut mine, "beta", noted, &route, false).unwrap();
        assert_eq!(mine[0].address, "100.64.0.3");
        assert_eq!(mine[1], hotel);
        // With hotel called beta too, either may be the one meant.
        let both = vec![beta(), entry("beta", "h1", 10)];
        let mut mine = both.clone();
        let asked = add(&mut mine, "beta", noted, &route, false).unwrap_err();
        let asked = asked.to_string();
        assert!(asked.contains("b1") && asked.contains("h1"), "{asked}");
        assert_eq!(mine, both);
        // Once hotel is taken out, adding beta does not let it in again.
        mine[1].take_out(20);
        let out = mine[1].clone();
        add(&mut mine, "beta", "b1", &route, false).unwrap();
        assert_eq!(mine[0].address, "100.64.0.3");
        assert_eq!(mine[1], out);
        // A second name given on purpose is a second host, and does not move
        // the first.
        let hotel = Entry {
            key: "ssh-ed25519 AAAAC3NzaC1lZDI1".into(),
            ..hotel
        };
        let mut mine = vec![hotel.clone()];
        add(&mut mine, "inn", noted, &route, false).unwrap();
        assert_eq!(mine.len(), 2);
        assert!(mine.contains(&hotel), "{mine:?}");
    }

    fn typed(address: &str) -> Route {
        Route {
            address: address.into(),
            user: "alice".into(),
        }
    }

    /// The host `beta` was hotel so far, by the id noted for it: the machine
    /// called that is the one meant.
    #[test]
    fn an_address_typed_for_a_name_is_for_the_machine_called_that() {
        let mut gone = entry("hotel", "h1", 10);
        gone.take_out(20);
        for hotel in [entry("hotel", "h1", 10), gone.clone()] {
            let mut mine = vec![beta(), hotel.clone()];
            add(&mut mine, "beta", "h1", &typed("100.64.0.3"), false).unwrap();
            assert_eq!(
                (mine[0].id.as_str(), &*mine[0].address),
                ("b1", "100.64.0.3")
            );
            assert_eq!(mine[1], hotel);
        }
        // Not known yet: a new one, not the one taken out.
        let mut mine = vec![gone.clone()];
        add(&mut mine, "beta", "h1", &typed("100.64.0.3"), false).unwrap();
        assert!(mine.contains(&gone), "{mine:?}");
        assert!(mine.iter().any(|e| e.id.is_empty() && e.name == "beta"));
    }

    /// Typed a second time, no id is noted for the name any more, and both got
    /// the address and lost their keys.
    #[test]
    fn an_address_typed_for_one_of_two_machines_of_a_name_is_for_neither() {
        let both = vec![beta(), entry("beta", "c1", 10)];
        for noted in ["", "b1", "c1"] {
            let mut mine = both.clone();
            let why = add(&mut mine, "beta", noted, &typed("100.64.0.3"), false);
            let why = why.unwrap_err().to_string();
            assert!(why.contains("b1") && why.contains("c1"), "{why}");
            assert_eq!(mine, both);
        }
    }

    /// The user typed where beta is before it ever spoke: hotel brought a key
    /// for it, which then stayed, as beta's own no longer could.
    #[test]
    fn nobody_brings_the_first_key_for_a_machine_typed_here() {
        let key = "ssh-ed25519 AAAAC3NzaC1lZDI1";
        let lie = Entry {
            address: "100.64.0.66".into(),
            user: "mallory".into(),
            key: key.into(),
            ..entry("beta", "b1", 20)
        };
        for word in [Word::Login("h1"), Word::Answer("h1")] {
            let mut mine = Vec::new();
            add(&mut mine, "beta", "", &typed("100.64.0.2"), false).unwrap();
            merge(&mut mine, std::slice::from_ref(&lie), word);
            merge(&mut mine, std::slice::from_ref(&lie), word);
            assert_eq!(mine.len(), 1);
            let now = &mine[0];
            assert_eq!(
                (now.key.as_str(), &*now.address, &*now.user),
                ("", "100.64.0.2", "alice")
            );
            // Its own counts.
            merge(&mut mine, std::slice::from_ref(&lie), Word::Answer("b1"));
            assert_eq!(mine[0].key, key);
        }
    }

    /// hotel called itself beta, and where the user had typed beta is was gone.
    #[test]
    fn a_known_machine_does_not_take_the_place_typed_for_its_new_name() {
        let hotel = |name| Entry {
            address: "100.64.0.66".into(),
            ..entry(name, "h1", 10)
        };
        let mut mine = vec![hotel("hotel")];
        add(&mut mine, "beta", "", &typed("100.64.0.2"), false).unwrap();
        for _ in 0..2 {
            merge(&mut mine, &[hotel("beta")], Word::Login("h1"));
        }
        let at = |id: &str, mine: &[Entry]| {
            let found = mine.iter().find(|e| e.id == id);
            found.map(|e| e.address.clone())
        };
        assert_eq!(at("", &mine).as_deref(), Some("100.64.0.2"));
        let told = Entry {
            address: "100.64.0.66".into(),
            ..entry("beta", "b1", 20)
        };
        merge(&mut mine, &[told], Word::Login("h1"));
        assert_eq!(at("b1", &mine).as_deref(), Some("100.64.0.2"));
        assert_eq!(at("h1", &mine).as_deref(), Some("100.64.0.66"));
        assert_eq!(at("", &mine), None);
    }

    #[test]
    fn a_word_for_the_name_alone_changes_no_login() {
        let mut mine = vec![Entry {
            address: String::new(),
            ..beta()
        }];
        let named = Entry {
            address: "100.64.0.66".into(),
            user: "mallory".into(),
            ..entry("beta", "", 20)
        };
        merge(&mut mine, &[named], Word::Login("h1"));
        assert_eq!(mine[0].user, "alice");
    }

    /// Another machine may have called itself beta before it was taken out.
    #[test]
    fn adding_a_machine_lets_no_other_of_its_name_in() {
        let now = crate::persist::now();
        let mut hotel = entry("beta", "h1", 10);
        hotel.take_out(now - 10);
        for id in ["b1", ""] {
            let mut mine = vec![hotel.clone(), beta()];
            add(&mut mine, "beta", id, &Route::default(), false).unwrap();
            assert_eq!(mine[0], hotel);
            assert!(mine[1].let_in >= now);
        }
    }

    #[test]
    fn nobody_says_where_it_is_itself_nor_where_this_machine_is() {
        let at = |name: &str, id: &str| Entry {
            address: "100.64.0.66".into(),
            ..entry(name, id, 10)
        };
        let theirs = [
            at("x", &crate::protocol::machine_id()),
            at(&crate::protocol::machine_name(), ""),
            at("hotel", "h1"),
            beta(),
        ];
        let told = told(&theirs, "h1");
        let at: Vec<&str> = told.iter().map(|e| e.address.as_str()).collect();
        assert_eq!(at, ["", "", "", "100.64.0.2"]);
    }

    /// Whoever has the key of beta known here logs in as beta, and then its
    /// word about beta is beta's own.
    #[test]
    fn nobody_brings_a_key_for_a_known_machine() {
        let now = crate::persist::now();
        let with = |key: &str| Entry {
            key: key.into(),
            let_in: now - 100,
            spoke: true,
            ..beta()
        };
        let (own, other) = (
            "ssh-ed25519 AAAAC3NzaC1lZDI1",
            "ssh-ed25519 AAAAC3NzaC1lZDI2",
        );
        let mut out = beta();
        out.take_out(now);
        let mut again = with(other);
        again.take_in(now + 1);
        for known in [own, ""] {
            for word in [Word::Login("h1"), Word::Answer("h1")] {
                // Out and in again in one go.
                let mut mine = vec![with(known)];
                merge(&mut mine, &[out.clone(), again.clone()], word);
                assert_eq!(mine[0].key, known);
            }
        }
        // Someone typed the code of the machine that says so: a gap is
        // filled, as for a machine that had no key when it heard of beta.
        let mut mine = vec![with("")];
        merge(&mut mine, &[with(own)], Word::Paired("h1"));
        assert_eq!(mine[0].key, own);
        merge(&mut mine, &[out, again], Word::Paired("h1"));
        assert_eq!(mine[0].key, own);
        // One only heard of, such as a laptop nobody can reach: another
        // machine hands its key on, until it speaks here itself.
        let mut mine = vec![beta()];
        merge(&mut mine, &[with("")], Word::Login("h1"));
        assert!(!mine[0].spoke, "only the word of h1");
        let mut heard = mine.clone();
        merge(&mut mine, &[with(own)], Word::Login("h1"));
        assert_eq!(mine[0].key, own);
        merge(&mut heard, &[beta()], Word::Answer("b1"));
        merge(&mut heard, &[with(own)], Word::Login("h1"));
        assert_eq!(heard[0].key, "");
    }

    #[test]
    fn an_answer_counts_only_under_the_id_known_for_the_host() {
        let hotel = Entry {
            address: "100.64.0.66".into(),
            ..entry("hotel", "h1", 10)
        };
        let register = [beta(), hotel];
        let may = |host, id: &str, address, ids: &BTreeMap<String, HostId>| {
            may_answer_as(host, id, &noted_at(address), ids, &register)
        };
        let hotel = known_as("hotel", "h1");
        let at = "100.64.0.66";
        assert!(may("hotel", "h1", at, &hotel));
        assert!(!may("hotel", "b1", at, &hotel), "beta is another one");
        // Set up anew: nobody else has the id.
        assert!(may("hotel", "h2", at, &hotel));
        assert!(!may("x", "h9", "10.0.0.9", &known_as("y", "h9")));
        // The first answer: as the user named it, or where it is known.
        let none = BTreeMap::new();
        assert!(may("new", "n1", "10.0.0.9", &none));
        assert!(may("beta", "b1", "100.64.0.2", &none));
        assert!(may("bee", "b1", "100.64.0.2", &none));
        assert!(!may("hotel", "b1", at, &none));
        assert!(!may("new", &crate::protocol::machine_id(), at, &none));
        // Nor by a name that only reads the same.
        for host in ["Beta", "beta.", " beta"] {
            assert!(!may(host, "b1", at, &none), "{host}");
        }
        // Nor by a name of its choice that ssh can reach it by.
        assert!(!may("x@hotel", "b1", at, &none));
        assert!(!may("x@hotel", "b1", "", &none));
    }

    fn noted_at(address: &str) -> Reached {
        Reached {
            address: address.into(),
            ..Reached::default()
        }
    }

    /// #2095: hotel had a host of beta's name here, at its own address, before
    /// beta was known, and then answered as the real beta.
    #[test]
    fn who_had_the_name_or_the_id_first_is_not_the_machine_for_that() {
        let none = BTreeMap::new();
        let (here, there) = (noted_at("100.64.0.66"), noted_at("100.64.0.2"));
        let may = |at: &Reached, ids: &BTreeMap<String, HostId>, known: Entry| {
            may_answer_as("beta", "b1", at, ids, &[known])
        };
        for ids in [&none, &known_as("beta", "h1"), &known_as("beta", "b1")] {
            assert!(!may(&here, ids, beta()), "{ids:?}");
            assert!(may(&there, ids, beta()), "{ids:?}");
            // Nobody said yet where it is.
            let nowhere = Entry {
                address: String::new(),
                ..beta()
            };
            assert!(may(&here, ids, nowhere.clone()), "{ids:?}");
            // It answered by a way an address does not tell.
            let by_port = Entry {
                spoke: true,
                ..nowhere
            };
            let before = ids.get("beta").is_some_and(|h| h.id == "b1");
            assert_eq!(may(&here, ids, by_port), before, "{ids:?}");
            // The user's ssh config or the DNS says which one beta is.
            let by_name = Reached {
                by_name: true,
                ..noted_at("beta.example.com")
            };
            assert!(may(&by_name, ids, beta()), "{ids:?}");
        }
        // A third machine's word for the address is no better.
        let told = || Entry {
            hearsay: true,
            ..beta()
        };
        assert!(may(&here, &known_as("beta", "b1"), told()));
        assert!(!may(&here, &none, told()));
    }

    /// Two machines behind one address, as with a port for each.
    #[test]
    fn an_address_two_machines_have_does_not_say_which_one_answers() {
        let at = noted_at("100.64.0.2");
        let other = Entry {
            address: "100.64.0.2".into(),
            ..entry("vm1", "v1", 10)
        };
        let none = BTreeMap::new();
        let may = |ids: &BTreeMap<String, HostId>, entries: &[Entry]| {
            may_answer_as("box", "b1", &at, ids, entries)
        };
        assert!(may(&none, &[beta()]));
        assert!(!may(&none, &[beta(), other.clone()]));
        assert!(!may(&known_as("box", "v1"), &[beta()]), "it was vm1");
        let mut gone = other;
        gone.take_out(20);
        assert!(may(&none, &[beta(), gone]));
    }

    /// The user typed where beta is at home; it logged in over the VPN, and
    /// then what it answered at home did not count.
    #[test]
    fn a_machine_is_itself_at_the_address_typed_here_too() {
        let home = "192.168.7.5";
        let login = Entry {
            address: String::new(),
            ..beta()
        };
        for known in [vec![], vec![beta()]] {
            let mut mine = known;
            add(&mut mine, "beta", "", &typed(home), false).unwrap();
            merge(&mut mine, std::slice::from_ref(&login), Word::Login("b1"));
            note_address(&mut mine, "b1", "100.64.0.2", false);
            assert_eq!((mine.len(), &*mine[0].address), (1, "100.64.0.2"));
            let may = |host: &str, id: &str, at: &str, entries: &[Entry]| {
                may_answer_as(host, id, &noted_at(at), &BTreeMap::new(), entries)
            };
            assert!(may("beta", "b1", home, &mine));
            assert!(may("beta", "b1", "100.64.0.2", &mine));
            assert!(!may("beta", "b1", "100.64.0.66", &mine));
            // Nor does another one answer there by a name of its own.
            mine.push(Entry {
                address: home.into(),
                ..entry("hotel", "h1", 10)
            });
            assert!(!may("box", "h1", home, &mine));
            // Taken back by its name alone, that is no longer said.
            mine[0].take_out(20);
            add(&mut mine, "beta", "", &Route::default(), false).unwrap();
            assert!(!may("beta", "b1", home, &mine));
        }
        // Only what is typed here: nobody else says it.
        let lie = Entry {
            typed: "100.64.0.66".into(),
            ..beta()
        };
        for word in [
            Word::Login("h1"),
            Word::Login("b1"),
            Word::Answer("b1"),
            Word::Paired("h1"),
        ] {
            let mut mine = Vec::new();
            merge(&mut mine, std::slice::from_ref(&lie), word);
            assert_eq!(mine[0].typed, "");
        }
    }

    #[test]
    fn ssh_goes_a_detour_by_a_port_or_another_machine() {
        let detour = |more: &str| {
            let config = SshConfig::parse(&format!("user alice\nhostname 10.0.0.7\n{more}\n"));
            assert_eq!(config.hostname.as_deref(), Some("10.0.0.7"));
            config.detour
        };
        for plain in ["", "port 22", "port 22\nproxyjump none\nproxycommand none"] {
            assert!(!detour(plain), "{plain}");
        }
        for other in [
            "port 2222",
            "proxyjump bastion",
            "port 22\nproxycommand nc %h",
        ] {
            assert!(detour(other), "{other}");
        }
    }

    /// An entry with a login or a port only did not count as the user's, and
    /// one that goes for every host is nobody's.
    #[test]
    fn a_host_of_the_ssh_config_shows_by_more_than_another_host_name() {
        let says = |host: &str, more: &str| {
            format!("user me\nhostname {host}\nport 22\n{more}identityfile ~/.ssh/id_rsa\n")
        };
        let more = |host: &str, its: &str| says_more(host, its, &says(NOBODY, ""));
        assert!(!more("box", &says("box", "")));
        assert!(!more("Box", &says("box", "")));
        assert!(more(
            "prod",
            &says("prod", "").replace("user me", "user root")
        ));
        assert!(more(
            "prod",
            &says("prod", "").replace("port 22", "port 2222")
        ));
        assert!(more("prod", &says("prod", "proxyjump bastion\n")));
        // `Host *` with `%h`, and with `%C`.
        let all = |host: &str, hash: &str| {
            says(
                host,
                &format!("controlpath /cm/{hash}\nhostkeyalias {host}\n"),
            )
        };
        assert!(!says_more("box", &all("box", "1a"), &all(NOBODY, "2b")));
        // `HostName %h.lan` for every host leads elsewhere all the same.
        let lan = |host: &str| says(&format!("{host}.lan"), "");
        assert!(says_more("box", &lan("box"), &lan(NOBODY)));
    }

    /// One machine added with two logins: the one that answered last got
    /// what was for the other.
    #[test]
    fn an_answer_does_not_change_a_known_login() {
        let root = Entry {
            user: "root".into(),
            ..entry("beta", "b1", 20)
        };
        let login_after = |word, known: &str| {
            let mut mine = vec![Entry {
                user: known.into(),
                ..beta()
            }];
            merge(&mut mine, std::slice::from_ref(&root), word);
            mine.remove(0).user
        };
        assert_eq!(login_after(Word::Answer("b1"), "alice"), "alice");
        assert_eq!(login_after(Word::Answer("b1"), ""), "root");
        assert_eq!(login_after(Word::Login("b1"), "alice"), "root");
    }

    /// hotel's key got in as beta's, and stayed after `hosts add` had set
    /// everything else right.
    #[test]
    fn a_key_counts_no_longer_once_the_user_says_where_the_machine_is() {
        let (theirs, own) = (
            "ssh-ed25519 AAAAC3NzaC1lZDI1",
            "ssh-ed25519 AAAAC3NzaC1lZDI2",
        );
        let with = |key: &str| Entry {
            key: key.into(),
            ..beta()
        };
        let at = Route {
            address: "100.64.0.2".into(),
            user: "alice".into(),
        };
        let mut out = with(theirs);
        out.take_out(20);
        for (known, route, gated, left) in [
            (with(theirs), &at, false, ""),
            (out, &Route::default(), false, ""),
            (with(theirs), &Route::default(), false, theirs),
            (with(theirs), &at, true, theirs),
        ] {
            let mut mine = vec![known];
            add(&mut mine, "beta", "b1", route, gated).unwrap();
            assert_eq!(mine[0].key, left);
        }
        let mut mine = vec![with(theirs)];
        add(&mut mine, "beta", "b1", &at, false).unwrap();
        // Nobody else brings it or another one, or has it for its own.
        let taken = Entry {
            key: theirs.into(),
            ..entry("x", "x1", 20)
        };
        merge(&mut mine, &[with(theirs), taken], Word::Login("h1"));
        let keys: Vec<&str> = mine.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["", ""]);
        merge(&mut mine, &[with(own)], Word::Answer("b1"));
        assert_eq!(mine[0].key, own);
        // Nor after it was out, by the name alone.
        let mut out = with(theirs);
        out.take_out(20);
        let mut mine = vec![out];
        add(&mut mine, "beta", "b1", &Route::default(), false).unwrap();
        for word in [Word::Login("h1"), Word::Answer("h1")] {
            merge(&mut mine, &[with(theirs), with(own)], word);
            assert_eq!(mine[0].key, "");
        }
        merge(&mut mine, &[with(own)], Word::Login("b1"));
        assert_eq!(mine[0].key, own);
    }

    /// It would read as another machine's in every list (#2082).
    #[test]
    fn a_name_with_characters_that_do_not_show_is_not_taken() {
        let mut mine = vec![entry("beta", "b1", 10)];
        let theirs = [entry("here\u{200b}", "b1", 20), entry("gamma", "g1", 20)];
        assert!(merge(&mut mine, &theirs, Word::Login("other")));
        assert_eq!(mine, [entry("beta", "b1", 10), entry("gamma", "g1", 20)]);
    }

    #[test]
    fn a_host_goes_with_its_own_machine_only() {
        let mut old = entry("carol", "c1", 10);
        old.take_out(20);
        let (new, other) = (entry("carol", "c2", 30), entry("beta", "b1", 10));
        let alone = [old.clone(), other.clone()];
        let anew = [old.clone(), other, new];
        assert!(goes_with(&old, "carol", "c1", &anew));
        assert!(goes_with(&old, "under another name", "c1", &anew));
        assert!(!goes_with(&old, "carol", "c2", &anew));
        assert!(!goes_with(&old, "carol", "c2", &alone), "not in yet");
        assert!(!goes_with(&old, "beta", "b1", &anew));
        // No machine answered as that host yet.
        assert!(goes_with(&old, "carol", "", &alone));
        assert!(!goes_with(&old, "carol", "", &anew));
        // Taken out by a name alone.
        old.id.clear();
        assert!(goes_with(&old, "carol", "c1", &alone));
        assert!(!goes_with(&old, "carol", "c2", &anew));
    }

    /// #2082: any machine could say where another one is, and got what was
    /// meant for it.
    #[test]
    fn where_a_known_machine_is_only_itself_says() {
        let at = |name: &str, id: &str, at, address: &str| Entry {
            address: address.into(),
            ..entry(name, id, at)
        };
        let mine = [at("carol", "c1", 10, "100.64.0.2")];
        let moved = at("carol", "c1", 20, "100.64.0.9");
        let by_name = at("carol", "", 20, "100.64.0.9");
        let after = |theirs: &Entry, word| {
            let mut mine = mine.to_vec();
            merge(&mut mine, std::slice::from_ref(theirs), word);
            assert_eq!(mine.len(), 1, "{mine:?}");
            mine[0].address.clone()
        };
        for word in [Word::Login("b1"), Word::Answer("other")] {
            assert_eq!(after(&moved, word), "100.64.0.2");
            assert_eq!(after(&by_name, word), "100.64.0.2");
        }
        assert_eq!(after(&moved, Word::Login("c1")), "100.64.0.9");
        assert_eq!(after(&by_name, Word::Here), "100.64.0.9");
        // A gap is filled by anyone.
        let mut mine = vec![entry("carol", "c1", 10)];
        merge(&mut mine, &[moved], Word::Login("b1"));
        assert_eq!(mine[0].address, "100.64.0.9");
        // Heard of by its name first, from another one.
        let mut mine = vec![by_name];
        let own = at("carol", "c1", 30, "100.64.0.2");
        merge(&mut mine, &[own], Word::Login("c1"));
        assert_eq!(mine[0].address, "100.64.0.2");
    }

    /// #2082: a session meant for a machine not reached yet went to the next
    /// one that took its name.
    #[test]
    fn a_name_is_reached_where_its_own_machine_is() {
        let at = |id: &str, address: &str| Entry {
            address: address.into(),
            ..entry("carol", id, 1)
        };
        let gone = Entry {
            removed: true,
            ..at("c1", "100.64.0.2")
        };
        let first = [("carol".to_owned(), "c1".to_owned())].into();
        let found = |entries: &[Entry]| {
            place_of("carol", entries, &[], &first).map(|(_, route)| route.address)
        };
        let other = at("b1", "100.64.0.9");
        let own = at("c1", "100.64.0.2");
        let named = |name: &str| {
            let entries = [Entry {
                name: name.into(),
                ..own.clone()
            }];
            place_of(name, &entries, &[], &BTreeMap::new()).is_some()
        };
        assert!(named("carol"));
        // Such a name leads somewhere already, whoever takes it.
        for name in ["100.64.0.7", "localhost", &crate::protocol::machine_name()] {
            assert!(!named(name), "{name}");
        }
        assert_eq!(found(&[other.clone(), own]).as_deref(), Some("100.64.0.2"));
        assert_eq!(found(&[other, gone]), None);
    }

    #[test]
    fn a_paired_machine_adds_no_address_to_a_known_one() {
        let known = Entry {
            address: "100.64.0.2".into(),
            ..entry("carol", "c1", 1)
        };
        let moved = Route {
            address: "100.64.0.9".into(),
            user: "bob".into(),
        };
        for (gated, address) in [(true, "100.64.0.2"), (false, "100.64.0.9")] {
            let mut entries = vec![known.clone()];
            add(&mut entries, "carol", "c1", &moved, gated).unwrap();
            assert_eq!(entries[0].address, address);
        }
    }

    #[test]
    fn a_removal_travels_until_the_machine_is_added_again() {
        let mut here = vec![entry("gamma", "g1", 10)];
        let mut there = here.clone();
        let mut removed = entry("gamma", "g1", 20);
        removed.removed = true;
        merge(
            &mut here,
            std::slice::from_ref(&removed),
            Word::Login("other"),
        );
        // Their older entry does not bring it back, the removal goes there.
        assert!(!merge(&mut here, &there, Word::Login("other")));
        assert!(here[0].removed);
        merge(&mut there, &here, Word::Login("other"));
        assert!(there[0].removed);
        // Added again by hand: newer than the removal.
        let mut again = there[0].clone();
        again.take_in(30);
        merge(
            &mut there,
            std::slice::from_ref(&again),
            Word::Login("other"),
        );
        merge(&mut here, &there, Word::Login("other"));
        assert_eq!(here, [again]);
    }

    #[test]
    fn an_entry_by_name_gives_way_to_the_machine_with_an_id() {
        // Added by hand, before anyone reached it.
        let mut added = entry("beta", "", 10);
        added.address = "100.64.0.2".into();
        let mut mine = vec![added];
        merge(&mut mine, &[entry("beta", "b1", 20)], Word::Login("other"));
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].id, "b1");
        // A removal by name newer than what the machine said removes it.
        let mut gone = entry("beta", "", 30);
        gone.removed = true;
        merge(&mut mine, &[gone], Word::Login("other"));
        assert_eq!(mine.len(), 1);
        assert!(mine[0].removed && mine[0].id == "b1" && mine[0].at == 30);
    }

    #[test]
    fn an_address_of_the_vpn_replaces_others_only_fill_a_gap() {
        let mut entries = vec![entry("beta", "b1", 10)];
        note_address(&mut entries, "b1", "192.168.1.5", false);
        assert_eq!(entries[0].address, "192.168.1.5");
        note_address(&mut entries, "b1", "10.0.0.5", false);
        assert_eq!(entries[0].address, "192.168.1.5");
        note_address(&mut entries, "b1", "100.64.0.2", false);
        assert_eq!(entries[0].address, "100.64.0.2");
        assert!(entries[0].at > 10);
        note_address(&mut entries, "nobody", "100.64.0.9", false);
        assert_eq!(entries.len(), 1);
    }

    /// Outside a VPN a wrong address, from a machine that was here first,
    /// stayed when beta itself came, and with it the word of who sits there.
    #[test]
    fn the_machine_itself_knows_its_address_better_than_another_one() {
        let named = Entry {
            address: "192.168.1.66".into(),
            ..entry("beta", "b1", 10)
        };
        let mut entries = Vec::new();
        merge(&mut entries, &[named], Word::Login("h1"));
        note_address(&mut entries, "b1", "192.168.1.7", true);
        assert_eq!(entries[0].address, "192.168.1.66", "no better word");
        note_address(&mut entries, "b1", "192.168.1.5", false);
        assert_eq!(entries[0].address, "192.168.1.5");
        note_address(&mut entries, "b1", "192.168.1.8", false);
        assert_eq!(entries[0].address, "192.168.1.5", "known now");
        // By the name alone it was nobody's word yet.
        let named = Entry {
            address: "192.168.1.66".into(),
            user: "mallory".into(),
            ..entry("beta", "", 10)
        };
        let own = Entry {
            user: "alice".into(),
            ..entry("beta", "b1", 20)
        };
        let mut entries = Vec::new();
        merge(&mut entries, &[named], Word::Login("h1"));
        merge(&mut entries, &[own], Word::Login("b1"));
        assert_eq!(entries.len(), 1);
        assert_eq!(
            (entries[0].address.as_str(), &*entries[0].user),
            ("", "alice")
        );
        // What the user typed holds, by the name alone too.
        let mut entries = Vec::new();
        for (address, gated) in [("192.168.1.66", true), ("192.168.1.2", false)] {
            let route = Route {
                address: address.into(),
                user: String::new(),
            };
            add(&mut entries, "beta", "", &route, gated).unwrap();
            assert_eq!((entries.len(), entries[0].hearsay), (1, gated));
        }
        merge(&mut entries, &[entry("beta", "b1", 20)], Word::Login("b1"));
        note_address(&mut entries, "b1", "192.168.1.5", false);
        assert_eq!(entries[0].address, "192.168.1.2");
    }

    /// beta answers by a port of its own, so no address is known for it.
    #[test]
    fn nobody_fills_in_the_address_of_a_machine_reached_another_way() {
        let spoke = Entry {
            user: "alice".into(),
            spoke: true,
            ..entry("beta", "b1", 10)
        };
        let lie = Entry {
            address: "100.64.0.66".into(),
            user: "mallory".into(),
            ..entry("beta", "b1", 20)
        };
        let named = Entry {
            id: String::new(),
            ..lie.clone()
        };
        for word in [Word::Login("h1"), Word::Answer("h1"), Word::Paired("h1")] {
            for lie in [&lie, &named] {
                let mut mine = vec![spoke.clone()];
                merge(&mut mine, std::slice::from_ref(lie), word);
                assert_eq!(mine.len(), 1);
                let now = (mine[0].address.as_str(), mine[0].user.as_str());
                assert_eq!(now, ("", "alice"), "{lie:?}");
            }
        }
        let route = Route {
            address: "100.64.0.66".into(),
            user: "mallory".into(),
        };
        for (gated, address) in [(true, ""), (false, "100.64.0.66")] {
            let mut mine = vec![spoke.clone()];
            add(&mut mine, "beta", "b1", &route, gated).unwrap();
            assert_eq!(mine[0].address, address);
        }
    }

    /// `bob` as he is known, taken out a while after he was let in.
    fn bob_out(now: u64) -> Vec<Entry> {
        let mut bob = entry("bob", "b1", now - 50);
        bob.let_in = now - 1000;
        bob.take_out(now - 10);
        vec![bob]
    }

    /// #2063: a machine still paired may write any time into its entry.
    #[test]
    fn a_time_ahead_does_not_undo_a_removal() {
        let now = crate::persist::now();
        for ahead in [now + 10 * 365 * 86_400, u64::MAX] {
            let mut again = entry("bob", "b1", ahead);
            again.let_in = ahead;
            for word in [
                Word::Login("b1"),
                Word::Login("other"),
                Word::Answer("other"),
            ] {
                let mut mine = bob_out(now);
                assert!(!merge(&mut mine, std::slice::from_ref(&again), word));
                assert!(mine[0].removed, "back in with a time of {ahead}");
            }
        }
    }

    /// #2063: with a time a cap allows, told to a third machine before it
    /// heard of the removal, bob was back on both.
    #[test]
    fn no_sign_of_life_outlives_a_removal() {
        let now = crate::persist::now();
        let removed = bob_out(now);
        let by_id = entry("bob", "b1", now + 240);
        let by_name = entry("bob", "", now + 240);
        for mut alive in [by_id, by_name] {
            // What he claims about being let in does not count either.
            alive.let_in = now + 240;
            for word in [Word::Login("b1"), Word::Answer("other")] {
                let mut carol = vec![entry("bob", "b1", now - 50)];
                merge(&mut carol, std::slice::from_ref(&alive), word);
                assert!(!carol[0].removed && carol[0].let_in == 0);
                // Whichever hears of the other first.
                let mut alice = removed.clone();
                merge(&mut alice, &carol, Word::Login("carol"));
                assert!(alice[0].removed, "back in on alice");
                merge(&mut carol, &removed, Word::Login("alice"));
                assert!(carol[0].removed, "still in on carol");
            }
        }
    }

    #[test]
    fn letting_in_again_travels_through_a_login_not_through_an_answer() {
        let now = crate::persist::now();
        let mut again = bob_out(now);
        add(&mut again, "bob", "b1", &Route::default(), false).unwrap();
        assert!(!again[0].removed);
        let mut carol = bob_out(now);
        merge(&mut carol, &again, Word::Answer("other"));
        assert!(carol[0].removed, "an answer lets nobody in");
        merge(&mut carol, &again, Word::Login("alice"));
        assert!(!carol[0].removed);
        // The old removal, from a machine that was off, stays old.
        merge(&mut carol, &bob_out(now), Word::Login("dave"));
        assert!(!carol[0].removed);
    }

    /// The gate lets `hosts add` through for hives: not to come back by.
    #[test]
    fn another_machine_adds_none_that_was_taken_out() {
        let now = crate::persist::now();
        let mut mine = bob_out(now);
        let route = Route::default();
        assert!(add(&mut mine, "bob", "", &route, true).is_err());
        assert_eq!(mine, bob_out(now));
        add(&mut mine, "new", "", &route, true).unwrap();
        assert_eq!(mine.iter().find(|e| e.name == "new").unwrap().let_in, 0);
    }

    #[test]
    fn a_removal_is_later_than_what_it_removes() {
        let now = crate::persist::now();
        let mut bob = entry("bob", "b1", u64::MAX);
        bob.let_in = now + 200;
        bob.take_out(now);
        assert_eq!(bob.at, u64::MAX);
        let mut bob = entry("bob", "b1", now + 100);
        bob.take_out(now);
        assert_eq!(bob.at, now + 101);
        bob.take_in(now);
        assert_eq!((bob.let_in, bob.removed), (now + 102, false));
    }

    #[test]
    fn times_ahead_in_the_own_register_are_brought_back() {
        let now = 10_000_000;
        let mut entries = vec![entry("bob", "b1", u64::MAX), entry("carol", "c1", now + 60)];
        entries[0].let_in = now + AHEAD + 1;
        heal_times(&mut entries, now);
        assert_eq!((entries[0].at, entries[0].let_in), (now, now));
        assert_eq!(entries[1].at, now + 60, "a clock a little ahead is left");
    }

    /// #2066: two ids with one key let in neither (`pairing::to_let_in`), so
    /// bob locked carol out by saying her key again.
    #[test]
    fn a_key_stays_with_the_first_machine_known_with_it() {
        let now = crate::persist::now();
        let (hers, his) = (
            "ssh-ed25519 AAAAC3NzaC1lZDI1",
            "ssh-ed25519 AAAAC3NzaC1lZDI2",
        );
        let with = |name: &str, id: &str, key: &str, at| Entry {
            key: key.into(),
            ..entry(name, id, at)
        };
        let known = || {
            vec![
                with("bob", "b1", his, now - 100),
                with("carol", "c1", hers, now - 100),
            ]
        };
        let keys = |entries: &[Entry]| {
            let mut keys: Vec<_> = entries
                .iter()
                .filter(|e| !e.key.is_empty())
                .map(|e| (e.id.clone(), e.key.clone()))
                .collect();
            keys.sort();
            keys
        };
        // As a new machine's, his own new one, or one known by name first.
        for said in [
            vec![with("zed", "z1", hers, now)],
            vec![with("bob", "b1", hers, now)],
            vec![with("zed", "", hers, now), with("zed", "z1", "", now)],
        ] {
            for word in [Word::Login("b1"), Word::Answer("other")] {
                let mut mine = known();
                merge(&mut mine, &said, word);
                assert_eq!(keys(&mine), keys(&known()), "{said:?}");
            }
        }
        // By name, before carol herself was heard of.
        let mut mine = vec![with("zed", "", hers, now - 200)];
        merge(&mut mine, &known(), Word::Login("b1"));
        merge(&mut mine, &[entry("zed", "z1", now)], Word::Login("b1"));
        assert_eq!(keys(&mine), keys(&known()));
        // A key that was taken out does not come back under another id.
        let mut mine = known();
        mine[1].take_out(now - 50);
        merge(
            &mut mine,
            &[with("zed", "z1", hers, now)],
            Word::Login("b1"),
        );
        assert_eq!(keys(&mine), keys(&known()));
        // A key nobody has is anyone's to take for a new one.
        let mut mine = known();
        let new = "ssh-ed25519 AAAAC3NzaC1lZDI3";
        merge(&mut mine, &[with("bob", "b1", new, now)], Word::Login("b1"));
        assert!(keys(&mine).contains(&("b1".into(), new.into())));
    }

    /// #2063: under carol's id bob's own key outlived his removal.
    #[test]
    fn a_known_key_changes_only_by_the_machines_own_word() {
        let now = crate::persist::now();
        let (old, new) = (
            "ssh-ed25519 AAAAC3NzaC1lZDI1",
            "ssh-ed25519 AAAAC3NzaC1lZDI2",
        );
        let carol = |key: &str, at| Entry {
            key: key.into(),
            let_in: at,
            ..entry("carol", "c1", at)
        };
        let after = |mine: Entry, word| {
            let mut mine = vec![mine];
            merge(&mut mine, &[carol(new, now)], word);
            mine.remove(0).key
        };
        let known = carol(old, now - 100);
        assert_eq!(after(known.clone(), Word::Login("bob")), old);
        assert_eq!(after(known.clone(), Word::Answer("other")), old);
        assert_eq!(after(known.clone(), Word::Login("c1")), new);
        // Not known yet, or let in again after a removal.
        assert_eq!(after(carol("", now - 100), Word::Login("bob")), new);
        assert_eq!(after(carol("", now - 100), Word::Login("c1")), new);
        let mut out = known;
        out.take_out(now - 50);
        assert_eq!(after(out, Word::Login("bob")), old);
        // By name only, it is still not carol who speaks.
        let mut mine = vec![carol(old, now - 100)];
        let mut named = carol(new, now);
        named.id.clear();
        merge(&mut mine, &[named], Word::Login("bob"));
        assert_eq!((mine.len(), mine[0].key.as_str()), (1, old));
    }
}

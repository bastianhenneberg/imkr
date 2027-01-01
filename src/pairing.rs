//! Pairing machines with a code: a new machine comes in with one
//! confirmed pairing, without anyone copying keys into `authorized_keys`.
//!
//! `imkr hosts pair` on a machine already in opens a listener on its VPN
//! address (or 127.0.0.1, or with `--listen` a LAN address) for ten minutes
//! and shows a code; `imkr hosts join ADDRESS` on the new one asks for it and
//! proves over TLS that both know it (`channel`), then sends its machine key
//! (`~/.ssh/imkr-<id>`, see `key_file`, made if missing) and its register.
//! Both take the other's key and register, and each lets the other in. The
//! keys then travel with the register (`machines::Entry::key`), and every
//! machine that gets one lets that machine in too; `imkr hosts rm` leaves a
//! removal that takes the key out everywhere.
//!
//! Who takes keys at all: only a paired machine (`paired`, it has a key of
//! its own). One reached only by a login set up by hand, such as a server,
//! never stores the keys of others nor touches `authorized_keys`.
//!
//! Who may hand on keys: a register joined on the side that was asked
//! (`machines::tell_hosts`) came from a machine that just logged in here —
//! by hand-set key it has a shell anyway, by a key of ours it was paired.
//! A register joined on the asking side (`machines::learn_from`) loses its
//! keys: answering does not prove the machine may get in here.
//!
//! In `authorized_keys` imkr writes and removes only its own lines, those
//! with `imkr:<machine id>` after the key. Each runs `imkr gate <id>`
//! (`command=`, `restrict,pty`), which lets through only commands in the
//! form imkr itself sends over ssh (`client::remote_command_with`), never
//! a shell, scp or a forwarded port. It does not make a paired machine
//! harmless: `imkr send`, `run` and `new -- CMD` type into panes and start
//! programs, which is what imkr is for.

use crate::channel::{self, Code, Purpose};
use crate::locks::Recover;
use crate::machines::{self, Entry};
use crate::remote::Response;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::{BufReader, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// Where `imkr hosts pair` listens unless told otherwise: the next after
/// the two of `imkr remote`, which may serve on the same address (#2056).
pub const PORT: u16 = crate::remote_tls::TLS_PORT + 1;
/// How long a pairing code is good for, in seconds.
const PAIR_FOR: u64 = 600;
/// Wrong codes before the pairing ends.
const PAIR_TRIES: u32 = 5;
/// Where the new machine introduces itself once the code is proven.
const JOIN_PATH: &str = "/machine/join";
/// The word after the key that marks imkr's own lines.
const MARK: &str = "imkr:";
/// Set by `imkr gate` for the command it lets through: the paired machine
/// that logged in, as its key says, not as it tells.
pub const GATED_ENV: &str = "IMKR_GATED";

/// Set next to `GATED_ENV` by the gate, for the command it lets through and
/// what that one starts. No imkr up to 0.21.228 sets it.
const HOLDS_ENV: &str = "IMKR_GATED_HERE";

/// Decides once, at the start, whether `GATED_ENV` is meant for this process.
/// An imkr up to 0.21.228 left it to the sessions a paired machine started:
/// there what runs in a pane has it, and what the server runs, such as the
/// report to a bee's keeper. Those were not asked for by the line that came
/// in by ssh. Whatever is not known to be left over counts, so also a line
/// with a word the login shell may change (zsh makes a path of `=true`), and
/// one that started no session: an `imkr mcp` from before the update runs this
/// imkr with what that machine tells it.
pub fn settle_gate() {
    if std::env::var_os(GATED_ENV).is_none() {
        return;
    }
    let own: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let line = std::env::var("SSH_ORIGINAL_COMMAND").unwrap_or_default();
    let kept = |c: char| c.is_ascii_alphanumeric() || "-_./:@+".contains(c);
    let another = asked(&line).is_some_and(|(_, args)| {
        args != own && args.iter().all(|arg| arg.chars().all(kept)) && starts_session(args)
    });
    let left_over = another && std::env::var_os(HOLDS_ENV).is_none();
    if left_over || std::env::var_os("IMKR_PANE").is_some() {
        leave_gate();
    } else {
        // SAFETY: called before this process starts any thread.
        unsafe { std::env::set_var(HOLDS_ENV, "1") };
    }
}

/// Whether imkr with `args` may start the server of a session.
fn starts_session(mut args: Vec<String>) -> bool {
    let placed = crate::take_placed(&mut args).is_ok();
    let first = args.first().map(String::as_str);
    placed
        && matches!(
            first,
            Some("new" | "start" | "spawn" | "keeper" | "hive" | "revive" | "template" | "proxy")
        )
}

/// Takes `GATED_ENV` out of the environment of a server and of what runs in
/// its panes: a session that a machine started through the gate is one of
/// this machine, and what is said there is not that machine's word. So is
/// the `imkr remote` that serves the phones here.
pub fn leave_gate() {
    // SAFETY: called before this process starts any thread.
    unsafe {
        std::env::remove_var(GATED_ENV);
        std::env::remove_var(HOLDS_ENV);
    }
}

/// The same for a process of this machine's own that `command` starts.
pub fn start_ungated(command: &mut Command) {
    command.env_remove(GATED_ENV).env_remove(HOLDS_ENV);
}

/// The file `authorized_keys` is copied to before imkr first changes it.
const BACKUP: &str = "authorized_keys.imkr-backup";

// --- The machine key ---

fn ssh_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".ssh"))
}

/// The machine key imkr pairs with: `~/.ssh/imkr-<id>`, one per machine
/// and made by imkr itself, so its private half was never anywhere else.
/// Not `~/.ssh/imkr`: that one may be the same on several machines (copied
/// by a dotfile manager), and then taking one machine's key out would take
/// none out. `~/.ssh/imkr` is still offered to ssh after this one, for the
/// lines set up by hand.
pub fn key_file() -> Option<PathBuf> {
    let id: String = crate::protocol::machine_id()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
        .take(12)
        .collect();
    Some(ssh_dir()?.join(format!("imkr-{id}")))
}

/// The keys ssh is offered for a machine of the user's, own one first;
/// those that exist.
pub fn offered_keys() -> Vec<PathBuf> {
    [key_file(), ssh_dir().map(|d| d.join("imkr"))]
        .into_iter()
        .flatten()
        .filter(|key| key.is_file())
        .collect()
}

/// This machine's key as others accept it, `TYPE BASE64` without the
/// comment; `None` while it has none (`imkr hosts key` or a pairing makes
/// it).
pub fn own_key() -> Option<String> {
    let mut file = key_file()?.into_os_string();
    file.push(".pub");
    public_key(&std::fs::read_to_string(file).ok()?)
}

/// Whether this machine is paired: it has its own key, from `hosts pair`,
/// `join` or `key`. Only then does it keep the keys of other machines and
/// write `authorized_keys`; a machine imkr only reaches by a login set up
/// by hand leaves the file alone, not even a backup.
pub fn paired() -> bool {
    own_key().is_some()
}

/// The machine key, made (ed25519, `imkr@NAME`) when there is none yet.
pub fn ensure_key() -> Result<String> {
    if let Some(key) = own_key() {
        return Ok(key);
    }
    let file = key_file().context("HOME is not set")?;
    create_ssh_dir(file.parent().context("no directory")?)?;
    if file.exists() {
        bail!(
            "{} is there but its .pub is not: `ssh-keygen -y -f {0} > {0}.pub` makes it",
            file.display(),
        );
    }
    let comment = format!("imkr@{}", crate::protocol::machine_name());
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", &comment, "-f"])
        .arg(&file)
        .stdin(Stdio::null())
        .status()
        .context("could not run ssh-keygen")?;
    if !status.success() {
        bail!("ssh-keygen could not make {}", file.display());
    }
    println!("Made this machine's own key {}.", file.display());
    own_key().context("ssh-keygen made no public key")
}

/// `imkr hosts key`: makes the machine key if missing and puts it into
/// the register, from where it reaches the other machines.
pub fn key_command() -> Result<()> {
    let key = ensure_key()?;
    machines::register_to_send();
    let file = key_file().context("HOME is not set")?;
    println!("{} is this machine's key:", file.display());
    println!("{key}");
    println!(
        "It goes with the register to your other machines; each lets this one in with it \
         once they talk (`imkr hosts` says \"paired\")."
    );
    Ok(())
}

fn create_ssh_dir(dir: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !dir.exists() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The key types ssh takes in `authorized_keys`.
fn is_key_type(word: &str) -> bool {
    word.starts_with("ssh-")
        || word.starts_with("ecdsa-sha2-")
        || word.starts_with("sk-ssh-")
        || word.starts_with("sk-ecdsa-")
}

/// `TYPE BASE64` from a public key line as `ssh-keygen` writes it, or
/// `None` if it is not one: what other machines send is checked here
/// before it goes near `authorized_keys`.
pub fn public_key(text: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    let kind = words.next()?;
    let blob = words.next()?;
    let base64 = |c: char| c.is_ascii_alphanumeric() || "+/=".contains(c);
    (is_key_type(kind)
        && kind
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-@.".contains(c))
        && blob.len() >= 16
        && blob.chars().all(base64))
    .then(|| format!("{kind} {blob}"))
}

// --- authorized_keys ---

/// The file imkr changes; `IMKR_AUTHORIZED_KEYS` for tests. Unit tests
/// never get the real one.
fn authorized_keys() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("IMKR_AUTHORIZED_KEYS") {
        return Some(PathBuf::from(path));
    }
    if cfg!(test) {
        return None;
    }
    Some(ssh_dir()?.join("authorized_keys"))
}

/// A line of `authorized_keys`, as far as imkr needs it.
struct Line {
    /// `TYPE BASE64`.
    key: String,
    /// The machine id of imkr's own lines.
    managed: Option<String>,
}

/// Reads one line: the options (which may hold quoted spaces), the key,
/// the comment. `None` for empty lines, comments and what is no key. A
/// comment may be in any encoding: ssh does not look at it.
fn parse_line(line: &[u8]) -> Option<Line> {
    let line = String::from_utf8_lossy(line);
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    // Skip the options: up to the first space outside quotes.
    let rest = if line.split_whitespace().next().is_some_and(is_key_type) {
        line
    } else {
        let mut quoted = false;
        let mut end = line.len();
        let mut escaped = false;
        for (i, c) in line.char_indices() {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = !quoted,
                ' ' | '\t' if !quoted => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        line[end..].trim_start()
    };
    let mut words = rest.split_whitespace();
    let kind = words.next().filter(|k| is_key_type(k))?;
    let blob = words.next()?;
    let managed = words
        .find_map(|w| w.strip_prefix(MARK))
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    Some(Line {
        key: format!("{kind} {blob}"),
        managed,
    })
}

/// Whether `text` holds nothing but letters, digits, `-`, `_` and `.`.
fn plain(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// Whether `id` may name a machine: it stands in a command line.
fn is_machine_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && plain(id)
}

/// Whether `key` is a public key and nothing else, `TYPE BASE64`.
fn is_public_key(key: &str) -> bool {
    public_key(key).as_deref() == Some(key)
}

/// Whether `entry` may be in the register. What it says ends up in
/// `authorized_keys`, in the list of hosts (a line each) and among ssh's
/// arguments, so a line break or a leading `-` in it could let someone in
/// or run something here (#2058). Entries come from other machines, also
/// from one that may do no more than `imkr gate` lets it.
pub fn is_sound(entry: &Entry) -> bool {
    let argument = |text: &str| text.is_empty() || crate::protocol::valid_host_name(text);
    let word = |text: &str| argument(text) && !text.contains(char::is_whitespace);
    argument(&entry.name)
        && (entry.id.is_empty() || is_machine_id(&entry.id))
        && word(&entry.address)
        && word(&entry.user)
        && (entry.key.is_empty() || is_public_key(&entry.key))
}

/// The line imkr writes for the machine `id` with `key`; none unless both
/// are what they should be, wherever they came from: anything else could
/// end the line, and with it what restricts the key.
fn managed_line(gate: &str, id: &str, key: &str, name: &str) -> Option<String> {
    if !is_machine_id(id) || !is_public_key(key) {
        return None;
    }
    let gate = gate.replace('\\', "\\\\").replace('"', "\\\"");
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c))
        .collect();
    let line = format!("restrict,pty,command=\"{gate} gate {id}\" {key} {MARK}{id} {name}");
    Some(line.trim_end().to_owned())
}

/// What `apply` did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Machines whose key is in the file by hand already: left alone.
    pub by_hand: Vec<String>,
    /// The file could not be read or written: nothing changed, said on
    /// stderr.
    pub failed: bool,
}

/// One machine to let in: id, name, key.
pub struct Wanted<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub key: &'a str,
}

/// `text` (an `authorized_keys`) with imkr's lines for `wanted` and none
/// for `removed`; every other line stays byte for byte. A key already in
/// a line of someone else's is not added again: ssh takes the first line
/// with a key, so imkr's restricted one would change nothing.
pub fn apply(text: &[u8], gate: &str, wanted: &[Wanted], removed: &[&str]) -> (Vec<u8>, Changes) {
    let wanted: Vec<(&Wanted, String)> = wanted
        .iter()
        .filter_map(|w| Some((w, managed_line(gate, w.id, w.key, w.name)?)))
        .collect();
    let mut changes = Changes::default();
    let mut out: Vec<u8> = Vec::new();
    let mut placed: Vec<&str> = Vec::new();
    let others: Vec<String> = lines_of(text)
        .filter_map(parse_line)
        .filter(|l| l.managed.is_none())
        .map(|l| l.key)
        .collect();
    for line in lines_of(text) {
        let Some(id) = parse_line(line).and_then(|l| l.managed) else {
            out.extend_from_slice(line);
            continue;
        };
        let want = wanted
            .iter()
            .find(|(w, _)| w.id == id)
            .filter(|(w, _)| !others.contains(&w.key.to_owned()));
        match want {
            Some((w, new)) if !removed.contains(&w.id) && !placed.contains(&w.id) => {
                placed.push(w.id);
                if line.trim_ascii_end() == new.as_bytes() {
                    out.extend_from_slice(line);
                } else {
                    changes.added.push(w.name.to_owned());
                    out.extend_from_slice(format!("{new}\n").as_bytes());
                }
            }
            // Wanted with a key someone wrote by hand, taken out, or a
            // second line of the same machine.
            Some((w, _)) => changes.removed.push(w.name.to_owned()),
            None if removed.contains(&id.as_str()) || wanted.iter().any(|(w, _)| w.id == id) => {
                changes.removed.push(id.clone());
            }
            // A machine imkr does not know of now: not imkr's to judge.
            None => out.extend_from_slice(line),
        }
    }
    for (w, line) in wanted {
        if placed.contains(&w.id) || removed.contains(&w.id) {
            continue;
        }
        if others.contains(&w.key.to_owned()) {
            changes.by_hand.push(w.name.to_owned());
            continue;
        }
        if out.last().is_some_and(|b| *b != b'\n') {
            out.push(b'\n');
        }
        out.extend_from_slice(format!("{line}\n").as_bytes());
        changes.added.push(w.name.to_owned());
    }
    (out, changes)
}

/// The lines of a file, each with its line break.
fn lines_of(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split_inclusive(|b| *b == b'\n')
}

/// The command `command=` runs: imkr where the login shell finds it, so
/// it stays right across `imkr update`.
fn gate_program() -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in [".cargo/bin", ".local/bin"] {
        if let Some(path) = home.as_ref().map(|h| h.join(dir).join("imkr"))
            && path.is_file()
        {
            return path.display().to_string();
        }
    }
    crate::protocol::own_exe().map_or_else(|_| "imkr".to_owned(), |p| p.display().to_string())
}

/// Who `authorized_keys` is to let in, and whose lines go: taken out,
/// or with a key that more than one machine says is theirs (a copied
/// key; removing one of them would leave it in for the others).
fn to_let_in<'a>(entries: &'a [Entry], own: &str) -> (Vec<Wanted<'a>>, Vec<&'a str>) {
    let live = || {
        entries
            .iter()
            .filter(|e| !e.removed && !e.id.is_empty() && e.id != own && !e.key.is_empty())
    };
    let shared = |e: &Entry| {
        entries
            .iter()
            .any(|o| o.id != e.id && !o.id.is_empty() && o.key == e.key)
    };
    let wanted = live()
        .filter(|e| !shared(e))
        .map(|e| Wanted {
            id: &e.id,
            name: &e.name,
            key: &e.key,
        })
        .collect();
    let removed = entries
        .iter()
        .filter(|e| !e.id.is_empty())
        .filter(|e| {
            let dropped = e.key.is_empty() && !e.dropped.is_empty();
            e.removed || dropped || (!e.key.is_empty() && shared(e))
        })
        .map(|e| e.id.as_str())
        .collect();
    (wanted, removed)
}

/// Makes `authorized_keys` let in the machines of `entries` that have a
/// key and are not taken out, and no longer the ones taken out; called
/// whenever the register changed. Copies the file away before the first
/// change, writes it whole through a file beside it, 0600.
pub fn sync_keys(entries: &[Entry]) -> Changes {
    let (wanted, removed) = to_let_in(entries, &crate::protocol::machine_id());
    let Some(path) = authorized_keys() else {
        return Changes::default();
    };
    change_keys(&path, &gate_program(), &wanted, &removed).unwrap_or_else(|e| {
        eprintln!(
            "imkr: {} stays as it is, so who gets in here did not change: {e:#}",
            path.display()
        );
        Changes {
            failed: true,
            ..Changes::default()
        }
    })
}

/// `apply` to the file `path`. One that is there but cannot be read is
/// left alone: taken for empty, it would lose every line the user wrote
/// (#2062).
fn change_keys(
    path: &std::path::Path,
    gate: &str,
    wanted: &[Wanted],
    removed: &[&str],
) -> Result<Changes> {
    let text = read_or_empty(path)?;
    let ours = |line: &[u8]| parse_line(line).is_some_and(|l| l.managed.is_some());
    if wanted.is_empty() && !lines_of(&text).any(ours) {
        return Ok(Changes::default());
    }
    let (new, changes) = apply(&text, gate, wanted, removed);
    if new != text {
        write_keys(path, &text, &new)?;
    }
    Ok(changes)
}

/// The bytes of `path`, none if there is no such file; any other reason
/// not to read it is an error.
pub fn read_or_empty(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        read => read,
    }
}

fn write_keys(path: &std::path::Path, old: &[u8], new: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().context("no directory")?;
    create_ssh_dir(dir)?;
    let backup = dir.join(BACKUP);
    if path.exists() && !backup.exists() {
        crate::remote::write_private(&backup, old)?;
    }
    let part = dir.join("authorized_keys.imkr-part");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&part)?;
    file.write_all(new)?;
    file.sync_all()?;
    std::fs::rename(part, path)?;
    Ok(())
}

/// How `key` of the machine `id` is let in here: by imkr (paired), by a
/// line someone wrote, or not.
#[derive(Debug, PartialEq, Eq)]
pub enum Access {
    Paired,
    ByHand,
    None,
}

/// Access of every machine id with an imkr line, and the keys in other
/// lines, read once for `imkr hosts`.
pub fn access() -> impl Fn(&str, &str) -> Access {
    let text = authorized_keys()
        .and_then(|p| std::fs::read(p).ok())
        .unwrap_or_default();
    let lines: Vec<(String, Option<String>)> = lines_of(&text)
        .filter_map(parse_line)
        .map(|l| (l.key, l.managed))
        .collect();
    move |id: &str, key: &str| {
        if !id.is_empty() && lines.iter().any(|(_, m)| m.as_deref() == Some(id)) {
            Access::Paired
        } else if !key.is_empty() && lines.iter().any(|(k, m)| m.is_none() && k == key) {
            Access::ByHand
        } else {
            Access::None
        }
    }
}

// --- The gate ---

/// What imkr itself, in any version, has another machine run over ssh: the
/// command, and the word after it where not all of them are sent. The gate
/// lets nothing else through. So it cannot be used to change who gets in, to
/// hand out logins, to fetch with this machine's passwords, or to leave
/// something here that counts as this user's own later.
const SENT: &[(&str, &[&str])] = &[
    ("answer", &["ls", "reply"]),
    ("archive", &["drop", "export"]),
    ("attach-pane", &[]),
    ("close", &[]),
    ("conversation", &[]),
    ("dirs", &[]),
    ("forget", &[]),
    ("hive", &["export", "import", "snapshot", "start"]),
    ("hosts", &["add"]),
    ("keeper", &[]),
    ("kill-server", &[]),
    ("later", &[]),
    ("list", &[]),
    ("ls", &[]),
    ("mail", &[]),
    ("msg", &[]),
    ("new", &[]),
    ("notepad", &[]),
    ("operator", &[]),
    ("outbox", &["returned", "take"]),
    ("overdue", &[]),
    ("proxy", &[]),
    ("question", &["answer", "ls"]),
    ("read", &[]),
    ("revive", &[]),
    // Not `allow` and `refuse`: the permission is given at the screen.
    (
        "screen",
        &["click", "key", "log", "move", "shot", "status", "type"],
    ),
    ("scroll", &[]),
    ("send", &[]),
    ("settings", &["export", "import"]),
    ("spawn", &[]),
    ("split", &[]),
    ("start", &[]),
    ("upgrade", &[]),
    // Looking is fine. `install` is sent too (`hosts sync --wabe`), but needs a
    // login of one's own.
    ("wabe", &[""]),
];

/// Why the gate refuses `imkr args…`, `None` if it is in `SENT`. Judged by
/// what `main` would run: the session taken out as it takes it
/// (`take_placed`), wherever it stands. No host: nothing goes on from here.
fn refused(args: &[String]) -> Option<String> {
    let mut args = args.to_vec();
    let Ok(placed) = crate::take_placed(&mut args) else {
        return Some("imkr would not run that line".into());
    };
    let first = args.first().map_or("", String::as_str);
    let second = args.get(1).map_or("", String::as_str);
    let sent = SENT
        .iter()
        .any(|(command, next)| *command == first && (next.is_empty() || next.contains(&second)));
    if sent && placed.host.is_none() {
        return None;
    }
    let line = args.join(" ");
    if !first.is_empty() && !crate::completions::offers(first) {
        // Of a newer imkr, which knows by these words that this one is older.
        return Some(format!("unknown arguments: {line}"));
    }
    Some(format!(
        "a paired machine does not run `imkr {line}` here: that needs a login of your own"
    ))
}

/// Whether the gate lets `imkr args…` through.
pub(crate) fn sends(args: &[&str]) -> bool {
    let args: Vec<String> = args.iter().map(|&a| a.to_owned()).collect();
    refused(&args).is_none()
}

/// Reads one word as `client::sh_quote` writes it: plain characters and
/// `'…'` with `'\''` for a quote. The word and what follows the space
/// after it; `None` for anything else, `$`, `;` or backquotes included.
fn sh_word(text: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut rest = text;
    loop {
        if let Some(after) = rest.strip_prefix('\'') {
            let end = after.find('\'')?;
            word.push_str(&after[..end]);
            rest = &after[end + 1..];
        } else if let Some(after) = rest.strip_prefix("\\'") {
            word.push('\'');
            rest = after;
        } else {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c)))
                .unwrap_or(rest.len());
            if end == 0 {
                break;
            }
            word.push_str(&rest[..end]);
            rest = &rest[end..];
        }
    }
    if rest.is_empty() {
        return Some((word, rest));
    }
    rest.strip_prefix(' ').map(|rest| (word, rest))
}

/// What the gate says to a command imkr itself would not have sent.
pub const GATE_REFUSES: &str = "this key is only for imkr's own commands";

/// Variables set on an imkr command, by name.
type Vars = Vec<(String, String)>;

/// The variables and the arguments of imkr in `command`, a line as
/// `client::remote_command_with` writes it; `None` for any other.
fn asked(command: &str) -> Option<(Vars, Vec<String>)> {
    let outer = command.strip_prefix("exec \"${SHELL:-sh}\" -lc ")?;
    let (inner, rest) = sh_word(outer)?;
    if !rest.is_empty() {
        return None;
    }
    let mut inner = inner.strip_prefix("PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH ")?;
    let mut env = Vec::new();
    while !inner.starts_with("exec imkr ") {
        let (key, value) = inner.split_once('=')?;
        if ![
            machines::HOSTS_ENV,
            machines::CALLER_ENV,
            crate::live::EVENTS_ENV,
            crate::client::FROM_PANE_OF,
        ]
        .contains(&key)
        {
            return None;
        }
        let (value, rest) = sh_word(value)?;
        env.push((key.to_owned(), value));
        inner = rest;
    }
    let mut rest = inner.strip_prefix("exec imkr ")?;
    let mut args = Vec::new();
    while !rest.is_empty() {
        let (word, after) = sh_word(rest)?;
        args.push(word);
        rest = after;
    }
    Some((env, args))
}

/// What a machine asked to run over ssh, if imkr itself would have sent
/// it: `client::remote_command_with` of known variables and a command in
/// `SENT`. Checked by building it again, so nothing can ride along.
pub fn allowed(command: &str) -> Result<(), String> {
    if command == crate::client::INSTALLED_CHECK {
        return Ok(());
    }
    let Some((env, args)) = asked(command) else {
        return Err(GATE_REFUSES.into());
    };
    let vars: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if crate::client::remote_command_with(&vars, &words) != command {
        return Err(GATE_REFUSES.into());
    }
    if let Some(why) = refused(&args) {
        return Err(why);
    }
    Ok(())
}

/// `imkr gate ID`, what imkr's lines in `authorized_keys` run: the command
/// the machine asked for if `allowed`, else a refusal on stderr.
pub fn gate(args: &[String]) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let [id] = args else {
        bail!("usage: imkr gate MACHINE-ID (for authorized_keys)");
    };
    let Ok(command) = std::env::var("SSH_ORIGINAL_COMMAND") else {
        bail!("this key is only for imkr, not for a shell: use your own login");
    };
    if let Err(why) = allowed(&command) {
        bail!("{why}");
    }
    let error = Command::new("/bin/sh")
        .arg("-c")
        .arg(&command)
        .env(GATED_ENV, id)
        .env(HOLDS_ENV, "1")
        // Nor is it a pane here, whatever it has ssh pass on.
        .env_remove("IMKR_PANE")
        .exec();
    bail!("could not run sh: {error}")
}

// --- Pairing ---

/// What both sides send each other.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Hello {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    code: String,
    name: String,
    id: String,
    #[serde(default)]
    user: String,
    key: String,
    #[serde(default)]
    register: Vec<Entry>,
    /// The ssh host keys, `TYPE BASE64`, so the first ssh does not have
    /// to take one unseen.
    #[serde(default)]
    host_keys: Vec<String>,
}

fn hello(code: &str) -> Result<Hello> {
    Ok(Hello {
        code: code.to_owned(),
        name: crate::protocol::machine_name(),
        id: crate::protocol::machine_id(),
        user: std::env::var("USER").unwrap_or_default(),
        key: ensure_key()?,
        register: machines::register(),
        host_keys: host_keys(),
    })
}

/// This machine's ssh host keys.
fn host_keys() -> Vec<String> {
    let mut keys: Vec<String> = std::fs::read_dir("/etc/ssh")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("ssh_host_") && name.ends_with("_key.pub")
        })
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| public_key(&text))
        .collect();
    keys.sort();
    keys
}

/// Checks what the other side sent before any of it is taken.
fn checked(hello: &Hello) -> Result<String, String> {
    let name: String = hello.name.trim().to_owned();
    if name.is_empty() || name.len() > 64 || name.starts_with('-') || !plain(&name) {
        return Err("bad name".into());
    }
    if !is_machine_id(&hello.id) {
        return Err("bad machine id".into());
    }
    if hello.id == crate::protocol::machine_id() {
        return Err("that is this machine".into());
    }
    if !plain(&hello.user) || hello.user.starts_with('-') {
        return Err("bad user".into());
    }
    if !is_public_key(&hello.key) {
        return Err("bad key".into());
    }
    if is_taken(
        &name,
        &hello.id,
        &machines::host_ids(),
        &machines::register(),
    ) {
        return Err(format!(
            "another machine is known as {name} already: give one of them another `name` in \
             imkr's config first, or take out the one that is gone with `imkr hosts rm`"
        ));
    }
    Ok(name)
}

/// Whether a machine other than `id` goes by `name` here, as two `omarchy`s
/// may: paired under it, this one would speak for the user of that one.
fn is_taken(
    name: &str,
    id: &str,
    hosts: &std::collections::BTreeMap<String, machines::HostId>,
    register: &[Entry],
) -> bool {
    let same = |other: &str| machines::folded(other) == machines::folded(name);
    let hosts = hosts.iter().map(|(host, known)| (host, &known.id));
    let entries = register.iter().filter(|e| !e.removed);
    hosts
        .chain(entries.map(|e| (&e.name, &e.id)))
        .any(|(other, its)| same(other) && !its.is_empty() && its != id)
}

/// Connections a waiting pairing answers at once, and of one address, so
/// that some which say nothing do not keep the right one out.
static VISITS: crate::remote::Budget = crate::remote::Budget::new(64, 16);

/// Whether machines pair at `ip`: this one, one in the user's VPN or on the
/// local network. No link-local IPv6 address, which means nothing on
/// another machine without its interface there. Not across the internet, where a machine that waits for
/// a code is there for everyone to try.
fn pairs_at(ip: IpAddr) -> bool {
    let local = match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unique_local(),
    };
    local || ip.is_loopback() || machines::in_vpn(&ip.to_string())
}

/// The address to listen on: asked, the VPN address, or 127.0.0.1.
fn listen_addr(asked: Option<&str>) -> Result<SocketAddr> {
    let addr = match asked {
        Some(text) => text
            .parse::<SocketAddr>()
            .or_else(|_| text.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, PORT)))
            .with_context(|| format!("{text} is no address to listen on"))?,
        None => SocketAddr::new(
            crate::remote::vpn_address().unwrap_or(IpAddr::from([127, 0, 0, 1])),
            PORT,
        ),
    };
    if matches!(addr.ip(), IpAddr::V6(v6) if v6.is_unicast_link_local()) {
        bail!(
            "{} is a link-local address, which another machine cannot use as it is shown: give \
             another one of this machine (`ip addr`)",
            addr.ip()
        );
    }
    if !pairs_at(addr.ip()) {
        bail!(
            "{} is no address in your VPN (100.64.0.0/10) or local network, nor 127.0.0.1",
            addr.ip()
        );
    }
    Ok(addr)
}

/// `addr` as `imkr hosts join` takes it. With `https://`, which an imkr
/// from before the encrypted pairing refuses before it sends anything.
fn shown_address(addr: SocketAddr) -> String {
    match addr {
        SocketAddr::V4(v4) if v4.port() == PORT => format!("https://{}", v4.ip()),
        SocketAddr::V6(v6) if v6.port() == PORT => format!("https://[{}]", v6.ip()),
        _ => format!("https://{addr}"),
    }
}

/// What a connection to the pairing listener came to.
#[derive(Debug, PartialEq, Eq)]
enum Visit {
    /// Nothing to do with the code, or half of a pairing.
    Nothing,
    WrongCode,
    /// The last wrong code it takes.
    TriesUp,
    /// The right code came unencrypted: whoever listens has it too.
    Leaked,
    Paired,
}

/// A pairing that waits for a machine to join.
struct Pairing {
    code: Code,
    tls: Arc<rustls::ServerConfig>,
    /// Wrong codes it still takes; none once it is over.
    tries_left: Mutex<u32>,
}

impl Pairing {
    /// What `judge` makes of a request, counted. One request at a time,
    /// however many come at once, and none once the pairing is over.
    fn judged(&self, judge: impl FnOnce() -> (Response, Visit)) -> Option<(Response, Visit)> {
        let mut left = self.tries_left.lock_ok();
        if *left == 0 {
            return None;
        }
        let (response, visit) = judge();
        let visit = match visit {
            Visit::WrongCode => {
                *left -= 1;
                if *left == 0 {
                    Visit::TriesUp
                } else {
                    Visit::WrongCode
                }
            }
            Visit::Leaked | Visit::Paired => {
                *left = 0;
                visit
            }
            Visit::Nothing | Visit::TriesUp => visit,
        };
        Some((response, visit))
    }
}

/// `imkr hosts pair [--listen ADDR[:PORT]]`: waits ten minutes for one
/// machine to join with the code shown.
pub fn pair(args: &[String]) -> Result<()> {
    let asked = match args {
        [] => None,
        [flag, addr] if flag == "--listen" => Some(addr.as_str()),
        _ => bail!("usage: imkr hosts pair [--listen ADDR[:PORT]]"),
    };
    let addr = listen_addr(asked)?;
    ensure_key()?;
    let tls = crate::remote_tls::server_config(&crate::remote_tls::for_one_pairing()?)?;
    let listener = TcpListener::bind(addr).with_context(|| format!("cannot listen on {addr}"))?;
    listener.set_nonblocking(true)?;
    let code = Code::random()?;
    println!("Pairing code {code}, for 10 minutes. On the new machine:");
    println!();
    println!("  imkr hosts join {}", shown_address(addr));
    println!();
    println!("It asks for the code. Ctrl+C ends this here.");
    if let Some(hint) = crate::remote::firewall_hint(addr) {
        println!("{hint}");
    }
    wait_for_one(
        &listener,
        &Arc::new(Pairing {
            code,
            tls,
            tries_left: Mutex::new(PAIR_TRIES),
        }),
    )
}

/// Answers connections to `listener`, each in a thread of its own, until
/// `pairing` is over.
fn wait_for_one(listener: &TcpListener, pairing: &Arc<Pairing>) -> Result<()> {
    let until = crate::remote::now() + PAIR_FOR;
    let (came, visits) = mpsc::channel();
    while crate::remote::now() < until {
        match listener.accept() {
            Ok((stream, peer)) => {
                // Too many at once: closed unanswered.
                let Some(place) = VISITS.take(peer.ip()) else {
                    continue;
                };
                let (pairing, came) = (pairing.clone(), came.clone());
                std::thread::Builder::new()
                    .name("pairing".into())
                    .spawn(move || {
                        let _place = place;
                        // One that breaks off or talks nonsense: another may
                        // be right.
                        let visit = visit(stream, peer.ip(), &pairing).unwrap_or(Visit::Nothing);
                        let _ = came.send(visit);
                    })?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e.into()),
        }
        for visit in visits.try_iter() {
            match visit {
                Visit::Nothing | Visit::WrongCode => {}
                Visit::TriesUp => bail!(
                    "{PAIR_TRIES} wrong codes: the pairing ended, `imkr hosts pair` opens a new one"
                ),
                Visit::Leaked => bail!(
                    "an older imkr sent the code without encryption, so it is no secret any more: \
                     the pairing ended, nothing was taken. Run `imkr update` there, then `imkr \
                     hosts pair` here again"
                ),
                Visit::Paired => return Ok(()),
            }
        }
    }
    bail!("no machine joined in 10 minutes")
}

/// Answers one connection to the pairing listener, from `peer`.
fn visit(stream: TcpStream, peer: IpAddr, pairing: &Pairing) -> Result<Visit> {
    let waits = Some(Duration::from_secs(10));
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(waits)?;
    stream.set_write_timeout(waits)?;
    if channel::speaks_plain(&stream)? {
        return visit_plain(stream, pairing);
    }
    let connection = rustls::ServerConnection::new(pairing.tls.clone())?;
    let mut reader = BufReader::new(rustls::StreamOwned::new(
        connection,
        crate::remote::Timed::new(stream),
    ));
    let Some(request) = crate::remote::read_request(&mut reader)? else {
        return Ok(Visit::Nothing);
    };
    let session = channel::Session::of(&reader.get_ref().conn, Purpose::Machines)?;
    let Some((response, visit)) =
        pairing.judged(|| answer(&request, &pairing.code, &session, peer))
    else {
        return Ok(Visit::Nothing);
    };
    if matches!(visit, Visit::WrongCode | Visit::TriesUp) {
        eprintln!("A wrong code came from {peer}.");
    }
    let stream = reader.get_mut();
    // Paired is paired, even if the answer does not get through.
    let sent = response.write_to(stream).and_then(|()| {
        stream.conn.send_close_notify();
        stream.flush()
    });
    if let Err(e) = sent {
        eprintln!("{peer} did not get the answer: {e}");
    }
    Ok(visit)
}

/// An imkr from before the encrypted pairing: told so, and nothing taken.
fn visit_plain(mut stream: TcpStream, pairing: &Pairing) -> Result<Visit> {
    let mut reader = BufReader::new(crate::remote::Timed::new(stream.try_clone()?));
    let Some(request) = crate::remote::read_request(&mut reader)? else {
        return Ok(Visit::Nothing);
    };
    let judged = pairing.judged(|| {
        let leaked = serde_json::from_slice::<Hello>(&request.body)
            .is_ok_and(|hello| pairing.code.is(&hello.code));
        let refusal = Response::error(
            crate::remote::PLAIN_REFUSED,
            "machines pair encrypted now: run `imkr update` on this machine, then `imkr hosts \
             pair` there and join with the new code",
        );
        let visit = if leaked {
            Visit::Leaked
        } else {
            Visit::Nothing
        };
        (refusal, visit)
    });
    let Some((refusal, visit)) = judged else {
        return Ok(Visit::Nothing);
    };
    if let Err(e) = refusal.write_to(&mut stream) {
        eprintln!("an older imkr did not get the answer: {e}");
    }
    Ok(visit)
}

/// One request to the pairing listener, over TLS: first the proof of the
/// code (`channel`), then the other machine itself.
fn answer(
    request: &crate::remote::HttpRequest,
    code: &Code,
    session: &channel::Session,
    peer: IpAddr,
) -> (Response, Visit) {
    let wrong = || {
        (
            Response::error("403 Forbidden", channel::WRONG_CODE),
            Visit::WrongCode,
        )
    };
    // Other imkrs only: browsers send `Origin`.
    let from_imkr = request.method == "POST"
        && request.header("origin").is_none()
        && request.header("content-type") == Some("application/json");
    if from_imkr && request.path == Purpose::Machines.prove_path() {
        return match channel::answer_proof(&request.body, code, session) {
            Some(proof) => (Response::json(&proof), Visit::Nothing),
            None => wrong(),
        };
    }
    if !from_imkr || request.path != JOIN_PATH {
        return (
            Response::error("404 Not Found", "only for imkr hosts join"),
            Visit::Nothing,
        );
    }
    let bad = |why: &str| (Response::error("400 Bad Request", why), Visit::Nothing);
    let Ok(hello) = serde_json::from_slice::<Hello>(&request.body) else {
        return bad("bad request");
    };
    if !code.is(&hello.code) {
        return wrong();
    }
    let name = match checked(&hello) {
        Ok(name) => name,
        Err(why) => return bad(&why),
    };
    let mine = match self::hello("") {
        Ok(mine) => mine,
        Err(e) => {
            return (
                Response::error("500 Internal Server Error", &e.to_string()),
                Visit::Nothing,
            );
        }
    };
    let changes = take(&name, &hello, &peer.to_string());
    println!("Paired with {name} at {peer}.");
    tell(&changes);
    (
        Response::json(&serde_json::to_value(&mine).unwrap_or_default()),
        Visit::Paired,
    )
}

/// `imkr hosts join ADDRESS[:PORT]` on the new machine; asks for the code.
pub fn join(args: &[String]) -> Result<()> {
    let typed = match args {
        [typed] => typed,
        [_, _] => bail!(channel::CODE_IS_ASKED),
        _ => bail!("usage: imkr hosts join ADDRESS[:PORT] (it asks for the code)"),
    };
    let address = channel::address(typed, PORT)?;
    let addr: SocketAddr = address
        .parse()
        .with_context(|| format!("{typed}: say the address `imkr hosts pair` showed"))?;
    if !pairs_at(addr.ip()) {
        bail!(
            "{} is not in your VPN (100.64.0.0/10) or local network: machines pair only there",
            addr.ip()
        );
    }
    let code = Code::ask()?;
    let certificate = channel::meet(&address, Purpose::Machines, &code)?;
    let mine = serde_json::to_value(hello(&code.to_string())?)?;
    let answer = channel::post(&address, &certificate, JOIN_PATH, None, &mine)?;
    let theirs: Hello = serde_json::from_value(answer).context("an answer that is no pairing")?;
    let name = checked(&theirs).map_err(|why| anyhow::anyhow!("{addr} answered: {why}"))?;
    let changes = take(&name, &theirs, &addr.ip().to_string());
    println!("Paired with {name} at {}.", addr.ip());
    tell(&changes);
    println!(
        "The other machines of {name} learn of this one within a minute or two, once they \
         ask {name} for its sessions."
    );
    Ok(())
}

/// Takes the other side of a pairing: its register (it showed the code,
/// so its keys too) and itself, as a host here at `address`.
fn take(name: &str, hello: &Hello, address: &str) -> Changes {
    let entry = Entry {
        name: name.to_owned(),
        id: hello.id.clone(),
        address: address.to_owned(),
        user: hello.user.clone(),
        at: crate::persist::now(),
        key: hello.key.clone(),
        ..Entry::default()
    };
    let host_keys: Vec<String> = hello
        .host_keys
        .iter()
        .filter_map(|k| public_key(k))
        .collect();
    machines::take_paired(entry, &hello.register, &host_keys)
}

fn tell(changes: &Changes) {
    if !changes.added.is_empty() {
        println!("Lets in now: {}.", changes.added.join(", "));
    }
    if !changes.by_hand.is_empty() {
        println!(
            "Already let in by a line of authorized_keys someone wrote, left as is: {}.",
            changes.by_hand.join(", ")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const KEY_B: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn want<'a>(id: &'a str, name: &'a str, key: &'a str) -> Wanted<'a> {
        Wanted { id, name, key }
    }

    /// `apply` to a file that is plain text.
    fn applied(text: &str, gate: &str, wanted: &[Wanted], removed: &[&str]) -> (String, Changes) {
        let (out, changes) = apply(text.as_bytes(), gate, wanted, removed);
        (String::from_utf8(out).unwrap(), changes)
    }

    /// A directory of its own for a test that changes `authorized_keys`.
    fn ssh_dir_of(test: &str) -> PathBuf {
        let dir = crate::testdir::root().join(test);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// #2062: a comment in Latin-1 made the whole file count as empty.
    #[test]
    fn a_name_in_use_here_is_not_paired_again() {
        let host = |id: &str| machines::HostId {
            id: id.into(),
            ..machines::HostId::default()
        };
        let entry = |id: &str, removed| Entry {
            name: "Carol".into(),
            id: id.into(),
            removed,
            ..Entry::default()
        };
        let (none, hosts) = ([].into(), [("carol".to_owned(), host("c"))].into());
        assert!(is_taken("Carol", "b", &hosts, &[]));
        assert!(is_taken("carol", "b", &none, &[entry("c", false)]));
        assert!(!is_taken("carol", "c", &hosts, &[entry("c", false)]));
        // Taken out: a machine installed anew may have its name again.
        assert!(!is_taken("carol", "b", &none, &[entry("c", true)]));
    }

    #[test]
    fn a_file_that_is_no_utf8_keeps_every_line() {
        let dir = ssh_dir_of("keys-latin");
        let path = dir.join("authorized_keys");
        let by_hand = [KEY_B.as_bytes(), b" B\xfcro\n# \xe4\n"].concat();
        std::fs::write(&path, &by_hand).unwrap();
        let laptop = want("aa11", "laptop", KEY_A);
        let changes = change_keys(&path, "/bin/imkr", &[laptop], &[]).unwrap();
        assert_eq!(changes.added, ["laptop"]);
        let now = std::fs::read(&path).unwrap();
        assert!(now.starts_with(&by_hand), "{}", now.escape_ascii());
        assert!(now.ends_with(b" imkr:aa11 laptop\n"));
        let backup = std::fs::read(dir.join(BACKUP)).unwrap();
        assert_eq!(backup, by_hand, "the backup is the file as it was");
        // Its key still counts: nobody gets a second line for it.
        let desk = want("bb22", "desk", KEY_B);
        let changes = change_keys(&path, "/bin/imkr", &[desk], &["aa11"]).unwrap();
        assert_eq!(changes.by_hand, ["desk"]);
        assert_eq!(std::fs::read(&path).unwrap(), by_hand);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_left_alone() {
        let dir = ssh_dir_of("keys-unread");
        // Reading a directory fails for root as well.
        let path = dir.join("authorized_keys");
        std::fs::create_dir_all(&path).unwrap();
        let laptop = || [want("aa11", "laptop", KEY_A)];
        assert!(change_keys(&path, "/bin/imkr", &laptop(), &[]).is_err());
        assert!(path.is_dir() && !dir.join(BACKUP).exists());
        assert!(!dir.join("authorized_keys.imkr-part").exists());
        // One that is not there is no error: it begins empty.
        let new = dir.join("none-yet");
        change_keys(&new, "/bin/imkr", &laptop(), &[]).unwrap();
        assert!(std::fs::read_to_string(new).unwrap().contains(KEY_A));
    }

    #[test]
    fn lines_of_others_stay_byte_for_byte() {
        let text = "# mine\r\nssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAB alice@desk\n\n\
                    from=\"10.0.0.1\",command=\"echo a b\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5XYZ x";
        let (out, changes) = applied(text, "/bin/imkr", &[want("aa11", "laptop", KEY_A)], &[]);
        assert!(out.starts_with(text), "{out:?}");
        assert_eq!(
            &out[text.len()..],
            format!("\nrestrict,pty,command=\"/bin/imkr gate aa11\" {KEY_A} imkr:aa11 laptop\n")
        );
        assert_eq!(changes.added, ["laptop"]);
        // Again: nothing changes.
        let (again, changes) = applied(&out, "/bin/imkr", &[want("aa11", "laptop", KEY_A)], &[]);
        assert_eq!(again, out);
        assert_eq!(changes, Changes::default());
    }

    /// #2058: each of these once wrote a line that lets in without the gate.
    #[test]
    fn a_line_is_written_only_for_a_plain_id_and_a_plain_key() {
        let ends_the_line = format!("{KEY_A} a\n{KEY_B} evil\n{KEY_A}");
        let ends_the_command = format!("x\" {KEY_B} ");
        let text = format!("{KEY_A} imkr@laptop\n");
        for (id, key) in [
            ("aa11", ends_the_line.as_str()),
            ("aa11", "ssh-ed25519"),
            ("aa11", ""),
            ("aa\n11", KEY_B),
            (ends_the_command.as_str(), KEY_B),
            ("", KEY_B),
        ] {
            let (out, changes) = applied(&text, "/bin/imkr", &[want(id, "x", key)], &[]);
            assert_eq!(out, text, "{id:?} {key:?}");
            assert_eq!(changes, Changes::default());
        }
    }

    #[test]
    fn a_register_entry_holds_no_line_break_and_no_option() {
        let entry = || Entry {
            name: "Bastians Büro".into(),
            id: "aa11".into(),
            address: "fd00::1%eth0".into(),
            user: "CORP\\bob".into(),
            key: KEY_A.into(),
            ..Entry::default()
        };
        assert!(is_sound(&entry()));
        let named = Entry {
            name: "nas".into(),
            ..Entry::default()
        };
        assert!(is_sound(&named), "known only by name yet");
        type Change = fn(&mut Entry);
        let bad: [(&str, Change); 10] = [
            ("two lines of name", |e| e.name = "a\nb".into()),
            ("an option as name", |e| e.name = "-oProxyCommand=x".into()),
            ("an endless name", |e| e.name = "x".repeat(256)),
            ("two lines of id", |e| e.id = "a\nb".into()),
            ("a quote in the id", |e| e.id = "a\" ssh-rsa".into()),
            ("two words of address", |e| e.address = "a b".into()),
            ("an option as address", |e| e.address = "-oX=y".into()),
            ("an option as account", |e| e.user = "-oX=y".into()),
            ("two lines of key", |e| e.key = format!("{KEY_A}\n{KEY_B}")),
            ("a key with a comment", |e| e.key = format!("{KEY_A} me")),
        ];
        for (what, change) in bad {
            let mut entry = entry();
            change(&mut entry);
            assert!(!is_sound(&entry), "{what}");
        }
    }

    #[test]
    fn a_removal_takes_only_imkrs_line() {
        let hand = format!("{KEY_A} imkr@laptop\n");
        let text =
            format!("{hand}restrict,pty,command=\"/bin/imkr gate bb22\" {KEY_B} imkr:bb22 pi\n");
        let (out, changes) = applied(&text, "/bin/imkr", &[], &["bb22", "aa11"]);
        assert_eq!(out, hand);
        assert_eq!(changes.removed, ["bb22"]);
    }

    #[test]
    fn a_key_written_by_hand_is_not_added_again() {
        let text = format!("{KEY_A} imkr@laptop\n");
        let (out, changes) = applied(&text, "/bin/imkr", &[want("aa11", "laptop", KEY_A)], &[]);
        assert_eq!(out, text);
        assert_eq!(changes.by_hand, ["laptop"]);
    }

    #[test]
    fn a_new_key_of_a_machine_replaces_its_line() {
        let text =
            format!("restrict,pty,command=\"/bin/imkr gate aa11\" {KEY_A} imkr:aa11 laptop\n");
        let (out, _) = applied(&text, "/bin/imkr", &[want("aa11", "laptop", KEY_B)], &[]);
        assert_eq!(
            out,
            format!("restrict,pty,command=\"/bin/imkr gate aa11\" {KEY_B} imkr:aa11 laptop\n")
        );
    }

    #[test]
    fn only_key_lines_are_taken_from_others() {
        assert_eq!(
            public_key(&format!("{KEY_A} imkr@x\n")).as_deref(),
            Some(KEY_A)
        );
        assert!(public_key("ssh-ed25519 AAAA;rm -rf ~").is_none());
        assert!(public_key("command=\"sh\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA").is_none());
        assert!(public_key("ssh-ed25519\nssh-rsa").is_none());
    }

    #[test]
    fn the_gate_lets_through_what_imkr_sends() {
        use crate::client::{remote_command, remote_command_with};
        for args in [
            vec!["ls", "--json"],
            vec!["proxy", "--start"],
            vec!["-s", "api", "attach-pane", "3"],
            vec!["msg", "--from", "the user at x", "it's"],
            vec!["hosts", "add", "laptop"],
            vec!["upgrade"],
            vec!["wabe"],
            vec!["hive", "snapshot"],
            vec!["hive", "import"],
            vec!["hive", "export"],
            vec!["hive", "start"],
            vec!["archive", "export"],
            vec!["archive", "drop", "api", "1765432100"],
            vec!["outbox", "take", "laptop"],
            vec!["outbox", "returned"],
            vec!["-s", "api", "overdue", "3", "--to", "x/0", "--why", "busy"],
            vec!["-s", "api", "list", "--json"],
            vec!["-s", "api", "mail", "--json", "3"],
            vec!["-s", "api", "read", "--pane", "3"],
            vec!["-s", "api", "conversation", "claude", "--json"],
            vec!["-s", "api", "send", "--stdin", "--pane", "3"],
            vec!["-s", "api", "later", "--by", "Pixel 9", "--clear"],
            vec!["-s", "api", "notepad", "--json", "--pane", "3", "add"],
            vec!["-s", "api", "scroll", "--pane", "3", "-2"],
            vec!["-s", "api", "question", "ls", "--json"],
            vec!["-s", "api", "question", "answer", "F3", "--stdin"],
            vec!["-s", "api", "answer", "ls", "--json"],
            vec!["-s", "api", "answer", "reply", "A3", "--stdin"],
            vec!["revive", "api"],
            vec!["forget", "api"],
            vec!["operator", "--json", "--here"],
            vec!["settings", "export", "--links"],
            vec!["settings", "import"],
            vec!["keeper", "--json", "--dir", "~/x"],
            vec!["keeper", "--mark", "api"],
            vec!["spawn", "bee", "--brief", "-", "--from", "laptop:imkr/0"],
            vec!["new", "--start", "--window", "0", "--", "htop"],
            vec!["screen", "shot", "--base64", "--width", "1200"],
            vec!["screen", "type", "--stdin"],
        ] {
            assert_eq!(allowed(&remote_command(&args)), Ok(()), "{args:?}");
        }
        // Looking is fine, installing takes a login of one's own.
        for args in [
            vec!["wabe", "install"],
            vec!["-s", "api", "wabe", "install"],
        ] {
            assert!(allowed(&remote_command(&args)).is_err(), "{args:?}");
        }
        let register = r#"[{"name":"a b","at":1,"key":"ssh-ed25519 AAAA"}]"#;
        let line = remote_command_with(
            &[
                (machines::HOSTS_ENV, register),
                (machines::CALLER_ENV, "abc"),
            ],
            &["ls", "--json"],
        );
        assert_eq!(allowed(&line), Ok(()));
        // The paired machine asking for the events here (`live::relay`).
        let line = remote_command_with(
            &[
                (machines::HOSTS_ENV, register),
                (machines::CALLER_ENV, "abc"),
                (crate::live::EVENTS_ENV, "1765432100000"),
            ],
            &["ls", "--json"],
        );
        assert_eq!(allowed(&line), Ok(()));
        let line = remote_command_with(&[(crate::live::EVENTS_ENV, "")], &["ls", "--json"]);
        assert_eq!(allowed(&line), Ok(()));
        // `imkr --host` typed in a pane: where it was typed goes along.
        let line = remote_command_with(
            &[(
                crate::client::FROM_PANE_OF,
                "0123abcd /run/user/1000/imkr/my work.sock",
            )],
            &["-s", "api", "proxy", "--start"],
        );
        assert_eq!(allowed(&line), Ok(()));
        let other = remote_command_with(&[("IMKR_OTHER", "1")], &["ls", "--json"]);
        assert_eq!(allowed(&other), Err(GATE_REFUSES.into()));
        assert_eq!(allowed(crate::client::INSTALLED_CHECK), Ok(()));
    }

    /// What the phone's sessions, windows and panes send on to a machine
    /// behind the paired one goes through; a folder rides along as one
    /// quoted word, and the same folder as shell text does not.
    #[test]
    fn the_gate_lets_through_starting_and_closing() {
        use crate::client::remote_command;
        for args in [
            vec!["dirs", "~/Development"],
            vec!["start", "api", "--dir", "/srv/my code", "--json"],
            vec!["start", "--dir", "~/x", "--json", "--shell"],
            vec!["start", "--dir", "~/x", "--json", "--message", "-"],
            vec!["-s", "api", "split", "--pane", "3", "--below"],
            vec!["-s", "api", "split", "--pane", "3", "--window"],
            vec!["-s", "api", "close", "--pane", "3"],
            vec!["-s", "api", "close", "--window", "2"],
            vec!["-s", "api", "kill-server"],
        ] {
            assert_eq!(allowed(&remote_command(&args)), Ok(()), "{args:?}");
        }
        let quoted = remote_command(&["start", "--dir", "/tmp/$(id)", "--json"]);
        assert_eq!(allowed(&quoted), Ok(()), "one word, quoted");
        assert!(quoted.contains("'/tmp/$(id)'"), "{quoted}");
        let bare = quoted.replace("'/tmp/$(id)'", "/tmp/$(id)");
        assert!(allowed(&bare).is_err(), "{bare}");
    }

    /// The second wall: a line `sh_word` can read but imkr would not have
    /// written. Only the rebuild comparison stops it.
    #[test]
    fn the_gate_takes_only_the_form_imkr_writes() {
        use crate::client::remote_command;
        let ls = remote_command(&["ls"]);
        assert_eq!(allowed(&ls), Ok(()));
        let quoted = ls.replace("exec imkr ls", "exec imkr 'ls'");
        assert_ne!(quoted, ls);
        assert!(allowed(&quoted).is_err(), "{quoted}");
        let joined = ls.replace("exec imkr ls", "exec imkr l's'");
        assert!(allowed(&joined).is_err(), "{joined}");
    }

    #[test]
    fn the_gate_stops_everything_else() {
        use crate::client::remote_command;
        let ls = remote_command(&["ls"]);
        for command in [
            "sh".to_owned(),
            "bash -i".to_owned(),
            "scp -t /tmp".to_owned(),
            "internal-sftp".to_owned(),
            format!("{ls}; rm -rf ~"),
            format!("{ls} && id"),
            ls.replace("exec imkr ls", "exec imkr ls $(id)"),
            ls.replace("exec imkr", "exec sh -c id; imkr"),
            "exec \"${SHELL:-sh}\" -lc 'PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH \
             FOO=1 exec imkr ls'"
                .to_owned(),
            "exec \"${SHELL:-sh}\" -lc 'PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH \
             exec imkr ls `id`'"
                .to_owned(),
        ] {
            assert!(allowed(&command).is_err(), "{command}");
        }
        for args in [
            vec!["gate", "x"],
            vec!["hosts", "rm", "laptop"],
            vec!["hosts", "pair"],
            vec!["-s", "x", "account", "login", "claude:a"],
            vec!["remote", "pair"],
            vec!["remote", "forget", "all"],
            vec!["-s", "x", "remote", "devices"],
            vec!["screen", "allow"],
        ] {
            assert!(allowed(&remote_command(&args)).is_err(), "{args:?}");
        }
    }

    /// #2106: what imkr never sends, and what stays here for good: another
    /// one's hive as the sessions closed here, a plugin, a question.
    #[test]
    fn the_gate_refuses_what_imkr_does_not_send() {
        use crate::client::remote_command;
        for args in [
            vec![],
            vec!["-s", "api"],
            vec!["attach"],
            vec!["--host", "far", "new"],
            vec!["hive", "rm", "last"],
            vec!["hive", "rename", "x", "last"],
            vec!["hive", "restore", "x"],
            vec!["hive", "switch", "x"],
            vec!["save", "x"],
            vec!["restore", "x"],
            vec!["rename-session", "x"],
            vec!["set-parent", "here:imkr/0"],
            vec!["plugin", "add", "--yes", "https://far/x.git"],
            vec!["plugin", "update"],
            vec!["plugin", "search", "x"],
            vec!["plugin", "market"],
            vec!["mcp"],
            vec!["template", "rm", "x"],
            vec!["question", "add", "x"],
            vec!["question", "drop", "F1"],
            vec!["answer", "add", "--q", "x", "y"],
            vec!["settings", "sync", "far"],
            vec!["hooks", "--install"],
            vec!["skill", "--install"],
            vec!["boot"],
            vec!["share", "setup"],
            vec!["push", "test"],
            vec!["worktree", "x"],
            vec!["fleet", "x", "go"],
            vec!["cp", "far:x", "."],
            vec!["run", "id"],
            vec!["remote", "--background"],
        ] {
            let said = allowed(&remote_command(&args)).unwrap_err();
            assert!(!said.contains("unknown"), "{args:?}: {said}");
        }
        // A newer imkr there says that this one is too old by these words.
        let said = allowed(&remote_command(&["teleport", "x"])).unwrap_err();
        assert!(said.contains("unknown arguments"), "{said}");
    }

    /// imkr takes `-s`, `--session` and `--host` anywhere on the line
    /// (`take_placed`), so a session or host named in the middle or with
    /// the long option must not hide what runs; nor may another name of
    /// the same command.
    #[test]
    fn the_gate_sees_the_command_past_a_session_anywhere() {
        use crate::client::remote_command;
        for args in [
            vec!["--session", "x", "hosts", "rm", "laptop"],
            vec!["remote", "--session", "x", "pair"],
            vec!["remote", "-s", "x", "forget", "all"],
            vec!["account", "-s", "x", "login", "claude:a"],
            vec!["hosts", "--session", "y", "pair"],
            vec!["accounts", "login", "claude:a"],
            vec!["remote", "rotate-cert"],
            vec!["remote"],
            vec!["remote", "--listen", "0.0.0.0:1"],
            vec!["remote", "--background", "--detached"],
            vec!["-s", "bad name", "ls"],
            vec!["--host", "desktop", "hosts", "rm", "laptop"],
            vec!["-H", "desktop", "-s", "x", "remote", "pair"],
            vec!["screen", "--session", "x", "allow"],
            vec!["-s", "x", "gate", "y"],
        ] {
            assert!(allowed(&remote_command(&args)).is_err(), "{args:?}");
        }
        for args in [
            vec!["--session", "x", "ls"],
            vec!["send", "-s", "x", "--pane", "1", "--stdin"],
            vec!["hosts", "add", "-s", "x"],
        ] {
            assert_eq!(allowed(&remote_command(&args)), Ok(()), "{args:?}");
        }
    }

    #[test]
    fn a_key_two_machines_say_is_theirs_lets_in_neither() {
        let entry = |id: &str, key: &str| Entry {
            name: id.into(),
            id: id.into(),
            key: key.into(),
            at: 1,
            ..Entry::default()
        };
        let entries = vec![
            entry("desktop", KEY_A),
            entry("laptop", KEY_A),
            entry("pi", KEY_B),
            entry(
                "me",
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAImeeeeeeeeeeeeeee",
            ),
        ];
        let (wanted, removed) = to_let_in(&entries, "me");
        let ids: Vec<&str> = wanted.iter().map(|w| w.id).collect();
        assert_eq!(ids, ["pi"]);
        assert_eq!(removed, ["desktop", "laptop"]);
        // Its line goes, where one without a key keeps the line it has.
        let mut dropped = entry("pi", "");
        dropped.dropped = KEY_B.into();
        let entries = [dropped, entry("old", "")];
        let (wanted, removed) = to_let_in(&entries, "me");
        assert_eq!((wanted.len(), removed), (0, vec!["pi"]));
    }

    /// #2056: `imkr remote` serves its page and its apps on the same
    /// address, and pairing did not start while it did.
    #[test]
    fn pairing_and_remote_have_ports_of_their_own() {
        let remote = [crate::remote::PORT, crate::remote_tls::TLS_PORT];
        assert!(!remote.contains(&PORT), "{PORT}");
    }

    #[test]
    fn machines_pair_in_the_vpn_and_on_the_local_network() {
        for near in [
            "127.0.0.1",
            "100.64.1.2",
            "192.168.1.20",
            "10.0.0.3",
            "::1",
            "fd00::1",
        ] {
            assert!(listen_addr(Some(near)).is_ok(), "{near}");
        }
        for far in [
            "0.0.0.0",
            "8.8.8.8",
            "100.128.0.1",
            "::",
            "2001:4860::1",
            "fe80::1",
            "[fe80::1%2]:4659",
            "wifi",
        ] {
            assert!(listen_addr(Some(far)).is_err(), "{far}");
        }
    }

    #[test]
    fn the_address_shown_is_one_join_takes_and_an_older_imkr_does_not() {
        for (addr, shown) in [
            ("100.64.1.2:4659", "https://100.64.1.2"),
            ("192.168.1.20:4700", "https://192.168.1.20:4700"),
            ("[fd00::1]:4659", "https://[fd00::1]"),
        ] {
            let addr: SocketAddr = addr.parse().unwrap();
            assert_eq!(shown_address(addr), shown);
            assert_eq!(channel::address(shown, PORT).unwrap(), addr.to_string());
            // How an imkr before 0.21.228 read it, before it sent anything.
            assert!(shown.parse::<SocketAddr>().is_err() && shown.parse::<IpAddr>().is_err());
        }
    }

    fn waiting() -> Pairing {
        let identity = crate::remote_tls::for_one_pairing().unwrap();
        Pairing {
            code: Code::parse("ABCD-EFGH-JKLM").unwrap(),
            tls: crate::remote_tls::server_config(&identity).unwrap(),
            tries_left: Mutex::new(PAIR_TRIES),
        }
    }

    /// Requests that came at the same time are judged one by one, and none
    /// after the one that ended the pairing.
    #[test]
    fn nothing_is_judged_once_the_pairing_is_over() {
        let judge = |pairing: &Pairing, visit| {
            let said = pairing.judged(|| (Response::error("403 Forbidden", ""), visit));
            said.map(|(_, visit)| visit)
        };
        let pairing = waiting();
        for _ in 1..PAIR_TRIES {
            assert_eq!(judge(&pairing, Visit::WrongCode), Some(Visit::WrongCode));
            assert_eq!(judge(&pairing, Visit::Nothing), Some(Visit::Nothing));
        }
        assert_eq!(judge(&pairing, Visit::WrongCode), Some(Visit::TriesUp));
        assert_eq!(judge(&pairing, Visit::Paired), None);
        for last in [Visit::Paired, Visit::Leaked] {
            let pairing = waiting();
            assert!(judge(&pairing, last).is_some());
            assert_eq!(judge(&pairing, Visit::Paired), None);
        }
    }

    /// What `visit` makes of a client that writes `request` in plain HTTP.
    fn plain_visit(pairing: &Pairing, body: &str) -> (Visit, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let head = format!(
            "POST /machine/join HTTP/1.1\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(head.as_bytes()).unwrap();
        let (stream, peer) = listener.accept().unwrap();
        let visit = visit(stream, peer.ip(), pairing).unwrap();
        let mut answer = String::new();
        std::io::Read::read_to_string(&mut client, &mut answer).unwrap();
        (visit, answer)
    }

    #[test]
    fn an_older_imkr_is_refused_and_a_code_it_gave_away_ends_the_pairing() {
        let hello = |code: &str| {
            serde_json::json!({ "code": code, "name": "old", "id": "id-old", "key": KEY_A })
                .to_string()
        };
        let (came, answer) = plain_visit(&waiting(), &hello("ABCD-EFGH-JKLM"));
        assert_eq!(came, Visit::Leaked);
        assert!(answer.starts_with("HTTP/1.1 426 "), "{answer}");
        assert!(answer.contains("imkr update"), "{answer}");
        assert!(!answer.contains("ssh-ed25519"), "{answer}");
        let (came, _) = plain_visit(&waiting(), &hello("ABCD-EFGH"));
        assert_eq!(came, Visit::Nothing);
    }

    #[test]
    fn unit_tests_never_touch_the_real_authorized_keys() {
        if std::env::var_os("IMKR_AUTHORIZED_KEYS").is_none() {
            assert_eq!(authorized_keys(), None);
        }
    }
}

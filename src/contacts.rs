//! Contacts: other people's imkrs that may send messages here. Paired once
//! with a code, both ways at the same time, over the TLS port of the remote
//! server (`imkr remote`); no ssh between people. Each side keeps the
//! fingerprint of the other's certificate, proven by the code (`channel`),
//! and talks to nothing else. A message from a contact waits here until it
//! is accepted, unless the contact is trusted.
//!
//! Contacts from before that have no fingerprint: nothing goes to them or
//! comes from them until both people renew it with a new code. What an
//! unencrypted connection says about a certificate proves nothing.
//!
//! The other way needs no common network: through AI Brain, which knows the
//! people and who may write to whom. imkr does not sign in there itself, it
//! goes through `ai-brain-harness message` (contacts, send, fetch).

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::channel::{self, Code, Purpose, Session};
use crate::protocol::{self, Request};
use crate::remote;

/// How long an invitation code is good for, in seconds.
const INVITE_FOR: u64 = 600;
/// Wrong codes before an invitation is gone.
const INVITE_TRIES: u32 = 5;
/// The open invitation, in the state folder.
const INVITE: &str = "contact-invite.json";
/// The longest message taken, in bytes.
pub const MAX_TEXT: usize = 64 * 1024;
/// The longest message AI Brain carries, in bytes.
const MAX_BRAIN_TEXT: usize = 8 * 1024;
/// How many message ids from AI Brain are remembered against doubles: it
/// hands a message out again until it is confirmed.
const BRAIN_SEEN: usize = 500;
/// Messages kept waiting at most, the oldest go first.
const MAX_WAITING: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    /// What this side calls them, the machine part of an address.
    pub name: String,
    /// The TLS port of their `imkr remote`, `https://100.64.1.2:4658`; empty
    /// through AI Brain.
    #[serde(default)]
    pub url: String,
    /// The fingerprint of their certificate, the only one we talk to. None
    /// through AI Brain, and on a contact from before TLS (`renewal`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    certificate: Option<String>,
    /// What we show them when sending.
    #[serde(default)]
    token: String,
    /// What they show us when sending here.
    #[serde(default)]
    key: String,
    /// Their name in AI Brain, when messages go through it instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brain: Option<String>,
    /// Their messages are typed right away, without asking.
    #[serde(default)]
    pub trusted: bool,
    /// Seconds since 1970.
    pub since: u64,
}

impl Contact {
    /// Why nothing goes to this contact any more nor comes from it, with
    /// the way out, if it is from before imkr encrypted messages.
    pub fn renewal(&self) -> Option<String> {
        (self.brain.is_none() && self.certificate.is_none()).then(|| {
            format!(
                "{0} is a contact from before imkr encrypted messages between people. Renew it \
                 once: `imkr connect invite --renew {0}` here, and they join with the new code; \
                 or the other way round",
                self.name
            )
        })
    }
}

/// A message from a contact, waiting to be accepted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Incoming {
    pub id: u64,
    /// The contact's name.
    pub contact: String,
    /// Where to answer, as an address here: `claude@bob:api/0`.
    pub from: String,
    /// `session/pane` or `pane` on this machine.
    pub to: String,
    pub text: String,
    pub at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Invite {
    code: String,
    until: u64,
    tries: u32,
    /// The contact here that the code renews, instead of adding one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    renew: Option<String>,
}

fn path(name: &str) -> Result<PathBuf> {
    Ok(crate::persist::state_dir()?.join(name))
}

fn read<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    path(name)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write<T: Serialize>(name: &str, value: &T) -> Result<()> {
    remote::write_private(&path(name)?, &serde_json::to_vec_pretty(value)?)
}

/// Runs `f` while holding the lock on the contact files: the remote server
/// answers on many threads, and the CLI changes them too.
fn locked<T>(f: impl FnOnce() -> T) -> Result<T> {
    let lock = path("contacts.lock")?;
    let _held = crate::platform::lock_file(&lock, true)
        .with_context(|| format!("cannot lock {}", lock.display()))?;
    Ok(f())
}

pub fn load() -> Vec<Contact> {
    read("contacts.json")
}

fn save(contacts: &[Contact]) -> Result<()> {
    write("contacts.json", &contacts)
}

pub fn find(name: &str) -> Option<Contact> {
    load().into_iter().find(|c| c.name == name)
}

pub fn waiting() -> Vec<Incoming> {
    read("contact-inbox.json")
}

/// Who we are to the other side: `--as`, else the login name.
pub fn own_name() -> String {
    std::env::var("USER")
        .ok()
        .and_then(|u| clean_name(&u))
        .unwrap_or_else(|| "someone".into())
}

/// A name usable in an address: letters, digits, `-`, `_` and `.`.
fn clean_name(name: &str) -> Option<String> {
    let name: String = name
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(40)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// `name`, or `name-2`, … when a contact has it already, or a machine of
/// the user's: a message for that machine must not reach someone else who
/// took its name.
fn free_name(contacts: &[Contact], name: &str, is_machine: impl Fn(&str) -> bool) -> String {
    crate::keeper::free_name(name, |name| {
        contacts.iter().any(|c| c.name.eq_ignore_ascii_case(name)) || is_machine(name)
    })
}

/// Keeps `new` among `contacts`: as another one, or with `renew` in place
/// of the contact of that name, which stays as trusted as it was.
fn keep(contacts: &mut Vec<Contact>, new: Contact, renew: Option<&str>) -> Result<Contact> {
    let Some(name) = renew else {
        contacts.push(new.clone());
        return Ok(new);
    };
    let old = renewable(contacts, name)?;
    *old = Contact {
        name: old.name.clone(),
        trusted: old.trusted,
        since: old.since,
        ..new
    };
    Ok(old.clone())
}

/// The contact `name`, if a code can renew it.
fn renewable<'a>(contacts: &'a mut [Contact], name: &str) -> Result<&'a mut Contact> {
    let contact = contacts
        .iter_mut()
        .find(|c| c.name == name)
        .with_context(|| format!("no contact {name}"))?;
    if contact.brain.is_some() {
        bail!("{name} is a contact through AI Brain: there is nothing to renew");
    }
    Ok(contact)
}

/// Where contacts reach this machine, and what they know it by.
struct Own {
    url: String,
    certificate: String,
}

/// This machine's remote server, as contacts reach it; it must run, and on an
/// address others can reach.
fn own() -> Result<Own> {
    let config = crate::config::Config::load().0;
    if !config.remote {
        bail!(
            "contacts reach you through imkr's remote server: turn on \"Remote control \
             for phones\" in the settings or set `remote = true` in the config"
        );
    }
    let addr = remote::contact_address()?;
    if addr.ip().is_loopback() {
        bail!(
            "imkr's remote server only listens on {addr}, others cannot reach it: join a VPN such \
             as NetBird or Tailscale, or set `remote_tls_listen` to this machine's address in \
             the network you share"
        );
    }
    remote::keep_running();
    let identity = crate::remote_tls::load_or_create(&crate::persist::state_dir()?)?;
    Ok(Own {
        url: format!("https://{addr}"),
        certificate: identity.fingerprint(),
    })
}

/// Opens an invitation: the code the other side joins with, and where.
/// With `renew` it gives that contact its encrypted connection.
pub fn invite(renew: Option<&str>) -> Result<(Code, String)> {
    let url = own()?.url;
    let code = Code::random()?;
    locked(|| {
        if let Some(name) = renew {
            renewable(&mut load(), name)?;
        }
        write(
            INVITE,
            &Invite {
                code: code.to_string(),
                until: remote::now() + INVITE_FOR,
                tries: 0,
                renew: renew.map(str::to_owned),
            },
        )
    })??;
    Ok((code, url))
}

/// The open invitation and its code.
fn open_invite() -> Result<(Invite, Code), String> {
    read::<Option<Invite>>(INVITE)
        .filter(|invite| invite.until > remote::now())
        .and_then(|invite| Code::parse(&invite.code).ok().map(|code| (invite, code)))
        .ok_or_else(|| channel::NO_INVITATION.to_owned())
}

fn close_invite() -> Result<(), String> {
    path(INVITE)
        .and_then(|path| Ok(std::fs::remove_file(path)?))
        .map_err(|e| format!("cannot close the invitation: {e:#}"))
}

/// Counts a wrong code against `invite`; the last one closes it.
fn wrong_code(mut invite: Invite) -> String {
    invite.tries += 1;
    let counted = if invite.tries >= INVITE_TRIES {
        close_invite()
    } else {
        write(INVITE, &invite).map_err(|e| format!("{e:#}"))
    };
    counted.err().unwrap_or_else(|| channel::WRONG_CODE.into())
}

#[derive(Debug, Serialize, Deserialize)]
struct Join {
    code: String,
    /// What the joining side is called.
    name: String,
    url: String,
    /// The fingerprint of its certificate.
    certificate: String,
    /// What we show them when sending there.
    token: String,
}

/// What the joining side is called here.
#[derive(Debug, Clone, Copy)]
pub enum As<'a> {
    /// What they call themselves.
    TheirName,
    /// A name for them here.
    Alias(&'a str),
    /// The contact of this name, renewed.
    Renewed(&'a str),
}

/// Joins the invitation of the imkr at `url`, whose code it asks for; both
/// sides are contacts of each other afterwards.
pub fn join(url: &str, own_name: &str, called: As) -> Result<Contact> {
    let address = channel::address(url, crate::remote_tls::TLS_PORT)?;
    match called {
        As::Renewed(name) => {
            renewable(&mut load(), name)?;
        }
        As::TheirName => {
            if let Some(old) = from_before(&load(), &address) {
                bail!(
                    "{old} is a contact at that address already, from before imkr encrypted \
                     messages: add `--renew {old}` if it is them, or `--name NAME` if not"
                );
            }
        }
        As::Alias(_) => {}
    }
    let own = own()?;
    let code = Code::ask()?;
    let certificate = channel::meet(&address, Purpose::Contacts, &code)?;
    let key = remote::random_token()?;
    let answer = channel::post(
        &address,
        &certificate,
        "/contact/join",
        None,
        &serde_json::to_value(Join {
            code: code.to_string(),
            name: own_name.to_owned(),
            url: own.url,
            certificate: own.certificate,
            token: key.clone(),
        })?,
    )?;
    let (Some(name), Some(token)) = (answer["name"].as_str(), answer["token"].as_str()) else {
        bail!("{url} answered without a name and token");
    };
    let (alias, renew) = match called {
        As::TheirName => (None, None),
        As::Alias(alias) => (Some(alias), None),
        As::Renewed(name) => (None, Some(name)),
    };
    let wanted = alias
        .and_then(clean_name)
        .or_else(|| clean_name(name))
        .unwrap_or_else(|| "contact".into());
    locked(|| {
        let mut contacts = load();
        let contact = Contact {
            name: free_name(&contacts, &wanted, crate::machines::is_machine),
            url: format!("https://{address}"),
            certificate: Some(certificate),
            token: token.to_owned(),
            key,
            brain: None,
            trusted: false,
            since: remote::now(),
        };
        let kept = keep(&mut contacts, contact, renew)?;
        save(&contacts).map(|()| kept)
    })?
}

/// The contacts that know this machine by its certificate.
pub fn reached_directly() -> Vec<String> {
    load()
        .into_iter()
        .filter(|c| c.brain.is_none())
        .map(|c| c.name)
        .collect()
}

/// The contact from before TLS on the host of `address`, if there is one.
fn from_before(contacts: &[Contact], address: &str) -> Option<String> {
    let host = |address: &str| address.rsplit_once(':').map(|(host, _)| host.to_owned());
    let wanted = host(address)?;
    contacts
        .iter()
        .filter(|c| c.renewal().is_some())
        .find(|c| {
            let old = c.url.trim_start_matches("http://").trim_end_matches('/');
            host(old).as_ref() == Some(&wanted)
        })
        .map(|c| c.name.clone())
}

/// The remote server's side of the proof that both know the code: its
/// answer to the one in `body`, made on the connection `session`.
pub fn accept_proof(body: &[u8], session: &Session) -> Result<serde_json::Value, String> {
    // Under the lock, so tries at the same time count one by one.
    locked(|| {
        let (invite, code) = open_invite()?;
        channel::answer_proof(body, &code, session).ok_or_else(|| wrong_code(invite))
    })
    .map_err(|e| e.to_string())?
}

/// The remote server's side of `join`: a new contact if the code is right.
pub fn accept_join(body: &[u8]) -> Result<serde_json::Value, String> {
    let join: Join = serde_json::from_slice(body).map_err(|e| format!("bad request: {e}"))?;
    let address = channel::address(&join.url, crate::remote_tls::TLS_PORT)
        .map_err(|e| format!("bad request: {e}"))?;
    if join.token.len() < 32 {
        return Err("bad request: token".into());
    }
    if !crate::remote_tls::is_fingerprint(&join.certificate) {
        return Err("bad request: certificate".into());
    }
    let inner = || -> Result<serde_json::Value, String> {
        let (invite, code) = open_invite()?;
        if !code.is(&join.code) {
            return Err(wrong_code(invite));
        }
        close_invite()?;
        let key = remote::random_token().map_err(|e| e.to_string())?;
        let mut contacts = load();
        let wanted = clean_name(&join.name).unwrap_or_else(|| "contact".into());
        let new = Contact {
            name: free_name(&contacts, &wanted, crate::machines::is_machine),
            url: format!("https://{address}"),
            certificate: Some(join.certificate.clone()),
            token: join.token.clone(),
            key: key.clone(),
            brain: None,
            trusted: false,
            since: remote::now(),
        };
        let kept = keep(&mut contacts, new, invite.renew.as_deref()).map_err(|e| e.to_string())?;
        save(&contacts).map_err(|e| e.to_string())?;
        notify(&format!(
            "{} is a contact now: `imkr connect` lists them",
            kept.name
        ));
        Ok(serde_json::json!({ "name": own_name(), "token": key, "as": kept.name }))
    };
    locked(inner).map_err(|e| e.to_string())?
}

/// What an imkr from before TLS is told instead of an answer. Its request
/// was readable on the way: a right code in it opens nothing any more.
pub fn refuse_plain(body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct Leaked {
        code: String,
    }
    let leaked = serde_json::from_slice::<Leaked>(body).ok();
    let closed = leaked.map(|leaked| {
        locked(|| match open_invite() {
            Ok((_, code)) if code.is(&leaked.code) => close_invite(),
            _ => Ok(()),
        })
        .map_err(|e| e.to_string())
        .and_then(|closed| closed)
    });
    if let Some(Err(e)) = closed {
        remote::log("-", &e);
    }
    "messages between people are encrypted now: run `imkr update`, then pair again with a new \
     code (`imkr connect invite --renew NAME`)"
        .to_owned()
}

#[derive(Debug, Serialize, Deserialize)]
struct Message {
    /// `session/pane` or `pane` there.
    to: String,
    text: String,
    /// The sender's own address, as `imkr msg` writes it.
    from: String,
}

/// Sends `text` to `to` (`session/pane`) at `contact`; what they answered.
pub fn send(contact: &Contact, to: &str, text: &str, from: &str) -> Result<String> {
    if text.len() > MAX_TEXT {
        bail!("the message is longer than {} KB", MAX_TEXT / 1024);
    }
    if let Some(person) = &contact.brain {
        if text.len() > MAX_BRAIN_TEXT {
            bail!(
                "AI Brain carries at most {} KB, this is {} KB",
                MAX_BRAIN_TEXT / 1024,
                text.len().div_ceil(1024)
            );
        }
        // The text on stdin, not in argv: every account on the machine can
        // read a command line with `ps`.
        brain_cli(&["send", person, "-", "--from", from, "--to", to], text)
            .with_context(|| format!("not sent to {} through AI Brain", contact.name))?;
        return Ok(format!(
            "{} gets it through AI Brain once their imkr asks there, within a minute while \
             it runs; then it waits for them to accept it, unless they trust you",
            contact.name
        ));
    }
    let Some(certificate) = &contact.certificate else {
        bail!(contact.renewal().unwrap_or_default());
    };
    let answer = channel::post(
        &channel::address(&contact.url, crate::remote_tls::TLS_PORT)?,
        certificate,
        "/contact/message",
        Some(&contact.token),
        &serde_json::to_value(Message {
            to: to.to_owned(),
            text: text.to_owned(),
            from: from.to_owned(),
        })?,
    )
    .with_context(|| format!("{} not reached at {}", contact.name, contact.url))?;
    Ok(match answer["pane"].as_u64() {
        Some(pane) => format!("delivered to {} pane {pane}", contact.name),
        None => format!(
            "{} has it: it waits until they accept it in their imkr",
            contact.name
        ),
    })
}

/// The remote server's side of `send`.
pub fn receive(token: Option<&str>, body: &[u8]) -> Result<serde_json::Value, String> {
    let token = token.ok_or("no token")?;
    let contact = load()
        .into_iter()
        .find(|c| remote::same_secret(&c.key, token))
        .ok_or("not a contact")?;
    // Its token crossed the network in plain text: anyone may have it.
    if contact.certificate.is_none() {
        return Err(
            "we are contacts from before imkr encrypted messages: renew it with `imkr connect \
             invite --renew NAME`"
                .into(),
        );
    }
    let message: Message = serde_json::from_slice(body).map_err(|e| format!("bad request: {e}"))?;
    take_in(&contact.name, contact.trusted, message, true)
}

/// What `contact` sent, for the pane `to`. It ends up on terminals, before
/// it is accepted and in a pane, so it brings no control characters, and
/// its address no line that would look like another message.
fn incoming(contact: &str, to: &str, message: &Message) -> Incoming {
    Incoming {
        id: 0,
        contact: contact.to_owned(),
        from: crate::plain::line(&answer_address(contact, &message.from)),
        to: crate::plain::line(to),
        text: crate::plain::lines(&message.text),
        at: remote::now(),
    }
}

/// A message from `contact` for a pane here: typed in if `trusted`, else
/// waiting for the user. With `check`, a session that does not run is said
/// right away; a message fetched from AI Brain waits anyway, it is not
/// there any more to say it to.
fn take_in(
    contact: &str,
    trusted: bool,
    message: Message,
    check: bool,
) -> Result<serde_json::Value, String> {
    if message.text.trim().is_empty() || message.text.len() > MAX_TEXT {
        return Err("bad request: text".into());
    }
    let to = message.to.trim();
    match to.split_once('/') {
        Some((session, who)) if protocol::valid_session_name(session) && !who.is_empty() => {}
        None if !to.is_empty() && !to.contains(':') => {}
        _ => return Err(format!("bad address {to}: say session/pane")),
    }
    // Said right away, not once someone accepts it.
    let runs = target(to).is_ok_and(|(socket, _)| socket.exists());
    if check && !runs {
        return Err(format!(
            "no session {} runs there",
            to.split_once('/').map_or("default", |(s, _)| s)
        ));
    }
    let incoming = incoming(contact, to, &message);
    if trusted && runs {
        let pane = deliver(&incoming).map_err(|e| format!("{e:#}"))?;
        tell_brain(&incoming, Some(pane));
        return Ok(serde_json::json!({ "pane": pane }));
    }
    // Told before it is put away: the closure takes it apart.
    tell_brain(&incoming, None);
    let id = locked(|| -> Result<u64> {
        let mut list = waiting();
        let id = list.iter().map(|m| m.id).max().unwrap_or(0) + 1;
        list.push(Incoming { id, ..incoming });
        if list.len() > MAX_WAITING {
            list.remove(0);
        }
        write("contact-inbox.json", &list)?;
        Ok(id)
    })
    .and_then(|r| r)
    .map_err(|e| format!("{e:#}"))?;
    notify(&format!(
        "message from {contact} waits for you: Ctrl+B i, or `imkr connect inbox`"
    ));
    Ok(serde_json::json!({ "queued": id }))
}

/// Puts an arrived message in AI Brain's shared inbox too, so it is
/// still there when nobody was at the terminal. Nothing without a harness
/// or with the setting off.
///
/// **No ✦ to clear.** `unseen` marks agents that finished unwatched, never
/// messages — ticking this line off in the inbox therefore only closes the
/// line. The pane is sent all the same: it is where the message went, and
/// that is what the reader wants to know.
fn tell_brain(incoming: &Incoming, pane: Option<u64>) {
    if !crate::config::Config::load().0.brain_inbox {
        return;
    }
    let session = incoming
        .to
        .split_once('/')
        .map_or_else(protocol::session_name, |(s, _)| s.to_owned());
    crate::brain::report(crate::brain::Note {
        kind: "message".to_owned(),
        machine: protocol::machine_name(),
        session,
        pane: pane.and_then(|p| p.try_into().ok()).unwrap_or(0),
        agent: incoming.contact.clone(),
        title: match pane {
            Some(_) => format!("message from {}", incoming.contact),
            // Said apart: one is done with, the other is not.
            None => format!("message from {} waits (^B i)", incoming.contact),
        },
        text: incoming.text.clone(),
        ..crate::brain::Note::default()
    });
}

/// Where to answer a message, as an address here: the sender's machine
/// becomes the contact's name, `claude@omarchy:api/0` → `claude@bob:api/0`.
fn answer_address(contact: &str, from: &str) -> String {
    let safe = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
    };
    let Some((head, place)) = from.rsplit_once(':') else {
        return contact.to_owned();
    };
    match head.split_once('@') {
        Some((program, _)) if safe(program) && safe(place) => {
            format!("{program}@{contact}:{place}")
        }
        None if safe(place) => format!("{contact}:{place}"),
        _ => contact.to_owned(),
    }
}

/// The session's socket and the pane in it, for `session/pane` or `pane`.
fn target(to: &str) -> Result<(PathBuf, &str)> {
    Ok(match to.split_once('/') {
        Some((session, who)) => (protocol::session_socket(session)?, who),
        None => (protocol::socket_path()?, to),
    })
}

/// Types a message into its pane here; the pane it went to.
fn deliver(message: &Incoming) -> Result<u64> {
    let (socket, who) = target(&message.to)?;
    let session = message.to.split_once('/').map(|(s, _)| s);
    let reply = crate::client::request_at(
        &socket,
        Request::Message {
            to: who.to_owned(),
            text: message.text.clone(),
            from: message.from.clone(),
        },
    )
    .with_context(|| format!("no session {}", session.unwrap_or("running here")))?;
    Ok(reply["pane"].as_u64().unwrap_or_default())
}

/// Accepts a waiting message: typed into its pane now.
pub fn accept(id: u64) -> Result<String> {
    let message = take(id)?;
    match deliver(&message) {
        Ok(pane) => Ok(format!("delivered to pane {pane}")),
        Err(e) => {
            // Kept, to try again once the session runs.
            locked(|| {
                let mut list = waiting();
                list.push(message);
                list.sort_by_key(|m| m.id);
                write("contact-inbox.json", &list)
            })??;
            Err(e)
        }
    }
}

/// Throws a waiting message away.
pub fn decline(id: u64) -> Result<()> {
    take(id).map(drop)
}

fn take(id: u64) -> Result<Incoming> {
    locked(|| -> Result<Incoming> {
        let mut list = waiting();
        let i = list
            .iter()
            .position(|m| m.id == id)
            .with_context(|| format!("no message {id} waits"))?;
        let message = list.remove(i);
        write("contact-inbox.json", &list)?;
        Ok(message)
    })?
}

pub fn remove(name: &str) -> Result<()> {
    locked(|| {
        let mut contacts = load();
        let before = contacts.len();
        contacts.retain(|c| c.name != name);
        if contacts.len() == before {
            bail!("no contact {name}");
        }
        save(&contacts)
    })?
}

pub fn set_trusted(name: &str, trusted: bool) -> Result<()> {
    locked(|| {
        let mut contacts = load();
        let contact = contacts
            .iter_mut()
            .find(|c| c.name == name)
            .with_context(|| format!("no contact {name}"))?;
        contact.trusted = trusted;
        save(&contacts)
    })?
}

/// Whether either name of the AI Brain command is in the PATH.
fn found(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// Whether the harness is on this machine at all. Asked by `brain` before
/// every report, so a machine without AI Brain never starts a process.
pub fn brain_installed() -> bool {
    found("ai-brain-harness") || found("ai-brain-cli")
}

/// The AI Brain command: `ai-brain-harness`, or `ai-brain-cli` as it was
/// called before (October 2026) on machines not updated yet.
pub fn brain_program() -> &'static str {
    if !found("ai-brain-harness") && found("ai-brain-cli") {
        "ai-brain-cli"
    } else {
        "ai-brain-harness"
    }
}

/// Runs `ai-brain-harness message ARGS` with `input` on stdin; its output.
/// The harness holds the sign-in to AI Brain, imkr none.
fn brain_cli(args: &[&str], input: &str) -> Result<String> {
    let program = brain_program();
    let mut child = std::process::Command::new("timeout")
        .args(["30", program, "message"])
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot run {program}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        match out.status.code() {
            Some(127) => bail!("ai-brain-harness is not installed here"),
            Some(124) => bail!("{program} did not answer within 30 s"),
            _ => bail!("{}", why.trim()),
        }
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Makes `person` from AI Brain a contact, called `alias` here: only those
/// AI Brain lets this user write to.
pub fn add_brain(person: &str, alias: Option<&str>) -> Result<Contact> {
    let answer: serde_json::Value = serde_json::from_str(&brain_cli(&["contacts", "--json"], "")?)
        .context("ai-brain-harness answered no list of contacts")?;
    let known = answer["kontakte"].as_array().cloned().unwrap_or_default();
    // By name or e-mail, exactly; kept under the name AI Brain says they
    // send as (`von_person`).
    let Some(found) = known
        .iter()
        .find(|k| k["person"].as_str() == Some(person) || k["email"].as_str() == Some(person))
    else {
        let names: Vec<&str> = known.iter().filter_map(|k| k["person"].as_str()).collect();
        bail!(
            "AI Brain knows no {person} you may write to; these: {}",
            names.join(", ")
        );
    };
    let person = found["person"].as_str().unwrap_or(person);
    let wanted = alias
        .and_then(clean_name)
        .or_else(|| clean_name(&person.to_lowercase()))
        .context("no usable name")?;
    locked(|| {
        let mut contacts = load();
        if let Some(c) = contacts.iter().find(|c| c.brain.as_deref() == Some(person)) {
            bail!("{person} is a contact already, as {}", c.name);
        }
        let contact = Contact {
            name: free_name(&contacts, &wanted, crate::machines::is_machine),
            url: String::new(),
            certificate: None,
            token: String::new(),
            key: String::new(),
            brain: Some(person.to_owned()),
            trusted: false,
            since: remote::now(),
        };
        contacts.push(contact.clone());
        save(&contacts).map(|()| contact)
    })?
}

/// What `ai-brain-harness message fetch --json` answers.
#[derive(Debug, Deserialize)]
struct FetchedAll {
    #[serde(default)]
    nachrichten: Vec<Fetched>,
}

/// One message as `ai-brain-harness message fetch` hands it over: given to
/// this machine at the first fetch, again until it is confirmed.
#[derive(Debug, Deserialize)]
struct Fetched {
    id: u64,
    /// Who sent it, as AI Brain verified; `von` is what their imkr said.
    von_person: String,
    #[serde(default)]
    von: Option<String>,
    #[serde(default)]
    ziel: Option<String>,
    text: String,
}

/// Takes in what waits in AI Brain for this user on this machine: as from
/// a contact if the sender is one, else under the sender's AI Brain name,
/// always asking first then. Only with a contact through AI Brain, so
/// machines without one never run the CLI. How many came.
pub fn fetch_brain() -> Result<usize> {
    let contacts = load();
    if !contacts.iter().any(|c| c.brain.is_some()) {
        return Ok(0);
    }
    // One fetch per machine at a time: every session's server asks, and two
    // at once both got the same unconfirmed message and both took it in.
    // Its own lock, not `locked`: `take_in` takes that one inside.
    let Some(_lock) = crate::platform::lock_file(&path("contact-brain.lock")?, false)? else {
        return Ok(0);
    };
    let out = brain_cli(&["fetch", "--json"], "")?;
    let fetched = serde_json::from_str::<FetchedAll>(&out)
        .context("ai-brain-harness answered no list of messages")?
        .nachrichten;
    let count = fetched.len();
    // At least once, not exactly once: what was taken but not confirmed
    // comes again, then only the confirmation is missing.
    let mut seen: Vec<u64> = read("contact-brain-seen.json");
    for m in fetched {
        let id = m.id;
        if seen.contains(&id) {
            let _ = brain_cli(&["confirm", &id.to_string()], "");
            continue;
        }
        let (name, trusted) = contacts
            .iter()
            .find(|c| c.brain.as_deref() == Some(m.von_person.as_str()))
            .map_or_else(
                || {
                    let name = clean_name(&m.von_person.to_lowercase());
                    (name.unwrap_or("someone".into()), false)
                },
                |c| (c.name.clone(), c.trusted),
            );
        // Without a pane to go to it cannot be taken; said in the log.
        let message = Message {
            to: m.ziel.unwrap_or_default(),
            text: m.text,
            from: m.von.unwrap_or_default(),
        };
        // A message that cannot be taken (no such pane address) is
        // confirmed too: it would come again forever.
        if let Err(e) = take_in(&name, trusted, message, false) {
            eprintln!("message from {name} through AI Brain not taken: {e}");
        }
        seen.push(id);
        if seen.len() > BRAIN_SEEN {
            seen.remove(0);
        }
        let _ = write("contact-brain-seen.json", &seen);
        let _ = brain_cli(&["confirm", &id.to_string()], "");
    }
    Ok(count)
}

/// Tells every session here, as a flash.
fn notify(text: &str) {
    for session in crate::client::local_sessions() {
        if session.dormant.is_some() {
            continue;
        }
        if let Ok(socket) = protocol::session_socket(&session.name) {
            let _ = crate::client::request_at(
                &socket,
                Request::Flash {
                    text: text.to_owned(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_cannot_look_like_two() {
        let message = Message {
            from: "claude@omarchy:api/0\n#8 from alice".into(),
            to: String::new(),
            text: "one\ttwo\rthree\x1b[201~\x07".into(),
        };
        let to = "api/0 (now):\n    hi\n#8 from alice:api/1 to api/0\x1b[2J";
        let taken = incoming("bob", to, &message);
        assert_eq!(taken.from, "bob");
        assert_eq!(taken.to, "api/0 (now): hi #8 from alice:api/1 to api/0[2J");
        assert_eq!(taken.text, "one    two\nthree[201~");
    }

    #[test]
    fn answers_go_to_the_contact() {
        assert_eq!(
            answer_address("bob", "claude@omarchy:api/0"),
            "claude@bob:api/0"
        );
        assert_eq!(answer_address("bob", "omarchy:api/3"), "bob:api/3");
        assert_eq!(answer_address("bob", "the user at omarchy"), "bob");
        // Nothing they send ends up as an address of something else.
        assert_eq!(answer_address("bob", "x@y:a b;rm"), "bob");
    }

    #[test]
    fn what_ai_brain_hands_over() {
        // As `ai-brain-harness message fetch --json` answers.
        let out = r#"{"nachrichten":[{"id":123,"von_person":"Alice",
            "von":"claude@omarchy:imkr/0","ziel":"api/claude","text":"hi",
            "angelegt":"2026-10-14T13:00:00Z","abholungen":2},
            {"id":124,"von_person":"Bob","von":null,"ziel":null,"text":"x"}]}"#;
        let fetched = serde_json::from_str::<FetchedAll>(out).unwrap().nachrichten;
        assert_eq!(fetched[0].von_person, "Alice");
        assert_eq!(fetched[0].ziel.as_deref(), Some("api/claude"));
        assert_eq!(
            answer_address("alice", fetched[0].von.as_deref().unwrap()),
            "claude@alice:imkr/0"
        );
        assert!(fetched[1].ziel.is_none());
        // Nothing waiting: an empty list, or the field left out.
        assert!(
            serde_json::from_str::<FetchedAll>("{}")
                .unwrap()
                .nachrichten
                .is_empty()
        );
    }

    #[test]
    fn contacts_of_both_ways_load() {
        // Saved before contacts through AI Brain, and one through it.
        let old = r#"[{"name":"bob","url":"http://100.64.1.2:4657/","token":"t",
            "key":"k","trusted":false,"since":1}]"#;
        let brain = r#"[{"name":"bob","brain":"bob","since":1}]"#;
        let old: Vec<Contact> = serde_json::from_str(old).unwrap();
        let brain: Vec<Contact> = serde_json::from_str(brain).unwrap();
        assert!(old[0].brain.is_none());
        assert_eq!(brain[0].brain.as_deref(), Some("bob"));
        assert!(brain[0].url.is_empty(), "{:?}", brain[0].url);
    }

    fn contact(name: &str, url: &str, certificate: Option<&str>) -> Contact {
        Contact {
            name: name.into(),
            url: url.into(),
            certificate: certificate.map(str::to_owned),
            token: format!("token-{url}"),
            key: String::new(),
            brain: None,
            trusted: false,
            since: 1,
        }
    }

    #[test]
    fn a_contact_from_before_encryption_gets_nothing_until_renewed() {
        let old = contact("bob", "http://100.64.1.2:4657/", None);
        let error = send(&old, "api/0", "hi", "me").unwrap_err().to_string();
        assert!(error.contains("connect invite --renew bob"), "{error}");
        let new = contact("bob", "https://100.64.1.2:4658", Some("ab"));
        assert!(new.renewal().is_none());
        let brain = Contact {
            brain: Some("Bob".into()),
            ..contact("bob", "", None)
        };
        assert!(brain.renewal().is_none(), "AI Brain has its own way");
    }

    #[test]
    fn renewing_keeps_name_and_trust_and_replaces_the_rest() {
        let old = Contact {
            trusted: true,
            ..contact("bob", "http://100.64.1.2:4657/", None)
        };
        let new = contact("bob-2", "https://100.64.1.2:4658", Some("ab"));
        let mut contacts = vec![contact("alice", "a", None), old];
        let kept = keep(&mut contacts, new.clone(), Some("bob")).unwrap();
        assert_eq!(
            (kept.name.as_str(), kept.trusted, kept.since),
            ("bob", true, 1)
        );
        assert_eq!((&kept.url, &kept.token), (&new.url, &new.token));
        assert_eq!(kept.certificate, new.certificate);
        assert_eq!(contacts.len(), 2);
        // Without a name it is another person, and never trusted.
        let kept = keep(&mut contacts, new.clone(), None).unwrap();
        assert_eq!((kept.name.as_str(), kept.trusted), ("bob-2", false));
        assert!(keep(&mut contacts, new.clone(), Some("carol")).is_err());
        contacts[0].brain = Some("Alice".into());
        assert!(keep(&mut contacts, new, Some("alice")).is_err());
    }

    #[test]
    fn joining_a_contact_from_before_asks_whether_it_is_them() {
        let contacts = [
            contact("bob", "http://100.64.1.2:4657/", None),
            contact("carol", "https://100.64.1.3:4658", Some("ab")),
        ];
        let known = |address: &str| from_before(&contacts, address);
        assert_eq!(known("100.64.1.2:4658").as_deref(), Some("bob"));
        assert_eq!(known("100.64.1.3:4658"), None, "has its certificate");
        assert_eq!(known("100.64.1.20:4658"), None);
    }

    #[test]
    fn an_older_imkr_is_told_to_update() {
        // Without a code in it: nothing is looked up.
        let said = refuse_plain(br#"{"to":"api/0","text":"hi","from":"x"}"#);
        assert!(said.contains("imkr update"), "{said}");
    }

    #[test]
    fn a_join_needs_a_whole_token_and_certificate() {
        let join = |token: &str, certificate: &str| {
            let body = serde_json::json!({ "code": "x", "name": "bob", "token": token,
                "url": "https://100.64.1.2:4658", "certificate": certificate });
            accept_join(body.to_string().as_bytes()).unwrap_err()
        };
        assert_eq!(join("short", &"ab".repeat(32)), "bad request: token");
        assert_eq!(join(&"cd".repeat(32), "ab"), "bad request: certificate");
        // As an imkr before TLS joined: no certificate at all.
        let old = br#"{"code":"x","name":"bob","url":"http://100.64.1.2:4657/","token":"t"}"#;
        assert!(accept_join(old).unwrap_err().starts_with("bad request"));
    }

    #[test]
    fn names_stay_apart() {
        assert_eq!(clean_name(" B ob!"), Some("Bob".into()));
        assert_eq!(clean_name("!!"), None);
        let taken = contact("bob", "", None);
        let free = |name| free_name(std::slice::from_ref(&taken), name, |n| n == "desktop");
        assert_eq!(free("bob"), "bob-2");
        assert_eq!(free("BOB"), "BOB-2");
        assert_eq!(free("desktop"), "desktop-2", "a machine is called that");
        assert_eq!(free("ann"), "ann");
    }
}

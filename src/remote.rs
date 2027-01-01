//! `imkr remote`: this machine's sessions on a phone, in the app or a
//! browser. The module keeps its old name: it is the HTTP server. A
//! small HTTP server in the binary itself, nothing to set up next to it:
//! the agents that wait or are done with their last lines and buttons to
//! answer, every session and pane, and each pane as a terminal (xterm.js,
//! embedded) over a WebSocket that taps the pane (`Request::Tap`).
//!
//! It listens where it is told (`--listen`, `remote_listen`), else on this
//! machine's VPN address (Tailscale and `NetBird` use 100.64.0.0/10), else
//! on 127.0.0.1. Only paired devices get in: `imkr remote pair` makes a code
//! that is good for ten minutes and five tries, the device keeps a token
//! in a cookie, `imkr remote forget` takes it away again.
//!
//! The apps' API is also served over TLS, on a port of its own
//! (`remote_tls::TLS_PORT`, or `remote_tls_listen`), with a certificate of
//! this machine whose fingerprint the pairing link carries (`remote_tls`).
//! The page stays on plain HTTP: a self-signed certificate in a browser
//! only teaches people to click its warning away.

mod conversation;

use crate::locks::Recover;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::client::Conn;
use crate::config::Config;
use crate::layout::PaneId;
use crate::protocol::{self, ClientMsg, Request, ServerMsg};

/// "imkr" on a phone's keypad.
pub const PORT: u16 = 4657;
/// How long a pairing code is good for, in seconds.
const PAIR_FOR: u64 = 600;
/// Wrong codes before a pairing code is dropped.
const PAIR_TRIES: u32 = 5;
const COOKIE: &str = "imkr_device";
/// The longest token looked at: `random_token` makes 64 hex digits.
const MAX_TOKEN: usize = 128;
/// What a pairing that has no open code is told, whether the code ran out,
/// was used, was dropped after wrong tries or never was: no more than that.
const NAMED_AS_MACHINE: &str =
    "That is the name of this machine, not of the device: name the device after itself.";
const CODE_EXPIRED: &str =
    "The code has expired: run `imkr remote pair` on the machine for a new one.";
/// The longest request taken: headers, and a body of text to type.
const MAX_HEAD: usize = 16 * 1024;
pub(crate) const MAX_BODY: usize = 256 * 1024;
/// How long a client has for its whole request head. A timeout per read let
/// a client hold a thread for ever by sending one byte every 29 seconds.
const HEAD_WITHIN: Duration = Duration::from_secs(20);
/// Connections served at once. Each one is a thread, and the server answers
/// before pairing (`/pair`), so without a ceiling anyone who reaches the port
/// could open threads until the machine runs out.
const MAX_CONNECTIONS: usize = 64;
/// Of those, from one address (an IPv6 /64) at once: one that opens
/// connections and sends nothing cannot keep the others out.
const PER_ADDRESS: usize = 16;
/// Connections being served now, plain and TLS.
static CONNECTIONS: Budget = Budget::new(MAX_CONNECTIONS, PER_ADDRESS);
/// A paired device's connections that stay open (`/api/events`,
/// `/api/watch`, a terminal's `/ws`): a budget of their own, so a full
/// `CONNECTIONS` does not cut a phone off, and they do not fill it.
static STREAMS: Budget = Budget::new(32, 8);

/// Places for connections, `max` in all and `per_address` for one
/// address, as (address, how many).
pub(crate) struct Budget {
    max: usize,
    per_address: usize,
    open: std::sync::Mutex<Vec<(IpAddr, usize)>>,
}

impl Budget {
    pub(crate) const fn new(max: usize, per_address: usize) -> Self {
        Self {
            max,
            per_address,
            open: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// A place for a connection from `ip`, `None` when the budget or that
    /// address's share of it is full.
    pub(crate) fn take(&'static self, ip: IpAddr) -> Option<Place> {
        let key = address_key(ip);
        let mut open = self.open.lock_ok();
        let all: usize = open.iter().map(|(_, n)| n).sum();
        let at = open.iter().position(|(k, _)| *k == key);
        let mine = at.map_or(0, |i| open[i].1);
        if all >= self.max || mine >= self.per_address {
            return None;
        }
        match at {
            Some(i) => open[i].1 += 1,
            None => open.push((key, 1)),
        }
        Some(Place { budget: self, key })
    }

    #[cfg(test)]
    fn open(&self) -> usize {
        self.open.lock_ok().iter().map(|(_, n)| n).sum()
    }
}

/// How connections are counted by address: an IPv4 address alone, IPv6 by
/// its /64, which one machine has for itself and makes up addresses in.
fn address_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let mut bytes = v6.octets();
            bytes[8..].fill(0);
            IpAddr::from(bytes)
        }
        v4 @ IpAddr::V4(_) => v4,
    }
}

/// A connection's place in a `Budget`, given back when dropped.
pub(crate) struct Place {
    budget: &'static Budget,
    key: IpAddr,
}

impl Place {
    /// This connection as a paired device's lasting one: a place in
    /// `streams` instead of this one, or `None` when that is full.
    fn into_stream(self, streams: &'static Budget) -> Option<Place> {
        streams.take(self.key)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut open = self.budget.open.lock_ok();
        if let Some(i) = open.iter().position(|(k, _)| *k == self.key) {
            open[i].1 -= 1;
            if open[i].1 == 0 {
                open.swap_remove(i);
            }
        }
    }
}

/// Whether `request` asks for a connection that stays open.
fn lasting(request: &HttpRequest) -> bool {
    request.method == "GET"
        && matches!(
            request.path.as_str(),
            "/api/events" | "/api/watch" | "/api/conversation/live" | "/api/state/live" | "/ws"
        )
}

/// How an answer begins that goes on as Server-Sent Events.
const EVENT_STREAM: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
      Connection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n";

/// A place among `max` of something, given back when dropped.
struct Slot(&'static std::sync::atomic::AtomicUsize);

impl Slot {
    fn take(open: &'static std::sync::atomic::AtomicUsize, max: usize) -> Option<Slot> {
        use std::sync::atomic::Ordering;
        open.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            (n < max).then_some(n + 1)
        })
        .ok()
        .map(|_| Slot(open))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}
/// How often a terminal's socket looks for output while it waits for input.
const POLL: Duration = Duration::from_millis(15);

const INDEX: &str = include_str!("../web/index.html");
const PAIR_PAGE: &str = include_str!("../web/pair.html");
const MANIFEST: &str = include_str!("../web/manifest.json");
const ICON: &str = include_str!("../web/icon.svg");
const XTERM_JS: &str = include_str!("../web/vendor/xterm.js");
const XTERM_CSS: &str = include_str!("../web/vendor/xterm.css");
const FIT_JS: &str = include_str!("../web/vendor/addon-fit.js");
/// Nerd Fonts' symbols, for the icons prompts and programs use: phones have
/// no such font.
const SYMBOLS_FONT: &[u8] = include_bytes!("../web/vendor/symbols-nerd-font-mono.woff2");

pub fn main(args: &[String]) -> Result<()> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => serve(None, false),
        ["--listen", addr] => serve(Some(addr), false),
        ["--background"] => background(),
        ["--background", DETACHED] => {
            // Nobody gets this far through the gate. One that imkr up to
            // 0.21.228 started for a paired machine has its mark still,
            // also after it replaced itself (#2105).
            crate::pairing::leave_gate();
            serve(None, true)
        }
        ["pair"] => {
            let Addresses { wanted, page, .. } = addresses(&Config::load().0, None)?;
            let tls = tls_listen_addr(wanted)?;
            let dir = crate::persist::state_dir()?;
            let fingerprint = crate::remote_tls::load_or_create(&dir)?.fingerprint();
            let code = new_code(&dir)?;
            let url = pair_url(page, &code, Some((app_address(tls), &fingerprint)));
            print_qr(&url);
            println!("Pairing code: {code} (good for {} minutes)", PAIR_FOR / 60);
            println!("Open on the device: {url}");
            if let Some(moved) = page_moved(wanted, page) {
                println!("{moved}");
            }
            println!(
                "The app checks this machine's certificate: SHA-256 {}",
                crate::remote_tls::shown(&fingerprint)
            );
            for at in [page, tls] {
                if let Some(hint) = firewall_hint(at) {
                    println!("{hint}");
                }
            }
            Ok(())
        }
        ["rotate-cert"] => {
            let dir = crate::persist::state_dir()?;
            let fingerprint = crate::remote_tls::rotate(&dir)?.fingerprint();
            println!(
                "New certificate for the apps: SHA-256 {}",
                crate::remote_tls::shown(&fingerprint)
            );
            println!(
                "Every app paired before now refuses this machine (its certificate is not the \
                 one it was paired with): pair each phone again with `imkr remote pair`, and \
                 `imkr remote forget NAME` the old entries. A running imkr remote serves the \
                 new certificate from its next connection on."
            );
            let people = crate::contacts::reached_directly();
            if !people.is_empty() {
                println!(
                    "So do your contacts {}: renew each once with `imkr connect invite --renew \
                     NAME`.",
                    people.join(", ")
                );
            }
            Ok(())
        }
        ["devices"] => {
            let devices = load_devices(&crate::persist::state_dir()?);
            if devices.is_empty() {
                println!("No paired devices; `imkr remote pair` pairs one.");
            }
            for device in devices {
                let when = protocol::chrono_like(device.paired).unwrap_or_default();
                println!("{}  (paired {when})", device.name);
            }
            Ok(())
        }
        ["forget", name] => {
            let gone = forget(&crate::persist::state_dir()?, name)?;
            println!("forgot {gone} device(s)");
            Ok(())
        }
        // For ai-brain-harness, which shows this page in AI Brain and
        // carries what it asks for instead of `imkr remote` here.
        ["page"] => {
            print!("{}", page());
            Ok(())
        }
        ["state"] => {
            println!("{}", state(None));
            Ok(())
        }
        ["send"] => {
            let mut body = Vec::new();
            std::io::stdin().read_to_end(&mut body)?;
            // Through the gate: on a third machine it would be the user here.
            // Not in `send`, as the page's own process may have been started
            // by a session of a paired machine (`pairing::leave_gate`).
            if serde_json::from_slice::<Send>(&body).is_ok_and(|send| send.host.is_some()) {
                crate::cli::refuse_to_pass_on("what `imkr remote send` types")?;
            }
            let reply = send(&body);
            println!("{}", String::from_utf8_lossy(&reply.body));
            if !reply.status.starts_with('2') {
                std::process::exit(1);
            }
            Ok(())
        }
        _ => bail!(
            "usage: imkr remote [--listen ADDR[:PORT]] | imkr remote pair | imkr remote devices | imkr remote forget NAME|all | imkr remote rotate-cert | imkr remote page|state|send"
        ),
    }
}

/// Where to listen: `asked`, else the setting `remote_listen`, else this
/// machine's VPN address, else 127.0.0.1; on `PORT` unless one is given.
pub fn listen_addr(asked: Option<&str>) -> Result<SocketAddr> {
    listen_addr_in(&Config::load().0, asked)
}

fn listen_addr_in(config: &Config, asked: Option<&str>) -> Result<SocketAddr> {
    let wanted = asked.or(config.remote_listen.as_deref());
    let Some(wanted) = wanted.filter(|w| !w.trim().is_empty()) else {
        let ip = vpn_address().unwrap_or(IpAddr::from([127, 0, 0, 1]));
        return Ok(SocketAddr::new(ip, PORT));
    };
    let wanted = wanted.trim();
    if let Ok(addr) = wanted.parse::<SocketAddr>() {
        return Ok(addr);
    }
    let ip: IpAddr = wanted
        .parse()
        .with_context(|| format!("{wanted} is no address to listen on, e.g. 100.64.1.2:{PORT}"))?;
    Ok(SocketAddr::new(ip, PORT))
}

/// Where the page is served over plain HTTP when `imkr remote` is to listen
/// on `wanted`: there only if nobody on the way can read it (`stays_private`)
/// or the user said so (`remote_plain_page`). Else on the VPN address, if
/// `wanted` is every address, or on this machine alone.
fn page_addr(wanted: SocketAddr, plain_anywhere: bool) -> SocketAddr {
    if plain_anywhere || stays_private(wanted.ip()) {
        return wanted;
    }
    let ip = vpn_address()
        .filter(|_| wanted.ip().is_unspecified())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    SocketAddr::new(ip, wanted.port())
}

/// The addresses of an `imkr remote`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Addresses {
    /// Where it is to listen.
    wanted: SocketAddr,
    /// Where its page is served.
    page: SocketAddr,
    /// Where the apps' TLS port is, unless `remote_tls_listen` is no address.
    tls: Option<SocketAddr>,
}

/// Where `imkr remote` serves by `config` and the interfaces there are now.
fn addresses(config: &Config, asked: Option<&str>) -> Result<Addresses> {
    let wanted = listen_addr_in(config, asked)?;
    Ok(Addresses {
        wanted,
        page: page_addr(wanted, config.remote_plain_page),
        tls: tls_addr_from(wanted, config.remote_tls_listen.as_deref()).ok(),
    })
}

/// The page of this machine's `imkr remote` as other devices open it; empty
/// when it is off or they cannot, because the page stays on this machine.
pub fn page_link(config: &Config) -> String {
    let Ok(at) = addresses(config, None) else {
        return String::new();
    };
    let page = app_address(at.page);
    if !config.remote || page.ip().is_loopback() {
        return String::new();
    }
    url(page)
}

/// What is said when the page is not served where it was asked for.
fn page_moved(wanted: SocketAddr, page: SocketAddr) -> Option<String> {
    (wanted != page).then(|| {
        format!(
            "The page is served on {page}, not on {wanted}: it is plain HTTP, and outside this \
             machine and a VPN anyone on the way could read the login. The apps are not \
             affected, they speak TLS. For the page elsewhere use `tailscale serve {}` or a TLS \
             proxy of your own in front of {page}, or set `remote_plain_page = true` to serve \
             it unencrypted all the same.",
            page.port()
        )
    })
}

/// Where another person's imkr reaches this one: the apps' TLS port.
pub(crate) fn contact_address() -> Result<SocketAddr> {
    Ok(app_address(tls_listen_addr(listen_addr(None)?)?))
}

/// Where the apps' TLS port listens: the setting `remote_tls_listen`, else
/// the address of the plain listener `plain`, on `TLS_PORT` unless one is
/// given. A LAN address there is the opt-in to phones in the home Wi-Fi.
pub fn tls_listen_addr(plain: SocketAddr) -> Result<SocketAddr> {
    let configured = Config::load().0.remote_tls_listen;
    tls_addr_from(plain, configured.as_deref())
}

fn tls_addr_from(plain: SocketAddr, configured: Option<&str>) -> Result<SocketAddr> {
    let port = crate::remote_tls::TLS_PORT;
    let Some(wanted) = configured.map(str::trim).filter(|w| !w.is_empty()) else {
        return Ok(SocketAddr::new(plain.ip(), port));
    };
    if let Ok(addr) = wanted.parse::<SocketAddr>() {
        return Ok(addr);
    }
    let ip: IpAddr = wanted.parse().with_context(|| {
        format!("remote_tls_listen: {wanted} is no address to listen on, e.g. 192.168.1.20:{port}")
    })?;
    Ok(SocketAddr::new(ip, port))
}

/// The address the apps are told to use for the TLS port `tls`: the one it
/// listens on, or for every address (`0.0.0.0`) the VPN address, else one in
/// a private network (the home Wi-Fi), else loopback.
fn app_address(tls: SocketAddr) -> SocketAddr {
    if !tls.ip().is_unspecified() {
        return tls;
    }
    let lan = || {
        interfaces()
            .into_iter()
            .map(|(_, ip)| ip)
            .find(|ip| match ip {
                IpAddr::V4(v4) => v4.is_private(),
                IpAddr::V6(_) => false,
            })
    };
    let ip = vpn_address()
        .or_else(lan)
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    SocketAddr::new(ip, tls.port())
}

/// This machine's address in a Tailscale or `NetBird` network: both hand out
/// addresses from 100.64.0.0/10, which nothing else on a LAN uses.
pub fn vpn_address() -> Option<IpAddr> {
    interfaces()
        .into_iter()
        .map(|(_, ip)| ip)
        .find(|ip| match ip {
            IpAddr::V4(v4) => {
                let [a, b, ..] = v4.octets();
                a == 100 && (64..128).contains(&b)
            }
            IpAddr::V6(_) => false,
        })
}

/// This machine's IPv4 addresses with the names of their interfaces.
fn interfaces() -> Vec<(String, IpAddr)> {
    let mut found = Vec::new();
    // SAFETY: getifaddrs fills a list that freeifaddrs frees; it is only
    // read in between.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&raw mut list) != 0 {
            return found;
        }
        let mut at = list;
        while !at.is_null() {
            let addr = (*at).ifa_addr;
            if !addr.is_null() && i32::from((*addr).sa_family) == libc::AF_INET {
                #[expect(
                    clippy::cast_ptr_alignment,
                    reason = "getifaddrs aligns an AF_INET address as a sockaddr_in"
                )]
                let v4 = &*(addr as *const libc::sockaddr_in);
                let ip = std::net::Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr));
                let name = std::ffi::CStr::from_ptr((*at).ifa_name)
                    .to_string_lossy()
                    .into_owned();
                found.push((name, IpAddr::V4(ip)));
            }
            at = (*at).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

/// What to run when ufw is on and keeps others from `addr`: nothing would
/// reach it, and they only see that nobody answers.
pub(crate) fn firewall_hint(addr: SocketAddr) -> Option<String> {
    let conf = std::fs::read_to_string("/etc/ufw/ufw.conf").ok()?;
    let rules = std::fs::read_to_string("/etc/ufw/user.rules").ok()?;
    let interface = interfaces()
        .into_iter()
        .find(|(_, ip)| *ip == addr.ip())
        .map(|(name, _)| name);
    ufw_hint(&conf, &rules, addr, interface.as_deref())
}

fn ufw_hint(conf: &str, rules: &str, addr: SocketAddr, interface: Option<&str>) -> Option<String> {
    if addr.ip().is_loopback() || !conf.lines().any(|l| l.trim() == "ENABLED=yes") {
        return None;
    }
    let port = addr.port();
    let dport = format!("--dport {port} ");
    if rules
        .lines()
        .any(|l| l.contains(&dport) && l.contains("-j ACCEPT"))
    {
        return None;
    }
    let on = interface.map_or(String::new(), |name| format!("in on {name} "));
    Some(format!(
        "The firewall (ufw) keeps other devices out. To let them in:\n  \
         sudo ufw allow {on}to any port {port} proto tcp"
    ))
}

/// Shows `text` as a QR code for a phone's camera, if this is a terminal:
/// two rows of modules per line, in black and white of their own so that
/// the terminal's colors do not invert it.
fn print_qr(text: &str) {
    use std::io::IsTerminal;
    if !std::io::stdout().is_terminal() {
        return;
    }
    for line in qr_lines(text).unwrap_or_default() {
        println!("{line}");
    }
}

fn qr_lines(text: &str) -> Option<Vec<String>> {
    // A quiet zone of two modules all around.
    const QUIET: usize = 2;
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let size = width + 2 * QUIET;
    let dark = |x: usize, y: usize| {
        (QUIET..QUIET + width).contains(&x)
            && (QUIET..QUIET + width).contains(&y)
            && colors[(y - QUIET) * width + (x - QUIET)] == qrcode::Color::Dark
    };
    let mut lines = Vec::new();
    for y in (0..size).step_by(2) {
        let mut line = String::new();
        for x in 0..size {
            let fg = if dark(x, y) { 30 } else { 97 };
            let bg = if dark(x, y + 1) { 40 } else { 107 };
            let _ = write!(line, "\x1b[{fg};{bg}m▀");
        }
        line.push_str("\x1b[0m");
        lines.push(line);
    }
    Some(lines)
}

fn url(addr: SocketAddr) -> String {
    format!("http://{addr}/")
}

/// The pairing link: the page's address, so a browser opens the page, and
/// for the apps the address of the TLS port and its certificate's
/// fingerprint (`tls=HOST:PORT&fp=HEX`), which browsers leave alone.
fn pair_url(addr: SocketAddr, code: &str, tls: Option<(SocketAddr, &str)>) -> String {
    match tls {
        Some((at, fingerprint)) => {
            format!("http://{addr}/pair?code={code}&tls={at}&fp={fingerprint}")
        }
        None => format!("http://{addr}/pair?code={code}"),
    }
}

/// Said when the server listens where its plain HTTP leaves the machine
/// unencrypted: the device cookie is a login, and over a LAN or the internet
/// anyone on the way can read it. Loopback stays on the machine, and a
/// Tailscale or `NetBird` address (100.64.0.0/10) is inside `WireGuard`.
fn cleartext_warning(addr: SocketAddr) -> Option<String> {
    (!stays_private(addr.ip())).then(|| {
        format!(
            "warning: {addr} is outside loopback and a VPN. The page speaks plain HTTP \
             (`remote_plain_page`), so the device cookie that logs in a phone crosses this \
             network unencrypted. Listen on a Tailscale/NetBird address or 127.0.0.1 behind a \
             TLS proxy."
        )
    })
}

/// Whether plain HTTP to `ip` is read by nobody on the way.
fn stays_private(ip: IpAddr) -> bool {
    ip.is_loopback() || crate::machines::in_vpn(&ip.to_string())
}

fn serve(asked: Option<&str>, background: bool) -> Result<()> {
    let dir = crate::persist::state_dir()?;
    // Held as long as this process serves.
    let _running = if background {
        Some(run_alone(&dir)?)
    } else {
        None
    };
    let at = addresses(&Config::load().0, asked)?;
    let addr = at.page;
    for said in [page_moved(at.wanted, addr), cleartext_warning(addr)]
        .into_iter()
        .flatten()
    {
        // The log is stderr: in the terminal, or `remote.log`.
        log("-", &said);
    }
    let listener = match TcpListener::bind(addr) {
        Ok(listener) => listener,
        // Two starts at once, or one while another restarts itself: the
        // first one serves, this one says so and leaves it be.
        Err(e) if background && e.kind() == std::io::ErrorKind::AddrInUse => {
            log(
                "-",
                &format!("{addr} is served already, by another imkr remote: this one ends"),
            );
            std::process::exit(TAKEN);
        }
        Err(e) => return Err(e).with_context(|| format!("cannot listen on {addr}")),
    };
    note_serving(&dir, addr);
    // Without it the page is still served: an update that finds the port
    // taken must not take the page down with it.
    let tls = start_tls(at.wanted, addr, &dir)
        .inspect_err(|e| {
            log(
                "-",
                &format!("the apps' TLS port is off, only the page is served: {e:#}"),
            );
        })
        .ok();
    let tls_note = tls.as_ref().map(|tls| {
        format!(
            "the apps over TLS on {}, certificate SHA-256 {}",
            tls.addr,
            crate::remote_tls::shown(&tls.fingerprint)
        )
    });
    let listening: Vec<SocketAddr> = std::iter::once(addr)
        .chain(tls.as_ref().map(|tls| tls.addr))
        .collect();
    restart_when_changed(asked.map(str::to_owned), at);
    if background {
        log(
            "-",
            &format!(
                "serving on {} (imkr {}, process {})",
                url(addr),
                env!("CARGO_PKG_VERSION"),
                std::process::id()
            ),
        );
        if let Some(note) = &tls_note {
            log("-", note);
        }
        for at in &listening {
            if let Some(hint) = firewall_hint(*at) {
                log("-", &hint.replace('\n', ""));
            }
        }
    }
    if !background {
        println!("imkr remote on {}", url(addr));
        if let Some(note) = &tls_note {
            println!("{}{}", note[..1].to_uppercase(), &note[1..]);
        }
        if let Some(tls) = tls
            .as_ref()
            .filter(|tls| !tls.addr.ip().is_loopback() && vpn_address() != Some(tls.addr.ip()))
        {
            println!(
                "The apps reach it outside the VPN too ({}): over TLS, with the certificate \
                 checked and the token still required.",
                tls.addr
            );
        }
        if addr.ip().is_loopback() {
            println!(
                "Only this machine reaches the page: on a phone, use the app, or a VPN \
                 (Tailscale, NetBird)."
            );
        } else if addr.ip().is_unspecified() {
            println!("Warning: every network this machine is on reaches it.");
        }
        for at in &listening {
            if let Some(hint) = firewall_hint(*at) {
                println!("{hint}");
            }
        }
        if load_devices(&dir).is_empty() {
            let code = code_at_start(&dir)?;
            let app = tls
                .as_ref()
                .map(|tls| (tls.offer.app_address, tls.fingerprint.as_str()));
            let url = pair_url(addr, &code, app);
            print_qr(&url);
            println!("No device paired yet. Code: {code}, or open {url}");
        } else {
            println!("`imkr remote pair` pairs another device.");
        }
    }
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        // Full: the connection is closed unanswered rather than queued.
        let Some(place) = stream
            .peer_addr()
            .ok()
            .and_then(|peer| CONNECTIONS.take(peer.ip()))
        else {
            continue;
        };
        let offered = tls.as_ref().and_then(|tls| {
            let (_, fingerprint) = tls.certificate.current().ok()?;
            Some((tls.offer, fingerprint))
        });
        let _ = std::thread::Builder::new()
            .name("remote".into())
            .spawn(move || handle(stream, offered, place));
    }
    Ok(())
}

/// The apps' TLS port, serving.
struct TlsPort {
    addr: SocketAddr,
    certificate: std::sync::Arc<crate::remote_tls::Served>,
    /// The certificate's at the start, for what is printed.
    fingerprint: String,
    offer: TlsOffer,
}

/// Starts the apps' TLS port for an `imkr remote` that is to listen on
/// `wanted` and serves its page at `page`, with the certificate in `dir`
/// (made now if there is none).
fn start_tls(wanted: SocketAddr, page: SocketAddr, dir: &Path) -> Result<TlsPort> {
    let tls_addr = tls_listen_addr(wanted)?;
    let certificate = std::sync::Arc::new(crate::remote_tls::Served::new(dir)?);
    let listener = TcpListener::bind(tls_addr).with_context(|| {
        format!("cannot listen on {tls_addr} for the apps (TLS): see `remote_tls_listen`")
    })?;
    let (_, fingerprint) = certificate.current()?;
    let offer = TlsOffer {
        app_address: app_address(tls_addr),
        same_ip: tls_addr.ip() == page.ip() || tls_addr.ip().is_unspecified(),
    };
    let serving = certificate.clone();
    std::thread::Builder::new()
        .name("remote-tls".into())
        .spawn(move || serve_tls(&listener, &serving, offer))?;
    Ok(TlsPort {
        addr: tls_addr,
        certificate,
        fingerprint,
        offer,
    })
}

/// Where the apps find the TLS port, for `/api/tls`.
#[derive(Debug, Clone, Copy)]
struct TlsOffer {
    /// What a pairing link would say.
    app_address: SocketAddr,
    /// Whether the TLS port takes connections on the address of the page
    /// too: then an app asking there is told to stay at that address.
    same_ip: bool,
}

/// Serves the apps' API over TLS, one thread a connection, within the same
/// `CONNECTIONS` as the page.
fn serve_tls(listener: &TcpListener, certificate: &crate::remote_tls::Served, offer: TlsOffer) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let Some(place) = stream
            .peer_addr()
            .ok()
            .and_then(|peer| CONNECTIONS.take(peer.ip()))
        else {
            continue;
        };
        let served = certificate.current();
        let _ = std::thread::Builder::new()
            .name("remote-tls".into())
            .spawn(move || match served {
                Ok((config, fingerprint)) => {
                    handle_tls(stream, config, fingerprint, offer, place);
                }
                Err(e) => log("-", &format!("TLS: {e:#}")),
            });
    }
}

/// Whether `now` are other addresses than `serving`, seen twice in a row: a
/// VPN that comes up or goes changes them more than once in a moment.
/// `seen` is what the last look found.
fn moved(serving: Addresses, seen: &mut Addresses, now: Addresses) -> bool {
    let twice = *seen == now;
    *seen = now;
    twice && now != serving
}

/// The config `text`, unless a mistake in it leaves open where to serve:
/// then `imkr remote` stays where it is. Any other mistake costs its own
/// setting only.
fn says_where(text: &str) -> Option<Config> {
    // In `remote_listen`, `remote_tls_listen` and `remote_plain_page`, and
    // in most misspellings of them; also below a table, where they do not
    // count.
    let about = |text: &str| {
        ["remote", "listen", "plain_page"]
            .iter()
            .any(|part| text.contains(part))
    };
    let (config, problems) = crate::config::tolerant::parse(text);
    let in_doubt = |problem: &crate::config::tolerant::Problem| {
        // A line that is not TOML has no key to go by.
        let line = text.lines().nth(problem.line.saturating_sub(1));
        about(&problem.key) || problem.key.is_empty() && line.is_some_and(about)
    };
    (config.unread.is_none() && !problems.iter().any(in_doubt)).then_some(config)
}

/// Runs this program again in place of this process, same process id, same
/// log, when `imkr update` replaced the binary, or when it is to serve
/// elsewhere than at `serving` now: the VPN came up or went, or the settings
/// changed. Open pages and apps connect again by themselves.
fn restart_when_changed(asked: Option<String>, serving: Addresses) {
    let Ok(exe) = crate::protocol::own_exe() else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("remote-update".into())
        .spawn(move || {
            let mut seen = serving;
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let elsewhere = crate::config::path()
                    .and_then(|path| crate::config::read(&path))
                    .is_ok_and(|text| {
                        says_where(&text.unwrap_or_default())
                            .and_then(|config| addresses(&config, asked.as_deref()).ok())
                            .is_some_and(|now| moved(serving, &mut seen, now))
                    });
                let why = if crate::platform::exe_replaced() {
                    "the binary was replaced: restarting as the new one"
                } else if elsewhere {
                    "the addresses to serve at changed: restarting there"
                } else {
                    continue;
                };
                if exe.exists() {
                    log("-", why);
                    let args: Vec<String> = std::env::args().skip(1).collect();
                    let e =
                        crate::platform::restart_as(std::process::Command::new(&exe).args(args));
                    log("-", &format!("could not restart: {e}"));
                    return;
                }
            }
        });
}

/// The second argument of the `imkr remote --background` that serves,
/// started by `background`: it serves instead of starting another.
const DETACHED: &str = "--detached";
/// How a detached remote ends when another serves its address already.
const TAKEN: i32 = 3;
/// How long `background` waits for the remote it started to serve.
const STARTS_WITHIN: Duration = Duration::from_secs(10);
/// Beyond this size the log moves to `remote.log.old` at the next start.
const LOG_KEEPS: u64 = 1 << 20;

/// Whether something answers on `addr`, the address `imkr remote` listens
/// on (asked on loopback when that is every address).
fn answers(addr: SocketAddr) -> bool {
    let probe = if addr.ip().is_unspecified() {
        SocketAddr::new(IpAddr::from([127, 0, 0, 1]), addr.port())
    } else {
        addr
    };
    TcpStream::connect_timeout(&probe, Duration::from_millis(500)).is_ok()
}

/// Locked by the `imkr remote` that runs in the background, for as long as
/// it does: wherever it serves, no other is started beside it.
fn run_lock(dir: &Path) -> PathBuf {
    dir.join("remote.lock")
}

/// Whether an `imkr remote` runs in the background.
fn runs_in_background(dir: &Path) -> bool {
    matches!(crate::platform::lock_file(&run_lock(dir), false), Ok(None))
}

/// The lock of `run_lock`; ends this process when another holds it. For a
/// moment one may: a start that looks, a child of this very process while it
/// restarts.
fn run_alone(dir: &Path) -> Result<std::fs::File> {
    for _ in 0..20 {
        if let Some(held) = crate::platform::lock_file(&run_lock(dir), false)? {
            return Ok(held);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    log("-", "another imkr remote runs already: this one ends");
    std::process::exit(TAKEN);
}

/// `imkr remote --background`: starts the remote detached from the caller,
/// writing `<state>/remote.log`, and returns once it serves; at once when
/// one serves already.
fn background() -> Result<()> {
    let addr = addresses(&Config::load().0, None)?.page;
    let dir = crate::persist::state_dir()?;
    if answers(addr) || runs_in_background(&dir) {
        println!("{}", serves_already(addr, first_serving(&dir)));
        return Ok(());
    }
    let log_path = dir.join("remote.log");
    let (mut child, from) = start_detached(&log_path)?;
    let ours = format!("process {})", child.id());
    let since = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.code() == Some(TAKEN) {
                println!(
                    "{}: another start came first",
                    serves_already(addr, first_serving(&dir))
                );
                return Ok(());
            }
            bail!(
                "imkr remote ended at once ({status}): see {}",
                log_path.display()
            );
        }
        let written = std::fs::read(&log_path).unwrap_or_default();
        if String::from_utf8_lossy(written.get(from..).unwrap_or_default()).contains(&ours) {
            println!(
                "imkr remote serves on {} in the background (process {}), log in {}",
                url(addr),
                child.id(),
                log_path.display()
            );
            return Ok(());
        }
        if since.elapsed() > STARTS_WITHIN {
            bail!(
                "imkr remote (process {}) does not serve on {addr} after {} seconds: see {}",
                child.id(),
                STARTS_WITHIN.as_secs(),
                log_path.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Which remote serves here, for a start that finds the address taken:
/// noted in `remote-serving.json` as soon as it listens, again after a
/// restart for a new binary.
#[derive(Serialize, Deserialize)]
struct Serving {
    pid: u32,
    version: String,
    /// Where its page is; not said by versions up to 0.21.227.
    #[serde(default)]
    page: Option<SocketAddr>,
}

fn serving_path(dir: &Path) -> PathBuf {
    dir.join("remote-serving.json")
}

/// Notes that this process serves here, with its version and its `page`.
fn note_serving(dir: &Path, page: SocketAddr) {
    let serving = Serving {
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").into(),
        page: Some(page),
    };
    if let Ok(bytes) = serde_json::to_vec(&serving) {
        let _ = write_private(&serving_path(dir), &bytes);
    }
}

/// The remote noted as serving here, if that process still runs as imkr.
fn serving(dir: &Path) -> Option<Serving> {
    let noted: Serving = serde_json::from_slice(&std::fs::read(serving_path(dir)).ok()?).ok()?;
    crate::platform::parent_and_name(noted.pid)
        .is_some_and(|(_, name)| name.starts_with("imkr"))
        .then_some(noted)
}

/// `serving`, waited for a moment: the one that came first notes itself
/// right after it listens.
fn first_serving(dir: &Path) -> Option<Serving> {
    (0..40).find_map(|_| {
        serving(dir).or_else(|| {
            std::thread::sleep(Duration::from_millis(50));
            None
        })
    })
}

/// What is said to a start that finds `serving` running, whose page is to
/// be at `addr`.
fn serves_already(addr: SocketAddr, serving: Option<Serving>) -> String {
    let Some(serving) = serving else {
        return format!("imkr remote already serves on {}", url(addr));
    };
    let page = serving.page.unwrap_or(addr);
    let moves = if page == addr {
        String::new()
    } else {
        format!(", and moves to {} within seconds", url(addr))
    };
    format!(
        "imkr remote already serves on {} (imkr {}, process {}){moves}",
        url(page),
        serving.version,
        serving.pid
    )
}

/// Starts the serving `imkr remote --background --detached`, its stderr
/// appended to `log`; with the length the log had before, where its lines
/// start.
fn start_detached(log: &Path) -> Result<(std::process::Child, usize)> {
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(log).is_ok_and(|meta| meta.len() > LOG_KEEPS) {
        let _ = std::fs::rename(log, log.with_extension("log.old"));
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("cannot open {}", log.display()))?;
    let from = usize::try_from(file.metadata()?.len()).unwrap_or(usize::MAX);
    let mut cmd = detached()?;
    cmd.stderr(file);
    crate::platform::detach(&mut cmd);
    let child = cmd.spawn().context("cannot start imkr remote")?;
    Ok((child, from))
}

/// `imkr remote` as it serves on by itself: for the devices paired here,
/// also when a paired machine had it started.
fn detached() -> Result<std::process::Command> {
    let mut cmd = std::process::Command::new(crate::protocol::own_exe()?);
    cmd.args(["remote", "--background", DETACHED])
        .env_remove("IMKR_SOCKET")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    crate::pairing::start_ungated(&mut cmd);
    Ok(cmd)
}

/// Starts `imkr remote --background` if it is switched on and nothing answers
/// on its address; called now and then by every server, so it runs after
/// a reboot and comes back if it ended.
pub fn keep_running() {
    let config = Config::load().0;
    if !config.remote {
        return;
    }
    let Ok(at) = addresses(&config, None) else {
        return;
    };
    // One that serves elsewhere still moves there by itself.
    let runs = crate::persist::state_dir().is_ok_and(|dir| runs_in_background(&dir));
    if runs || answers(at.page) {
        return;
    }
    let Ok(exe) = crate::protocol::own_exe() else {
        return;
    };
    let started = std::process::Command::new(exe)
        .args(["remote", "--background"])
        .env_remove("IMKR_SOCKET")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if let Ok(mut child) = started {
        // Waited for, so it does not linger as a zombie when it ends: it
        // ends once the remote it started serves.
        let _ = std::thread::Builder::new()
            .name("remote-wait".into())
            .spawn(move || child.wait());
    }
}

// --- Devices and pairing ---

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Device {
    name: String,
    token: String,
    /// Seconds since 1970.
    paired: u64,
    /// Where the device takes its notifications, `POST /api/push`. Kept
    /// with the pairing, so `imkr remote forget` stops them too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    push: Option<DevicePush>,
}

/// A device's `UnifiedPush` endpoint, its Web Push keys and the kinds of
/// events it wants.
///
/// The endpoint is a capability: whoever has it can show this device a
/// notification. With the keys it is kept in the private devices file and
/// never logged; the log names the endpoint's host at most
/// (`push::host_of`).
#[derive(Clone, Serialize, Deserialize)]
struct DevicePush {
    endpoint: String,
    /// The device's P-256 public key and auth secret, base64url, as the
    /// connector gives them (`webpush::DeviceKeys`).
    #[serde(default)]
    p256dh: String,
    #[serde(default)]
    auth: String,
    on: Vec<String>,
}

impl std::fmt::Debug for DevicePush {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DevicePush")
            .field("host", &crate::push::host_of(&self.endpoint))
            .field("on", &self.on)
            .finish_non_exhaustive()
    }
}

/// The kinds a device may ask for, as `push::Push::on` names them.
const PUSH_KINDS: [&str; 5] = ["blocked", "failed", "account", "done", "question"];
/// The longest endpoint taken: distributors give well under this.
const MAX_ENDPOINT: usize = 2048;

/// The devices paired here that want events of `kind` (`test` reaches
/// every one), for `push::send`.
pub(crate) fn push_targets(kind: &str) -> Vec<crate::push::Target> {
    crate::persist::state_dir().map_or_default(|dir| targets_in(&dir, kind))
}

/// Whether a device is paired here: it may keep a live connection open
/// (`GET /api/events`), so events go into the live spool.
pub(crate) fn any_device() -> bool {
    crate::persist::state_dir().is_ok_and(|dir| !load_devices(&dir).is_empty())
}

fn targets_in(dir: &Path, kind: &str) -> Vec<crate::push::Target> {
    load_devices(dir)
        .into_iter()
        .filter_map(|d| d.push)
        .filter(|p| kind == "test" || p.on.iter().any(|k| k == kind))
        .filter_map(|p| {
            // Kept only once checked: a file edited by hand is skipped.
            let keys = crate::webpush::DeviceKeys::parse(&p.p256dh, &p.auth).ok()?;
            Some(crate::push::Target {
                endpoint: p.endpoint,
                keys,
            })
        })
        .collect()
}

/// Whether notifications may go to `endpoint`: HTTPS, or plain HTTP only
/// to this machine or into a VPN (100.64.0.0/10), where nobody on the way
/// reads it. An address with a user in it is refused: it hides the host.
fn endpoint_allowed(endpoint: &str) -> bool {
    if endpoint.len() > MAX_ENDPOINT
        || endpoint
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let authority = crate::push::host_of(endpoint);
    !authority.is_empty()
        && !authority.contains('@')
        && crate::curl::refuse_readable(endpoint).is_ok()
}

/// `POST /api/push` from `device`: `{"endpoint": "https://…", "on": [kinds]}`
/// keeps where it takes notifications, `{"endpoint": null}` stops them.
fn set_push(dir: &Path, device: &Device, body: &[u8]) -> Response {
    #[derive(Deserialize)]
    struct Asked {
        endpoint: Option<String>,
        #[serde(default)]
        p256dh: String,
        #[serde(default)]
        auth: String,
        #[serde(default)]
        on: Option<Vec<String>>,
    }
    let Ok(asked) = serde_json::from_slice::<Asked>(body) else {
        return Response::error("400 Bad Request", "expected endpoint, p256dh, auth and on");
    };
    let push = match asked.endpoint {
        None => None,
        Some(endpoint) => {
            if !endpoint_allowed(&endpoint) {
                return Response::error(
                    "400 Bad Request",
                    "the endpoint must be an https address (plain http only to this machine \
                     or inside a VPN, 100.64.0.0/10)",
                );
            }
            // Messages are encrypted for the device (RFC 8291): without its
            // keys nothing is sent at all.
            if let Err(why) = crate::webpush::DeviceKeys::parse(&asked.p256dh, &asked.auth) {
                return Response::error(
                    "400 Bad Request",
                    &format!("the endpoint needs the device's Web Push keys: {why}"),
                );
            }
            let on: Vec<String> = asked
                .on
                .unwrap_or_else(|| crate::push::Push::default().on)
                .into_iter()
                .filter(|k| PUSH_KINDS.contains(&k.as_str()))
                .collect();
            Some(DevicePush {
                endpoint,
                p256dh: asked.p256dh,
                auth: asked.auth,
                on,
            })
        }
    };
    let Ok(_lock) = devices_locked(dir) else {
        return Response::error("500 Internal Server Error", "could not save the device");
    };
    let mut devices = load_devices(dir);
    let Some(entry) = devices.iter_mut().find(|d| d.name == device.name) else {
        return Response::error("401 Unauthorized", "not paired");
    };
    entry.push.clone_from(&push);
    if save_devices(dir, &devices).is_err() {
        return Response::error("500 Internal Server Error", "could not save the device");
    }
    let note = match &push {
        Some(p) => format!(
            "device {} takes {} by {}",
            device.name,
            p.on.join(","),
            crate::push::host_of(&p.endpoint)
        ),
        None => format!("device {} takes no notifications", device.name),
    };
    Response::json(&serde_json::json!({
        "on": push.map_or_default(|p| p.on),
    }))
    .noted(note)
}

#[derive(Debug, Serialize, Deserialize)]
struct Pairing {
    code: String,
    until: u64,
    tries: u32,
}

fn devices_path(dir: &Path) -> PathBuf {
    dir.join("remote-devices.json")
}

// --- Who is connected ---

/// A paired device that has the page open, for the sidebar of the
/// sessions here (`Places::remote_devices`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub device: String,
    pub address: String,
    /// When it last asked for something.
    pub at: u64,
    /// The pane it shows as a terminal, as `session › pane`, with the
    /// machine in front when it is another one.
    #[serde(default)]
    pub viewing: Option<String>,
}

/// How long a device counts as there after it last asked: the page asks
/// every 3 s while shown, a terminal says it is there every `STILL_THERE`.
const SEEN_FOR: u64 = 15;
const STILL_THERE: Duration = Duration::from_secs(5);

static SEEN: std::sync::Mutex<Vec<Seen>> = std::sync::Mutex::new(Vec::new());

fn seen_path(dir: &Path) -> PathBuf {
    dir.join("remote-seen.json")
}

/// Notes that `device` asked from `address`, showing `viewing` (or not,
/// `Some(None)`; `None` keeps what it showed), for `connected`.
fn note_seen(dir: &Path, device: &str, address: &str, viewing: Option<Option<String>>) {
    let mut seen = SEEN.lock_ok();
    let now = now();
    seen.retain(|s| s.at + SEEN_FOR > now || s.viewing.is_some());
    let at = seen.iter().position(|s| s.device == device);
    let old = at.map(|i| seen[i].clone());
    let entry = if let Some(i) = at {
        &mut seen[i]
    } else {
        seen.push(Seen {
            device: device.to_owned(),
            ..Seen::default()
        });
        seen.last_mut().expect("pushed")
    };
    address.clone_into(&mut entry.address);
    entry.at = now;
    if let Some(viewing) = viewing {
        entry.viewing = viewing;
    }
    // Written when something shows differently, else every few seconds.
    let changed = old.is_none_or(|old| {
        old.viewing != entry.viewing || old.address != entry.address || old.at + 4 <= now
    });
    if changed && let Ok(bytes) = serde_json::to_vec(&*seen) {
        let _ = write_private(&seen_path(dir), &bytes);
    }
}

/// The devices that have the page of `imkr remote` here open now.
pub fn connected() -> Vec<Seen> {
    let Some(seen) = crate::persist::state_dir()
        .ok()
        .and_then(|dir| std::fs::read(seen_path(&dir)).ok())
        .and_then(|bytes| serde_json::from_slice::<Vec<Seen>>(&bytes).ok())
    else {
        return Vec::new();
    };
    let now = now();
    seen.into_iter().filter(|s| s.at + SEEN_FOR > now).collect()
}

fn pairing_path(dir: &Path) -> PathBuf {
    dir.join("remote-pairing.json")
}

/// The paired devices, read again only when the file changed: every
/// request asks, and a live connection asks every second. A change is
/// never missed (`seen`): a device forgotten must not get in once more.
fn load_devices(dir: &Path) -> Vec<Device> {
    static READ: std::sync::Mutex<Vec<(PathBuf, crate::seen::Seen, Vec<Device>)>> =
        std::sync::Mutex::new(Vec::new());
    let path = devices_path(dir);
    // Held while reading: nobody gets the devices from before meanwhile.
    let mut read = READ.lock_ok();
    let at = read.iter().position(|(p, ..)| *p == path);
    let (_, mut seen, had) = at.map_or_else(Default::default, |i| read.swap_remove(i));
    let devices: Vec<Device> = if seen.changed(&path) {
        // Nobody is paired as long as it cannot be read, tried again at
        // the next request.
        let Ok(held) = std::fs::read(&path) else {
            return Vec::new();
        };
        serde_json::from_slice(&held).unwrap_or_default()
    } else {
        had
    };
    // One file in the server; tests have a world each.
    if read.len() >= 8 {
        read.remove(0);
    }
    read.push((path, seen, devices.clone()));
    devices
}

/// The names of the devices paired with `imkr remote` in `dir`.
#[cfg(test)]
pub fn device_names(dir: &Path) -> Vec<String> {
    load_devices(dir).into_iter().map(|d| d.name).collect()
}

/// Forgets the device `name` (or `all`): its token and where it took
/// notifications. How many went.
fn forget(dir: &Path, name: &str) -> Result<usize> {
    let _lock = devices_locked(dir)?;
    let mut devices = load_devices(dir);
    let before = devices.len();
    devices.retain(|d| name != "all" && d.name != name);
    if devices.len() == before {
        bail!("no paired device {name}, see `imkr remote devices`");
    }
    save_devices(dir, &devices)?;
    Ok(before - devices.len())
}

fn save_devices(dir: &Path, devices: &[Device]) -> Result<()> {
    write_private(&devices_path(dir), &serde_json::to_vec_pretty(devices)?)
}

/// Holds the lock of the devices file and the pairing code until dropped:
/// read, changed and written again by the threads of `imkr remote` and by
/// `imkr remote forget`, none of them may write over another's change.
fn devices_locked(dir: &Path) -> Result<std::fs::File> {
    crate::platform::lock_file(&dir.join("remote-devices.lock"), true)
        .context("cannot lock the devices")?
        .context("a waiting lock is always taken")
}

/// Writes a file only this user reads: tokens let anyone type into panes.
/// Put in place whole, from a file of this write's own: two writers at
/// once leave one's file or the other's, never one torn between them.
pub(crate) fn write_private(path: &PathBuf, bytes: &[u8]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let write = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.{write}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(written?)
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// A new pairing code, replacing any earlier one: `ABCD-EFGH`, without
/// letters that look alike.
fn new_code(dir: &Path) -> Result<String> {
    let _lock = devices_locked(dir)?;
    write_code(dir)
}

/// The pairing code `imkr remote` shows when it starts with no device
/// paired: the one that is still good, else a new one. A new one would make
/// the code `imkr remote pair` printed while it started a wrong one.
fn code_at_start(dir: &Path) -> Result<String> {
    let _lock = devices_locked(dir)?;
    match good_pairing(dir) {
        Some(pairing) => Ok(pairing.code),
        None => write_code(dir),
    }
}

/// The pairing code in force, unless it has expired.
fn good_pairing(dir: &Path) -> Option<Pairing> {
    std::fs::read_to_string(pairing_path(dir))
        .ok()
        .and_then(|text| serde_json::from_str::<Pairing>(&text).ok())
        .filter(|p| p.until > now())
}

/// `new_code` with the devices locked.
fn write_code(dir: &Path) -> Result<String> {
    let code = random_code()?;
    let pairing = Pairing {
        code: code.clone(),
        until: now() + PAIR_FOR,
        tries: 0,
    };
    write_private(&pairing_path(dir), &serde_json::to_vec(&pairing)?)?;
    Ok(code)
}

/// A phone's code to type over: `ABCD-EFGH`.
fn random_code() -> Result<String> {
    let mut code = random_letters::<8>()?;
    code.insert(4, '-');
    Ok(code)
}

/// `N` letters and digits by chance, none that look alike.
pub(crate) fn random_letters<const N: usize>() -> Result<String> {
    // 32 of them, so every byte's remainder is as likely as any other.
    const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    Ok(random_bytes::<N>()?
        .iter()
        .map(|b| char::from(LETTERS[usize::from(*b) % LETTERS.len()]))
        .collect())
}

/// `bytes` as lowercase hex digits.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

/// A secret for a device or a contact, as 64 hex digits.
pub(crate) fn random_token() -> Result<String> {
    random_bytes::<32>().map(|bytes| hex(&bytes))
}

/// Whether two secrets are the same, in a time that does not tell how much
/// of one was right.
pub(crate) fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn same_code(a: &str, b: &str) -> bool {
    let clean = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_uppercase())
            .collect()
    };
    clean(a) == clean(b)
}

/// Pairs a device with `code`, the current pairing code: its token and the
/// name it got. The page (`POST /pair`) and the apps (`POST /api/pair`) both
/// come here, so a code is good once and for `PAIR_TRIES` wrong ones either way.
///
/// A device named like this machine is refused before the code is looked
/// at, so the code stays good for the right name: it is a name typed into
/// the wrong field, and the list of devices could not tell them apart.
fn pair(dir: &Path, code: &str, name: &str) -> Result<(String, String), &'static str> {
    if name.trim().eq_ignore_ascii_case(&protocol::machine_name()) {
        return Err(NAMED_AS_MACHINE);
    }
    // Also counts the wrong codes of requests at once one by one.
    let _lock = devices_locked(dir).map_err(|_| "could not save the device")?;
    let path = pairing_path(dir);
    let Some(mut pairing) = good_pairing(dir) else {
        return Err(CODE_EXPIRED);
    };
    if !same_code(&pairing.code, code) {
        pairing.tries += 1;
        if pairing.tries >= PAIR_TRIES {
            let _ = std::fs::remove_file(&path);
        } else if let Ok(bytes) = serde_json::to_vec(&pairing) {
            let _ = write_private(&path, &bytes);
        }
        return Err("Wrong code.");
    }
    let _ = std::fs::remove_file(&path);
    let token = random_token().map_err(|_| "no randomness")?;
    let mut devices = load_devices(dir);
    let mut name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_owned();
    if name.is_empty() {
        name = "device".into();
    }
    let base = name.clone();
    let mut n = 2;
    while devices.iter().any(|d| d.name == name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    devices.push(Device {
        name: name.clone(),
        token: token.clone(),
        paired: now(),
        push: None,
    });
    save_devices(dir, &devices).map_err(|_| "could not save the device")?;
    Ok((token, name))
}

// --- HTTP ---

pub(crate) struct HttpRequest {
    /// Who asked, by address.
    pub(crate) peer: String,
    pub(crate) method: String,
    pub(crate) path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    pub(crate) body: Vec<u8>,
}

impl HttpRequest {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.header("cookie")?.split(';').find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then_some(value)
        })
    }

    /// The device this request comes from, if it is a paired one: by its
    /// cookie (the page), else by `Authorization: Bearer` (the apps).
    fn device(&self, dir: &Path) -> Option<Device> {
        let token = self
            .cookie(COOKIE)
            .or_else(|| self.header("authorization")?.strip_prefix("Bearer "))?;
        // Turned away before any comparison: nothing, or more than a token.
        if token.is_empty() || token.len() > MAX_TOKEN {
            return None;
        }
        load_devices(dir)
            .into_iter()
            .find(|d| same_secret(&d.token, token))
    }

    /// Whether a page of this server sent it, not some other site in the
    /// same browser: browsers send `Origin` with every POST and WebSocket.
    fn same_origin(&self) -> bool {
        match (self.header("origin"), self.header("host")) {
            (Some(origin), Some(host)) => origin
                .split_once("://")
                .is_some_and(|(_, rest)| rest.trim_end_matches('/') == host),
            (None, _) => true,
            _ => false,
        }
    }
}

/// A connection a request comes in on: plain, or TLS over TCP. Either way
/// its socket's timeouts are what keep a slow client from holding a thread.
pub(crate) trait Socket: Read + Write {
    fn tcp(&self) -> &TcpStream;

    /// Until when every read of the connection may wait, `None` for no
    /// end: for a connection that reads more than once to fill its buffer.
    fn until(&mut self, _deadline: Option<Instant>) {}
}

impl Socket for Timed {
    fn tcp(&self) -> &TcpStream {
        &self.tcp
    }

    fn until(&mut self, deadline: Option<Instant>) {
        self.until = deadline;
    }
}

impl Socket for rustls::StreamOwned<rustls::ServerConnection, Timed> {
    fn tcp(&self) -> &TcpStream {
        &self.sock.tcp
    }

    /// TLS reads as often as a handshake or a record takes before the
    /// first byte of a request comes out: each read waits only for what is
    /// left before `deadline`, so a byte now and then cannot stretch it.
    fn until(&mut self, deadline: Option<Instant>) {
        self.sock.until = deadline;
    }
}

/// A TCP socket whose reads give up at a deadline while one is set
/// (`Socket::until`): what a request is read from, plain or under TLS.
pub(crate) struct Timed {
    tcp: TcpStream,
    until: Option<Instant>,
}

impl Timed {
    pub(crate) fn new(tcp: TcpStream) -> Self {
        Self { tcp, until: None }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(until) = self.until {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.tcp.set_read_timeout(Some(left))?;
        }
        self.tcp.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.tcp.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

/// The request coming in, `None` when the connection closes before it.
pub(crate) fn read_request<S: Socket>(reader: &mut BufReader<S>) -> Result<Option<HttpRequest>> {
    read_request_within(reader, HEAD_WITHIN, |_| None)
}

/// How long a recording to dictate may take to come in, head and body:
/// up to `transcribe::MAX_AUDIO` over a slow mobile link.
const DICTATION_WITHIN: Duration = Duration::from_secs(120);

/// `read_request` for `imkr remote`: a paired device may also send a
/// recording to dictate (`POST /api/dictate`), up to
/// `transcribe::MAX_AUDIO`. Everyone else, and every other request, stays
/// under `MAX_BODY`, so nobody unpaired makes the server hold megabytes,
/// and `within` (`HEAD_WITHIN` from the connection on); a recording within `DICTATION_WITHIN`.
fn read_app_request<S: Socket>(
    reader: &mut BufReader<S>,
    dir: &Path,
    within: Duration,
) -> Result<Option<HttpRequest>> {
    read_request_within(reader, within, |head| {
        ((head.method.as_str(), head.path.as_str()) == ("POST", "/api/dictate")
            && head.device(dir).is_some())
        .then_some(DICTATION_WITHIN)
    })
}

/// `read_request`, with `within` for the whole request, head and body:
/// every read waits only for what is left (`Timed`), so a trickle of bytes
/// cannot stretch it. A request `large` takes (it gives how long all of it
/// may take) may carry up to `transcribe::MAX_AUDIO`.
pub(crate) fn read_request_within<S: Socket>(
    reader: &mut BufReader<S>,
    within: Duration,
    large: impl Fn(&HttpRequest) -> Option<Duration>,
) -> Result<Option<HttpRequest>> {
    let started = std::time::Instant::now();
    let deadline = started + within;
    let before_timeout = reader.get_ref().tcp().read_timeout()?;
    reader.get_mut().until(Some(deadline));
    let mut head = Vec::new();
    let mut line_start = 0;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            bail!("request head not complete within {} s", within.as_secs());
        }
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            if head.is_empty() {
                return Ok(None);
            }
            bail!("closed in the middle of a request");
        }
        let newline = buffer.iter().position(|&b| b == b'\n');
        let take = newline.map_or(buffer.len(), |at| at + 1);
        head.extend_from_slice(&buffer[..take]);
        reader.consume(take);
        if head.len() > MAX_HEAD {
            bail!("headers too long");
        }
        if newline.is_some() {
            let line = &head[line_start..];
            if line == b"\r\n" || line == b"\n" {
                break;
            }
            line_start = head.len();
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers: HashMap<String, String> = lines
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|l| l.parse().ok())
        .unwrap_or(0);
    let mut request = HttpRequest {
        peer: String::new(),
        method,
        path: path.to_owned(),
        query: parse_query(query),
        headers,
        body: Vec::new(),
    };
    let large = (length > MAX_BODY).then(|| large(&request)).flatten();
    let limit = if large.is_some() {
        crate::transcribe::MAX_AUDIO
    } else {
        MAX_BODY
    };
    if length > limit {
        bail!("body too long");
    }
    if let Some(within) = large {
        reader.get_mut().until(Some(started + within));
    }
    request.body = vec![0; length];
    reader
        .read_exact(&mut request.body)
        .context("body not complete in time")?;
    reader.get_mut().until(None);
    reader.get_ref().tcp().set_read_timeout(before_timeout)?;
    Ok(Some(request))
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (!key.is_empty()).then(|| (percent_decode(key), percent_decode(value)))
        })
        .collect()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) struct Response {
    status: &'static str,
    kind: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    /// What goes into the log: why a request was turned away, or that a
    /// device was paired.
    note: Option<String>,
}

impl Response {
    fn new(status: &'static str, kind: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            kind,
            headers: Vec::new(),
            body: body.into(),
            note: None,
        }
    }

    fn noted(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    pub(crate) fn json(value: &serde_json::Value) -> Self {
        Self::new("200 OK", "application/json", value.to_string())
    }

    pub(crate) fn error(status: &'static str, message: &str) -> Self {
        Self::new(
            status,
            "application/json",
            serde_json::json!({ "error": message }).to_string(),
        )
        .noted(message)
    }

    fn with(mut self, name: &'static str, value: String) -> Self {
        self.headers.push((name, value));
        self
    }

    pub(crate) fn write_to(self, stream: &mut impl Write) -> std::io::Result<()> {
        let mut head = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\
             X-Content-Type-Options: nosniff\r\nReferrer-Policy: same-origin\r\n\
             X-Frame-Options: DENY\r\n",
            self.status,
            self.kind,
            self.body.len()
        );
        if !self
            .headers
            .iter()
            .any(|(name, _)| *name == "Cache-Control")
        {
            head.push_str("Cache-Control: no-store\r\n");
        }
        for (name, value) in &self.headers {
            let _ = writeln!(head, "{name}: {value}\r");
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(&self.body)?;
        stream.flush()
    }
}

/// A line for the log (stderr, `<state>/remote.log` when in the background),
/// with the time and who asked.
pub(crate) fn log(peer: &str, text: &str) {
    eprintln!("{}", log_line(&stamp(), peer, text));
}

/// A line of the log. What a stranger sent may be in it (the path of a
/// request nobody let in), and the log is read in a terminal (#2064).
fn log_line(at: &str, peer: &str, text: &str) -> String {
    let (peer, text) = (crate::plain::line(peer), crate::plain::line(text));
    format!("{at} {peer} {text}")
}

/// Now as local date and time, for the log.
fn stamp() -> String {
    let t: libc::time_t = now().cast_signed();
    // SAFETY: localtime_r only writes the `tm` it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r only writes the `tm` it is given.
    if unsafe { libc::localtime_r(&raw const t, &raw mut tm) }.is_null() {
        return t.to_string();
    }
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// What a request is answered from: where the devices, the pairing code and
/// who is connected are kept, and what `/api/state` shows. The real ones in
/// `handle`; tests give their own, so they never touch the real machine.
struct Here {
    dir: PathBuf,
    state: fn(Option<String>) -> serde_json::Value,
    /// The apps' TLS port and its certificate's fingerprint, for `/api/tls`.
    tls: Option<(TlsOffer, String)>,
    /// Tells a session's keeper that a question was answered from a device
    /// (`question::tell_keeper`).
    tell: fn(&str, String),
    /// Hands a session's keeper a note of the user, from the sender named
    /// last (`question::send_to_keeper`).
    follow_up: fn(&str, String, String) -> Result<()>,
    /// The speech-to-text service recordings go to (`[transcribe]`).
    dictation: crate::transcribe::Transcribe,
}

/// Answers one connection; what goes wrong goes into the log.
fn handle(stream: TcpStream, tls: Option<(TlsOffer, String)>, place: Place) {
    let peer = stream
        .peer_addr()
        .map_or("?".into(), |addr| addr.ip().to_string());
    let result = (|| -> Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        let mut reader = BufReader::new(Timed::new(stream.try_clone()?));
        let dir = crate::persist::state_dir()?;
        // Closed without a word: `keep_running` looking whether it runs.
        let Some(mut request) = read_app_request(&mut reader, &dir, HEAD_WITHIN)? else {
            return Ok(());
        };
        request.peer.clone_from(&peer);
        let mut stream = stream;
        let here = Here {
            dir,
            state,
            tls,
            tell: crate::question::tell_keeper,
            follow_up: crate::question::send_to_keeper,
            dictation: Config::load().0.transcribe,
        };
        let Some(_place) = place_for(place, &request, &here.dir) else {
            return Ok(
                Response::error("503 Service Unavailable", "too many live connections")
                    .write_to(&mut stream)?,
            );
        };
        if streamed(&request) {
            stream.set_write_timeout(Some(Duration::from_secs(30)))?;
            let tcp = stream.try_clone()?;
            return Ok(stream_to(&here, &request, &mut stream, || {
                still_open(&tcp)
            })?);
        }
        let response = if request.method == "GET" && request.path == "/ws" {
            match request.device(&here.dir) {
                Some(_) if request.same_origin() => return Ok(terminal(stream, &here, &request)?),
                Some(_) => Response::error("403 Forbidden", "wrong origin"),
                None => Response::error("403 Forbidden", "not paired"),
            }
        } else {
            route(&here, &request)
        };
        if let Some(note) = &response.note {
            log(
                &peer,
                &format!(
                    "{} {} → {}: {note}",
                    request.method, request.path, response.status
                ),
            );
        }
        response.write_to(&mut stream)?;
        Ok(())
    })();
    if let Err(e) = &result {
        log(&peer, &format!("{e:#}"));
    }
}

/// The place `request` is served in: a paired device's lasting connection
/// moves from `CONNECTIONS` to `STREAMS` (`None` when that is full),
/// everything else keeps `place`.
fn place_for(place: Place, request: &HttpRequest, dir: &Path) -> Option<Place> {
    if lasting(request) && request.device(dir).is_some() {
        place.into_stream(&STREAMS)
    } else {
        Some(place)
    }
}

/// Whether `request` asks for one of the streams of Server-Sent Events.
fn streamed(request: &HttpRequest) -> bool {
    request.method == "GET"
        && matches!(
            request.path.as_str(),
            "/api/events" | "/api/watch" | "/api/conversation/live" | "/api/state/live"
        )
}

/// Serves the stream `request` asks for (`streamed`) while `open`.
fn stream_to(
    here: &Here,
    request: &HttpRequest,
    out: &mut impl Write,
    open: impl Fn() -> bool,
) -> std::io::Result<()> {
    match request.path.as_str() {
        "/api/events" => events(here, request, out, open),
        "/api/watch" => watch(here, request, out, open),
        "/api/conversation/live" => conversation::live(here, request, out, open),
        _ => state_live(here, request, out, open, &LIVE_STATE),
    }
}

/// Answers one connection on the apps' TLS port: the handshake with this
/// machine's certificate, then only the apps' API (`/api/…`) and other
/// people's imkrs (`/contact/…`). The page and its terminals stay on the
/// plain port.
fn handle_tls(
    stream: TcpStream,
    config: std::sync::Arc<rustls::ServerConfig>,
    fingerprint: String,
    offer: TlsOffer,
    place: Place,
) {
    let peer = stream
        .peer_addr()
        .map_or("?".into(), |addr| addr.ip().to_string());
    let result = (|| -> Result<()> {
        // `HEAD_WITHIN` for all of it: the first byte, the handshake (which
        // runs inside the first read) and the head.
        let until = Instant::now() + HEAD_WITHIN;
        stream.set_read_timeout(Some(HEAD_WITHIN))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        if crate::channel::speaks_plain(&stream)? {
            return refuse_plain(stream);
        }
        let connection = rustls::ServerConnection::new(config)?;
        let mut reader = BufReader::new(rustls::StreamOwned::new(connection, Timed::new(stream)));
        let dir = crate::persist::state_dir()?;
        let left = until.saturating_duration_since(Instant::now());
        let Some(mut request) = read_app_request(&mut reader, &dir, left)? else {
            return Ok(());
        };
        request.peer.clone_from(&peer);
        let here = Here {
            dir,
            state,
            tls: Some((offer, fingerprint)),
            tell: crate::question::tell_keeper,
            follow_up: crate::question::send_to_keeper,
            dictation: Config::load().0.transcribe,
        };
        let Some(_place) = place_for(place, &request, &here.dir) else {
            let stream = reader.get_mut();
            Response::error("503 Service Unavailable", "too many live connections")
                .write_to(stream)?;
            stream.conn.send_close_notify();
            stream.flush()?;
            return Ok(());
        };
        if streamed(&request) {
            let stream = reader.get_mut();
            let tcp = stream.sock.tcp.try_clone()?;
            stream_to(&here, &request, stream, || still_open(&tcp))?;
            stream.conn.send_close_notify();
            stream.flush()?;
            return Ok(());
        }
        let response = if request.path.starts_with("/contact/") {
            let purpose = crate::channel::Purpose::Contacts;
            let session = crate::channel::Session::of(&reader.get_ref().conn, purpose)?;
            route_contact(&request, &session)
        } else {
            route_tls(&here, &request)
        };
        if let Some(note) = &response.note {
            log(
                &peer,
                &format!(
                    "TLS {} {} → {}: {note}",
                    request.method, request.path, response.status
                ),
            );
        }
        let stream = reader.get_mut();
        response.write_to(stream)?;
        stream.conn.send_close_notify();
        stream.flush()?;
        Ok(())
    })();
    if let Err(e) = &result {
        log(&peer, &format!("TLS: {e:#}"));
    }
}

/// Whether `host`, a request's `Host`, names this machine: an address,
/// `localhost`, one of `names` (its imkr name and host name), or one of
/// them in the VPN's own domain (Tailscale's `*.ts.net`, `NetBird`'s
/// `netbird.cloud` and `netbird.selfhosted`) or as `.local`. A name only
/// someone else's DNS gives is not, whatever it points to.
fn own_host(host: &str, names: &[String]) -> bool {
    let name = if let Some(v6) = host.strip_prefix('[') {
        v6.split_once(']').map_or(v6, |(ip, _)| ip)
    } else {
        host.rsplit_once(':')
            .filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit()))
            .map_or(host, |(name, _)| name)
    };
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    if name.parse::<IpAddr>().is_ok() || name == "localhost" {
        return true;
    }
    names
        .iter()
        .map(|n| n.to_ascii_lowercase())
        .filter(|n| !n.is_empty())
        .any(|own| {
            name == own
                || name
                    .strip_prefix(&own)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .is_some_and(|domain| {
                        domain.ends_with(".ts.net")
                            || ["netbird.cloud", "netbird.selfhosted", "local"].contains(&domain)
                    })
        })
}

/// What other people's imkrs are answered (`contacts`), over TLS only;
/// `session` is what a proof of the invitation's code is bound to.
fn route_contact(request: &HttpRequest, session: &crate::channel::Session) -> Response {
    use crate::contacts;
    // Other imkrs, not browsers: those send `Origin`, and `Content-Type:
    // application/json` takes a preflight we never allow.
    if request.method != "POST"
        || request.header("origin").is_some()
        || request.header("content-type") != Some("application/json")
    {
        return Response::error("403 Forbidden", "only for imkr");
    }
    let answer = match request.path.as_str() {
        "/contact/prove" => contacts::accept_proof(&request.body, session),
        "/contact/join" => contacts::accept_join(&request.body),
        "/contact/message" => {
            let token = request
                .header("authorization")
                .and_then(|h| h.strip_prefix("Bearer "));
            contacts::receive(token, &request.body)
        }
        _ => return Response::error("404 Not Found", "no such path"),
    };
    match answer {
        Ok(value) => {
            let new = value["as"].as_str().map(|name| format!("contact {name}"));
            let response = Response::json(&value);
            match new {
                Some(note) => response.noted(note),
                None => response,
            }
        }
        Err(e) => Response::error("403 Forbidden", &e),
    }
}

/// How plain HTTP is answered where only TLS is spoken.
pub(crate) const PLAIN_REFUSED: &str = "426 Upgrade Required";

/// Tells a client that speaks plain HTTP to the TLS port why it gets
/// nothing there: an imkr from before `channel`, or a browser.
fn refuse_plain(mut stream: TcpStream) -> Result<()> {
    let mut reader = BufReader::new(Timed::new(stream.try_clone()?));
    let Some(request) = read_request(&mut reader)? else {
        return Ok(());
    };
    let said = if request.path.starts_with("/contact/") {
        crate::contacts::refuse_plain(&request.body)
    } else {
        "this port speaks TLS only".to_owned()
    };
    Response::error(PLAIN_REFUSED, &said).write_to(&mut stream)?;
    bail!("{} {} in plain HTTP refused", request.method, request.path)
}

/// What the TLS port answers: the apps' API, nothing of the page.
fn route_tls(here: &Here, request: &HttpRequest) -> Response {
    if request.path.starts_with("/api/") {
        route(here, request)
    } else {
        Response::error("404 Not Found", "only the apps' API is served over TLS")
    }
}

fn route(here: &Here, request: &HttpRequest) -> Response {
    let cached = |kind, body: &[u8]| {
        Response::new("200 OK", kind, body).with("Cache-Control", "public, max-age=86400".into())
    };
    let device = request.device(&here.dir);
    // A page of another site whose name now points here (DNS rebinding)
    // gets nothing an unpaired visitor could: it never has a token. Other
    // imkrs may name this machine as they like (`/contact/…` turns
    // browsers away by `Origin`), and the files every visitor gets the
    // same (`public`) tell nothing.
    let public = request.method == "GET"
        && matches!(
            request.path.as_str(),
            "/xterm.js"
                | "/xterm.css"
                | "/addon-fit.js"
                | "/manifest.json"
                | "/icon.svg"
                | "/symbols.woff2"
        );
    if device.is_none()
        && !public
        && !request.path.starts_with("/contact/")
        && !request
            .header("host")
            .is_none_or(|host| own_host(host, &[protocol::machine_name(), protocol::hostname()]))
    {
        return Response::error("421 Misdirected Request", "not a name of this machine");
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/xterm.js") => cached("text/javascript", XTERM_JS.as_bytes()),
        ("GET", "/xterm.css") => cached("text/css", XTERM_CSS.as_bytes()),
        ("GET", "/addon-fit.js") => cached("text/javascript", FIT_JS.as_bytes()),
        ("GET", "/manifest.json") => cached("application/manifest+json", MANIFEST.as_bytes()),
        ("GET", "/icon.svg") => cached("image/svg+xml", ICON.as_bytes()),
        ("GET", "/symbols.woff2") => cached("font/woff2", SYMBOLS_FONT),
        // Other people's imkrs, not browsers: those send `Origin`, and
        // `Content-Type: application/json` takes a preflight we never allow.
        ("POST", "/contact/join" | "/contact/message")
            if request.header("origin").is_some()
                || request.header("content-type") != Some("application/json") =>
        {
            Response::error("403 Forbidden", "only for imkr")
        }
        ("POST", "/contact/join" | "/contact/message") => {
            Response::error(PLAIN_REFUSED, &crate::contacts::refuse_plain(&request.body))
        }
        ("GET", "/pair") => pair_page(request.query.get("code").map_or("", String::as_str), ""),
        ("POST", "/pair") => {
            if !request.same_origin() {
                return Response::error("403 Forbidden", "wrong origin");
            }
            let form = parse_query(&String::from_utf8_lossy(&request.body));
            let code = form.get("code").map_or("", String::as_str);
            let name = form.get("name").map_or("", String::as_str);
            match pair(&here.dir, code, name) {
                Ok((token, name)) => Response::new("303 See Other", "text/plain", "paired")
                    .noted(format!("paired device {name}"))
                    .with("Location", "/".into())
                    .with(
                        "Set-Cookie",
                        format!(
                            "{COOKIE}={token}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Strict"
                        ),
                    ),
                Err(message) => pair_page(code, message),
            }
        }
        ("GET", "/") if device.is_none() => pair_page("", ""),
        ("GET", "/") => Response::new("200 OK", "text/html; charset=utf-8", page()),
        // `POST /pair` for the apps: the same pairing, answered in JSON.
        ("POST", "/api/pair") => {
            if !request.same_origin() {
                return Response::error("403 Forbidden", "wrong origin");
            }
            #[derive(Deserialize)]
            struct Asked {
                code: String,
                #[serde(default)]
                name: String,
            }
            let Ok(asked) = serde_json::from_slice::<Asked>(&request.body) else {
                return Response::error("400 Bad Request", "expected code and name");
            };
            match pair(&here.dir, &asked.code, &asked.name) {
                Ok((token, name)) => Response::json(&serde_json::json!({
                    "token": token,
                    "name": name,
                    "machine": protocol::machine_name(),
                    "version": env!("CARGO_PKG_VERSION"),
                }))
                .noted(format!("paired device {name}")),
                // Not a code to give up on: the name is wrong.
                Err(NAMED_AS_MACHINE) => {
                    Response::error("422 Unprocessable Entity", NAMED_AS_MACHINE)
                }
                Err(message) => Response::error("403 Forbidden", message),
            }
        }
        (_, path) if path.starts_with("/api/") && device.is_none() => {
            Response::error("401 Unauthorized", "not paired")
        }
        // For an app paired before there was TLS: where the TLS port is and
        // which certificate it shows, asked over the plain HTTP it was
        // paired with (loopback or inside the VPN, the core checks). The
        // host is left out when it is the one asked.
        ("GET", "/api/tls") => match &here.tls {
            Some((offer, fingerprint)) => Response::json(&serde_json::json!({
                "host": (!offer.same_ip).then(|| offer.app_address.ip().to_string()),
                "port": offer.app_address.port(),
                "fingerprint": fingerprint,
            })),
            None => Response::error("404 Not Found", "no TLS here"),
        },
        ("GET", "/api/state") => {
            if let Some(device) = &device {
                note_seen(&here.dir, &device.name, &request.peer, None);
            }
            Response::json(&(here.state)(device.map(|d| d.name)))
        }
        ("POST", "/api/send") if request.same_origin() => send(&request.body),
        ("POST", "/api/keys") if request.same_origin() => keys(&request.body),
        // An imkr before this answers 404: the app says it is too old.
        ("POST", "/api/scroll") if request.same_origin() => scroll(&request.body),
        ("POST", "/api/read" | "/api/release") if request.same_origin() => match &device {
            Some(device) if request.path == "/api/read" => read(&request.body, &device.name),
            Some(device) => release(&request.body, &device.name),
            None => Response::error("401 Unauthorized", "not paired"),
        },
        ("GET", "/api/conversation") => conversation::part(&request.query),
        ("POST", "/api/questions") if request.same_origin() => questions(&here.dir, &request.body),
        // An imkr before these answers 404: the app says it is too old.
        ("POST", "/api/answers") if request.same_origin() => {
            keeper_answers(&here.dir, &request.body)
        }
        ("POST", "/api/reply") if request.same_origin() => match &device {
            Some(device) => follow_up(here, &request.body, &device.name),
            None => Response::error("401 Unauthorized", "not paired"),
        },
        // An imkr before these answers 404: the app says it is too old.
        ("POST", "/api/later") if request.same_origin() => match &device {
            Some(device) => later(&request.body, &device.name),
            None => Response::error("401 Unauthorized", "not paired"),
        },
        ("POST", "/api/notes") if request.same_origin() => notes(&request.body),
        // An imkr before these answers 404: the app says it is too old.
        ("POST", "/api/dirs") if request.same_origin() => dirs(&request.body),
        ("POST", "/api/start") if request.same_origin() => match &device {
            Some(device) => start(&request.body, &device.name),
            None => Response::error("401 Unauthorized", "not paired"),
        },
        ("POST", "/api/split") if request.same_origin() => split(&request.body),
        ("POST", "/api/close") if request.same_origin() => match &device {
            Some(device) => close(&request.body, &device.name),
            None => Response::error("401 Unauthorized", "not paired"),
        },
        ("POST", "/api/answer") if request.same_origin() => match &device {
            Some(device) => answer(here, &request.body, &device.name),
            None => Response::error("401 Unauthorized", "not paired"),
        },
        ("POST", "/api/push") if request.same_origin() => match &device {
            Some(device) => set_push(&here.dir, device, &request.body),
            None => Response::error("401 Unauthorized", "not paired"),
        },
        // Whether the apps show a microphone: an imkr before this answers 404.
        ("GET", "/api/dictate") => Response::json(&serde_json::json!({
            "on": here.dictation.is_on(),
        })),
        ("POST", "/api/dictate") if request.same_origin() => dictate(
            &here.dictation,
            request,
            &DICTATING,
            crate::transcribe::transcribe,
        ),
        _ => Response::error("404 Not Found", "nothing here"),
    }
}

/// Recordings being turned into text now, from all devices.
static DICTATING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Recordings turned into text at once: the service often shares a GPU,
/// and a third would only wait there.
const MAX_DICTATING: usize = 2;

/// `POST /api/dictate`: a WAV recording from an app, as its text from the
/// speech-to-text service (`transcribe`), `{"text": "…"}`. The recording
/// is neither kept nor logged, nor is its text.
fn dictate(
    setting: &crate::transcribe::Transcribe,
    request: &HttpRequest,
    busy: &'static std::sync::atomic::AtomicUsize,
    transcribe: impl Fn(
        &crate::transcribe::Transcribe,
        &[u8],
    ) -> Result<String, crate::transcribe::Failure>,
) -> Response {
    if !setting.is_on() {
        let off = crate::transcribe::Failure::Off;
        return Response::error(off.status(), &off.to_string());
    }
    let kind = request.header("content-type").unwrap_or_default();
    if !kind.eq_ignore_ascii_case("audio/wav") {
        return Response::error(
            "415 Unsupported Media Type",
            "a recording comes as audio/wav",
        );
    }
    let wav = &request.body;
    if wav.len() < 12 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Response::error("400 Bad Request", "that is no WAV recording");
    }
    if wav.len() > crate::transcribe::MAX_AUDIO {
        return Response::error(
            "413 Content Too Large",
            "the recording is longer than two minutes: dictate it in parts",
        );
    }
    let Some(_slot) = Slot::take(busy, MAX_DICTATING) else {
        return Response::error(
            "503 Service Unavailable",
            "two recordings are being turned into text already: try again in a moment",
        );
    };
    let started = Instant::now();
    match transcribe(setting, wav) {
        Ok(text) => Response::json(&serde_json::json!({ "text": text })).noted(format!(
            "dictated {} kB in {:.1} s",
            wav.len() / 1024,
            started.elapsed().as_secs_f32()
        )),
        Err(failure) => Response::error(failure.status(), &failure.to_string()),
    }
}

/// Whether the app at the other end of `tcp` is still there. It sends
/// nothing after its request: anything to read is its end, or a reset.
fn still_open(tcp: &TcpStream) -> bool {
    if tcp.set_nonblocking(true).is_err() {
        return false;
    }
    let open =
        matches!(tcp.peek(&mut [0u8; 1]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock);
    let _ = tcp.set_nonblocking(false);
    open
}

/// `GET /api/events?on=blocked,failed`: the live connection of a paired
/// device (`live`), until it goes (`open`) or is forgotten.
/// `Last-Event-ID` is the last event it got.
fn events(
    here: &Here,
    request: &HttpRequest,
    out: &mut impl Write,
    open: impl Fn() -> bool,
) -> std::io::Result<()> {
    let Some(device) = request.device(&here.dir) else {
        return Response::error("401 Unauthorized", "not paired").write_to(out);
    };
    let after = match request.header("last-event-id").map(str::parse::<u64>) {
        None => None,
        Some(Ok(id)) => Some(id),
        Some(Err(_)) => {
            return Response::error("400 Bad Request", "Last-Event-ID is not an event's id")
                .write_to(out);
        }
    };
    let on = request.query.get("on").map_or_else(Vec::new, |on| {
        on.split(',')
            .filter(|k| PUSH_KINDS.contains(k))
            .map(str::to_owned)
            .collect()
    });
    let asked = crate::live::Asked {
        device: &device.name,
        on,
        after,
    };
    let paired = || {
        load_devices(&here.dir)
            .iter()
            .any(|d| same_secret(&d.token, &device.token))
    };
    log(&request.peer, &format!("{} listens live", device.name));
    let go_on = || open() && paired();
    let ended = crate::live::serve(out, &here.dir, &devices_path(&here.dir), &asked, go_on);
    log(&request.peer, &format!("{} stopped listening", device.name));
    ended
}

/// The page, for this machine.
fn page() -> String {
    INDEX
        .replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
        .replace("{{MACHINE}}", &html_escape(&protocol::machine_name()))
}

/// What the page shows: the sessions here and on the other machines, for
/// the device `device` looking.
fn state(device: Option<String>) -> serde_json::Value {
    serde_json::json!({
        "machine": protocol::machine_name(),
        "version": env!("CARGO_PKG_VERSION"),
        "device": device,
        "sessions": crate::client::local_sessions(),
        "hosts": other_machines(),
    })
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn pair_page(code: &str, message: &str) -> Response {
    let page = Response::new(
        if message.is_empty() {
            "200 OK"
        } else {
            "403 Forbidden"
        },
        "text/html; charset=utf-8",
        PAIR_PAGE
            .replace("{{CODE}}", &html_escape(code))
            .replace("{{MESSAGE}}", &html_escape(message))
            .replace("{{MACHINE}}", &html_escape(&protocol::machine_name())),
    );
    if message.is_empty() {
        page
    } else {
        page.noted(message)
    }
}

#[derive(Deserialize)]
struct Send {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    session: String,
    pane: PaneId,
    text: String,
    #[serde(default)]
    enter: bool,
    /// Typed in a conversation, where a dialog of the agent is not seen:
    /// not while it waits. An older app does not say.
    #[serde(default)]
    no_dialog: bool,
}

/// Said to `imkr send` on another machine for `Send::no_dialog`. An imkr
/// there that does not know it refuses, and types nothing.
const NO_DIALOG: &str = "--no-dialog";

/// What `imkr` is asked on the other machine of `send`, its text on stdin.
fn send_there<'a>(send: &'a Send, pane: &'a str, from: &'a str) -> Vec<&'a str> {
    // `--append`: typed as on this machine, where the page types
    // keys and does not refuse. An older imkr there
    // takes the two options for text and drops them with `--stdin`.
    let mut args = vec![
        "-s",
        &send.session,
        "send",
        "--stdin",
        "--append",
        "--for-the-user",
        "--from",
        from,
        "--pane",
        pane,
    ];
    if !send.enter {
        args.push("--no-enter");
    }
    if send.no_dialog {
        args.push(NO_DIALOG);
    }
    args
}

/// Types into a pane of a session here, see `Request::Send`.
fn send(body: &[u8]) -> Response {
    let Ok(send) = serde_json::from_slice::<Send>(body) else {
        return Response::error("400 Bad Request", "expected session, pane, text");
    };
    if let Some(host) = &send.host {
        let from = format!("imkr remote at {}", crate::protocol::machine_name());
        let reply = known_machine(host, &send.session).and_then(|()| {
            let pane = send.pane.to_string();
            ssh_output(host, &send_there(&send, &pane, &from), &send.text)
        });
        return match reply {
            Ok(_) => Response::json(&serde_json::json!({})),
            Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
        };
    }
    let reply = session_path(&send.session).and_then(|path| {
        crate::client::request_at(
            &path,
            Request::Send {
                pane: send.pane,
                text: send.text,
                enter: send.enter,
                guard: false,
                clear: false,
                // The user types on the page: theirs to answer.
                no_rights: false,
                no_dialog: send.no_dialog,
                from: Some("imkr remote".to_owned()),
            },
        )
    });
    match reply {
        Ok(value) => Response::json(&value),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct MarkLater {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    session: String,
    set: bool,
}

/// Marks a session "later at the computer" from device `device`, or takes
/// the mark off (`Request::Later`). An imkr on another machine too old for
/// it does not know `imkr later` and says so; that is the answer.
fn later(body: &[u8], device: &str) -> Response {
    let Ok(later) = serde_json::from_slice::<MarkLater>(body) else {
        return Response::error("400 Bad Request", "expected session, set");
    };
    let done = if let Some(host) = &later.host {
        known_machine(host, &later.session).and_then(|()| {
            let mut args = vec!["-s", later.session.as_str(), "later", "--by", device];
            if !later.set {
                args.push("--clear");
            }
            ssh_output(host, &args, "")
                .map(drop)
                .map_err(|e| older_there(host, e))
        })
    } else {
        session_path(&later.session).and_then(|path| {
            let by = Some(device.to_owned());
            crate::client::request_at(&path, Request::Later { set: later.set, by }).map(drop)
        })
    };
    match done {
        Ok(()) => Response::json(&serde_json::json!({})).noted(format!(
            "{device} {} {}",
            if later.set { "marked" } else { "unmarked" },
            later.session
        )),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// `e` from `host`, or that its imkr is too old for the command: one from
/// before does not know `later` or `notepad` and answers with its whole help.
fn older_there(host: &str, e: anyhow::Error) -> anyhow::Error {
    if format!("{e:#}").contains("unknown arguments") {
        anyhow::anyhow!("the imkr on {host} is too old for this: update it there")
    } else {
        e
    }
}

#[derive(Deserialize)]
struct EditNotes {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    session: String,
    pane: PaneId,
    /// Without it the notes are only read.
    #[serde(default)]
    edit: Option<protocol::NoteEdit>,
}

/// A pane's notepad after an edit (`Request::Notepad`): `{"notes": […]}`.
/// On another machine through `imkr notepad`, the text on stdin; an imkr
/// there too old for it does not know the command and says so.
fn notes(body: &[u8]) -> Response {
    let Ok(asked) = serde_json::from_slice::<EditNotes>(body) else {
        return Response::error("400 Bad Request", "expected session, pane");
    };
    let reply = if let Some(host) = &asked.host {
        known_machine(host, &asked.session).and_then(|()| {
            use protocol::NoteEdit;
            let pane = asked.pane.to_string();
            let mut args = vec!["-s", &asked.session, "notepad", "--json", "--pane", &pane];
            let index;
            let text = match &asked.edit {
                None => "",
                Some(NoteEdit::Add { text }) => {
                    args.push("add");
                    text
                }
                Some(NoteEdit::Send { index: i, text }) => {
                    index = i.to_string();
                    args.extend(["send", &index]);
                    text
                }
                Some(NoteEdit::Remove { index: i, text }) => {
                    index = i.to_string();
                    args.extend(["rm", &index]);
                    text
                }
            };
            let out = ssh_output(host, &args, text).map_err(|e| older_there(host, e))?;
            Ok(serde_json::from_str::<serde_json::Value>(&out)?)
        })
    } else {
        session_path(&asked.session).and_then(|path| {
            crate::client::request_at(
                &path,
                Request::Notepad {
                    pane: Some(asked.pane),
                    edit: asked.edit,
                },
            )
        })
    };
    match reply {
        Ok(value) => Response::json(&serde_json::json!({ "notes": value["notes"] })),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// Why `dir`, a folder the phone names, is refused: it must be a full
/// path or one under `~`, and plain — no character a shell would read as
/// more than a name. It only ever goes on as one word, never into a shell
/// command, and that is not left to the way it is quoted.
fn plain_dir(dir: &str) -> Result<(), String> {
    if !(dir.starts_with('/') || dir == "~" || dir.starts_with("~/")) {
        return Err(format!("{dir:?} is no full path: start it with / or ~/"));
    }
    // `~` only at the start, where it means the home.
    if let Some(c) = dir
        .chars()
        .skip(1)
        .find(|c| c.is_control() || "$`;|&<>(){}[]*?!\\\"'#~".contains(*c))
    {
        return Err(format!(
            "{dir:?} has {c:?} in it: a folder is a plain path here"
        ));
    }
    Ok(())
}

/// How long `imkr remote` waits for `imkr` on another machine through ssh:
/// a phone's request must not hold its connection on a machine that hangs.
const SSH_WITHIN: Duration = Duration::from_secs(60);
/// `imkr start` there waits for its agent to be ready, up to two minutes.
const SSH_START_WITHIN: Duration = Duration::from_secs(180);

/// `imkr args…` on `host` through ssh, within `SSH_WITHIN`.
fn ssh_output(host: &str, args: &[&str], input: &str) -> Result<String> {
    crate::client::remote_output_within(host, args, input, SSH_WITHIN)
}

/// Whether `host` is one of the machines this one reaches.
fn known_host(host: &str) -> Result<()> {
    if other_machines().iter().any(|m| m.host == host) {
        Ok(())
    } else {
        bail!("{host} is not one of the machines here")
    }
}

/// Sessions started from here on other machines: known before the next
/// look around lists them, so the phone can open the pane it lands in at
/// once.
static STARTED_THERE: Started = Started::new();

/// How long a session started on another machine counts as there without
/// the look around listing it: a few rounds of `HOSTS_EVERY`.
const STARTED_KEPT: Duration = Duration::from_secs(60);

/// Sessions started on other machines, as (host, session, when): each kept
/// `STARTED_KEPT`, so the list does not grow with every start.
struct Started(std::sync::Mutex<Vec<(String, String, Instant)>>);

impl Started {
    const fn new() -> Self {
        Self(std::sync::Mutex::new(Vec::new()))
    }

    fn add(&self, host: &str, session: &str, at: Instant) {
        let mut started = self.0.lock_ok();
        started.retain(|(_, _, when)| at.saturating_duration_since(*when) < STARTED_KEPT);
        started.push((host.to_owned(), session.to_owned(), at));
    }

    /// Whether `session` was started on `host` less than `STARTED_KEPT`
    /// before `now`.
    fn has(&self, host: &str, session: &str, now: Instant) -> bool {
        let mut started = self.0.lock_ok();
        started.retain(|(_, _, when)| now.saturating_duration_since(*when) < STARTED_KEPT);
        started.iter().any(|(h, s, _)| h == host && s == session)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.0.lock_ok().len()
    }
}

#[derive(Deserialize)]
struct ListDirs {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    dir: String,
}

/// The folders in a folder, for the phone choosing where a session
/// starts: `{"dirs": [name, …]}`, sorted, hidden ones left out. Through
/// `imkr dirs` on another machine.
fn dirs(body: &[u8]) -> Response {
    let Ok(asked) = serde_json::from_slice::<ListDirs>(body) else {
        return Response::error("400 Bad Request", "expected dir");
    };
    if let Err(why) = plain_dir(&asked.dir) {
        return Response::error("400 Bad Request", &why);
    }
    let names = if let Some(host) = &asked.host {
        known_host(host).and_then(|()| {
            let out =
                ssh_output(host, &["dirs", &asked.dir], "").map_err(|e| older_there(host, e))?;
            serde_json::from_str::<Vec<String>>(out.trim())
                .with_context(|| format!("{host} answered {:?}", out.trim()))
        })
    } else {
        Ok(crate::template::subdirs(&asked.dir).unwrap_or_default())
    };
    match names {
        Ok(names) => {
            let shown: Vec<String> = names.into_iter().filter(|n| !n.starts_with('.')).collect();
            Response::json(&serde_json::json!({ "dirs": shown }))
        }
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct StartSession {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    /// Without one, the folder's name, made free.
    #[serde(default)]
    name: Option<String>,
    dir: String,
    /// A shell instead of the default agent.
    #[serde(default)]
    shell: bool,
    /// Typed into the agent once it is ready.
    #[serde(default)]
    message: Option<String>,
}

/// A new session from device `device` (`imkr start`): `{"session",
/// "pane", "asking", "sent"}`, answered once its agent is ready or asks
/// something. Folder and name are checked here, before anything starts or
/// goes to ssh; the message goes there on stdin.
fn start(body: &[u8], device: &str) -> Response {
    let Ok(asked) = serde_json::from_slice::<StartSession>(body) else {
        return Response::error("400 Bad Request", "expected dir");
    };
    if let Err(why) = plain_dir(&asked.dir) {
        return Response::error("400 Bad Request", &why);
    }
    if let Some(name) = asked.name.as_deref()
        && !protocol::valid_session_name(name)
    {
        return Response::error(
            "400 Bad Request",
            &format!("{name:?} is no session name: letters, digits, - and _"),
        );
    }
    let message = asked.message.filter(|m| !m.trim().is_empty());
    if asked.shell && message.is_some() {
        return Response::error(
            "400 Bad Request",
            "a message goes to an agent: a shell gets none",
        );
    }
    let started = if let Some(host) = &asked.host {
        known_host(host).and_then(|()| {
            let mut args = vec!["start"];
            if let Some(name) = &asked.name {
                args.push(name);
            }
            args.extend(["--dir", &asked.dir, "--json"]);
            if asked.shell {
                args.push("--shell");
            }
            if message.is_some() {
                args.extend(["--message", "-"]);
            }
            let out = crate::client::remote_output_within(
                host,
                &args,
                message.as_deref().unwrap_or(""),
                SSH_START_WITHIN,
            )
            .map_err(|e| older_there(host, e))?;
            let value: serde_json::Value = serde_json::from_str(out.trim())
                .with_context(|| format!("{host} answered {:?}", out.trim()))?;
            if let Some(session) = value["session"].as_str() {
                STARTED_THERE.add(host, session, Instant::now());
            }
            ask_again(host);
            Ok(value)
        })
    } else {
        crate::cli::start_here(&crate::cli::Start {
            name: asked.name,
            dir: asked.dir,
            shell: asked.shell,
            message,
            from: format!("imkr remote ({device})"),
        })
        .and_then(|started| Ok(serde_json::to_value(started)?))
    };
    match started {
        Ok(value) => {
            let session = value["session"].as_str().unwrap_or("?").to_owned();
            Response::json(&value).noted(format!("{device} started session {session}"))
        }
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct SplitPane {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    session: String,
    pane: PaneId,
    how: protocol::SplitHow,
}

/// A shell in a new pane beside or below a pane, or in a new window
/// (`Request::Split`): `{"pane", "workspace"}`. On another machine through
/// `imkr split`.
fn split(body: &[u8]) -> Response {
    let Ok(asked) = serde_json::from_slice::<SplitPane>(body) else {
        return Response::error("400 Bad Request", "expected session, pane, how");
    };
    let reply = if let Some(host) = &asked.host {
        known_machine(host, &asked.session).and_then(|()| {
            let pane = asked.pane.to_string();
            let mut args = vec!["-s", &asked.session, "split", "--pane", &pane];
            match asked.how {
                protocol::SplitHow::Beside => {}
                protocol::SplitHow::Below => args.push("--below"),
                protocol::SplitHow::Window => args.push("--window"),
            }
            let out = ssh_output(host, &args, "").map_err(|e| older_there(host, e))?;
            ask_again(host);
            serde_json::from_str::<serde_json::Value>(out.trim())
                .with_context(|| format!("{host} answered {:?}", out.trim()))
        })
    } else {
        session_path(&asked.session)
            .and_then(|path| crate::cli::split_at(&path, asked.pane, asked.how))
    };
    match reply {
        Ok(value) => Response::json(&serde_json::json!({
            "pane": value["pane"],
            "workspace": value["workspace"],
        })),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// What `/api/close` closes, named: a body that names nothing closes
/// nothing, rather than the whole session.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
enum CloseWhat {
    Pane,
    Window,
    Session,
}

#[derive(Deserialize)]
struct CloseAsked {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    session: String,
    close: CloseWhat,
    #[serde(default)]
    pane: Option<PaneId>,
    #[serde(default)]
    window: Option<u8>,
}

/// Closes a pane, a window or a whole session from device `device`,
/// ending what runs there: the app asked first. A pane or window is never
/// the session's last (that is closing the session); a session goes as
/// `imkr kill-server` ends it.
fn close(body: &[u8], device: &str) -> Response {
    let Ok(asked) = serde_json::from_slice::<CloseAsked>(body) else {
        return Response::error("400 Bad Request", "expected session and close");
    };
    let what = match (asked.close, asked.pane, asked.window) {
        (CloseWhat::Pane, Some(pane), None) => Some(crate::cli::Closing::Pane(pane)),
        (CloseWhat::Window, None, Some(window)) => Some(crate::cli::Closing::Window(window)),
        (CloseWhat::Session, None, None) => None,
        _ => {
            return Response::error(
                "400 Bad Request",
                "a pane with its pane, a window with its window, a session with neither",
            );
        }
    };
    let done = if let Some(host) = &asked.host {
        known_machine(host, &asked.session).and_then(|()| {
            let number;
            let mut args = vec!["-s", asked.session.as_str()];
            match what {
                Some(crate::cli::Closing::Pane(pane)) => {
                    number = pane.to_string();
                    args.extend(["close", "--pane", &number]);
                }
                Some(crate::cli::Closing::Window(window)) => {
                    number = window.to_string();
                    args.extend(["close", "--window", &number]);
                }
                None => args.push("kill-server"),
            }
            ssh_output(host, &args, "").map_err(|e| older_there(host, e))?;
            ask_again(host);
            Ok(())
        })
    } else {
        session_path(&asked.session).and_then(|path| match what {
            Some(what) => crate::cli::close_at(&path, what).map(drop),
            None => crate::client::kill_server_at(&path),
        })
    };
    match done {
        Ok(()) => Response::json(&serde_json::json!({})).noted(format!(
            "{device} closed {} of {}",
            match what {
                Some(crate::cli::Closing::Pane(pane)) => format!("pane {pane}"),
                Some(crate::cli::Closing::Window(window)) => format!("window {window}"),
                None => "all".to_owned(),
            },
            asked.session
        )),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct TypeKeys {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    session: String,
    pane: PaneId,
    keys: Vec<String>,
    /// As in `Send`.
    #[serde(default)]
    no_dialog: bool,
}

/// What `imkr` is asked on the other machine of `keys`, called `names`.
fn keys_there<'a>(
    keys: &'a TypeKeys,
    pane: &'a str,
    names: &'a str,
    from: &'a str,
) -> Vec<&'a str> {
    let mut args = vec![
        "-s",
        &keys.session,
        "send",
        "--for-the-user",
        "--from",
        from,
        "--pane",
        pane,
        "--key",
        names,
    ];
    if keys.no_dialog {
        args.push(NO_DIALOG);
    }
    args
}

/// Types named keys into a pane (`Request::Keys`), as the user: the app's
/// key bar. Every name is checked here, before anything goes to ssh.
fn keys(body: &[u8]) -> Response {
    let Ok(keys) = serde_json::from_slice::<TypeKeys>(body) else {
        return Response::error("400 Bad Request", "expected session, pane, keys");
    };
    if keys.keys.is_empty() {
        return Response::error("400 Bad Request", "no key given");
    }
    if let Some(unknown) = keys
        .keys
        .iter()
        .find(|k| crate::keys::named_for(k, false, true).is_none())
    {
        return Response::error(
            "400 Bad Request",
            &format!("{unknown:?} is no key imkr types"),
        );
    }
    if let Some(host) = &keys.host {
        let reply = known_machine(host, &keys.session).and_then(|()| {
            let pane = keys.pane.to_string();
            let names = keys.keys.join(",");
            let from = format!("imkr remote at {}", crate::protocol::machine_name());
            ssh_output(host, &keys_there(&keys, &pane, &names, &from), "")
        });
        return match reply {
            Ok(_) => Response::json(&serde_json::json!({})),
            Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
        };
    }
    let reply = session_path(&keys.session).and_then(|path| {
        crate::client::request_at(
            &path,
            Request::Keys {
                pane: keys.pane,
                keys: keys.keys,
                from: Some("imkr remote".to_owned()),
                for_the_user: true,
                no_dialog: keys.no_dialog,
            },
        )
    });
    match reply {
        Ok(value) => Response::json(&value),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
struct ScrollPane {
    /// Another machine, by the name ssh reaches it by.
    #[serde(default)]
    host: Option<String>,
    session: String,
    pane: PaneId,
    /// Wheel notches, positive up to older lines.
    lines: i32,
}

/// Turns the wheel over a pane for its program (`Request::Scroll`): the
/// app's swipe past the text it holds, for a full screen agent. Answers
/// `{"scrolled": bool}`, false when the program does not take the mouse.
fn scroll(body: &[u8]) -> Response {
    let Ok(asked) = serde_json::from_slice::<ScrollPane>(body) else {
        return Response::error("400 Bad Request", "expected session, pane, lines");
    };
    let reply = if let Some(host) = &asked.host {
        known_machine(host, &asked.session).and_then(|()| {
            let pane = asked.pane.to_string();
            let lines = asked.lines.to_string();
            let args = ["-s", &asked.session, "scroll", "--pane", &pane, &lines];
            let out = ssh_output(host, &args, "").map_err(|e| older_there(host, e))?;
            serde_json::from_str::<serde_json::Value>(out.trim())
                .with_context(|| format!("{host} answered {:?}", out.trim()))
        })
    } else {
        session_path(&asked.session).and_then(|path| {
            crate::client::request_at(
                &path,
                Request::Scroll {
                    pane: asked.pane,
                    lines: asked.lines,
                },
            )
        })
    };
    match reply {
        Ok(value) => Response::json(&serde_json::json!({ "scrolled": value["scrolled"] == true })),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// How many lines `/api/read` gives at most, history included.
const READ_LINES: usize = 2000;

#[derive(Deserialize)]
struct ReadPane {
    #[serde(default)]
    host: Option<String>,
    session: String,
    pane: PaneId,
    /// The last lines, history included; the screen alone without.
    #[serde(default)]
    lines: Option<usize>,
    /// The device's own size for the pane, renewed with every read: the
    /// pane takes it for `app::FIT_LEASE` (`Request::Fit`).
    #[serde(default)]
    fit: Option<FitSize>,
    /// Also how each line looks: `styles`, see `crate::styled`.
    #[serde(default)]
    styled: bool,
    /// The rows as the terminal shows them and where its cursor is
    /// (`cursor`), see `crate::styled::read`.
    #[serde(default)]
    as_shown: bool,
    /// `/api/watch`: each line with its links (`crate::styled::Line`), for
    /// an app that understands them.
    #[serde(skip)]
    links: bool,
}

#[derive(Deserialize)]
struct FitSize {
    cols: u16,
    rows: u16,
}

/// The text of a pane (`Request::Read`), for the app's pane view:
/// `{"text": …}`, with `styled` and `"styles": [[run, …], …]` one list per
/// line (`crate::styled::Run`), left out where the pane's imkr is too old
/// to tell. With `as_shown` the rows as the terminal shows them,
/// `"cursor": [line, chars]` or `null`, and `"screen"`, the line the
/// terminal's screen begins at; each left out where it is too old. With
/// `fit` the pane takes the size of `device`'s screen first, see `fit`.
fn read(body: &[u8], device: &str) -> Response {
    let Ok(read) = serde_json::from_slice::<ReadPane>(body) else {
        return Response::error("400 Bad Request", "expected session, pane");
    };
    match read_pane(&read, device, true) {
        Ok(value) => Response::json(&value),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// Reads a pane as `/api/read` answers; with `fitting` it takes `read.fit`
/// for `device` first, else it is read as it is.
fn read_pane(read: &ReadPane, device: &str, fitting: bool) -> Result<serde_json::Value> {
    let lines = read.lines.map(|n| n.min(READ_LINES));
    let size = read
        .fit
        .as_ref()
        .filter(|_| fitting)
        .map(|fit| (fit.rows, fit.cols));
    if let Some(host) = &read.host {
        return known_machine(host, &read.session).and_then(|()| {
            let pane = read.pane.to_string();
            let lines = lines.map(|n| n.to_string());
            let fit = size.map(|(rows, cols)| format!("{cols}x{rows}"));
            let mut args = vec!["-s", read.session.as_str(), "read", "--pane", &pane];
            if let Some(lines) = &lines {
                args.extend(["--lines", lines]);
            }
            // An older imkr there reads on without these.
            if let Some(fit) = &fit {
                args.extend(["--fit", fit, "--holder", device]);
            }
            if read.styled {
                args.push("--styled");
            }
            // An older imkr there joins the rows and says no cursor.
            if read.as_shown {
                args.push("--as-shown");
            }
            let text = ssh_output(host, &args, "")?;
            Ok(styled_or_text(read.styled, &text))
        });
    }
    let value = session_path(&read.session).and_then(|path| {
        if size.is_some() {
            fit(&path, read.pane, device, size);
        }
        crate::client::request_at(
            &path,
            Request::Read {
                pane: read.pane,
                lines,
                styled: read.styled,
                as_shown: read.as_shown,
            },
        )
    })?;
    let mut answer = if read.styled && !value["styles"].is_null() {
        let mut styled = serde_json::json!({ "text": value["text"], "styles": value["styles"] });
        if let Some(links) = value.get("links") {
            styled["links"] = links.clone();
        }
        styled
    } else {
        serde_json::json!({ "text": value["text"] })
    };
    // Only where the session's imkr said: an older one has no screen, one
    // older still no cursor either.
    if read.as_shown {
        for key in ["cursor", "screen"] {
            if let Some(said) = value.get(key) {
                answer[key] = said.clone();
            }
        }
    }
    Ok(answer)
}

/// How often `/api/watch` looks at a pane here, and at one on another
/// machine, through ssh: at most 10 screens a second, or one.
const WATCH_EVERY: Duration = Duration::from_millis(100);
const WATCH_THERE_EVERY: Duration = Duration::from_secs(1);
/// The lines `/api/watch` sends without `lines`: read ten times a second,
/// more than a screen, less than the history.
const WATCH_LINES: usize = 200;
/// How often a watched pane's size is renewed for the device: well within
/// `app::FIT_LEASE`.
const FIT_EVERY: Duration = Duration::from_secs(3);
/// A comment line this often while nothing changes: proxies keep the
/// connection, and the device sees it is alive.
const WATCH_HEARTBEAT: Duration = Duration::from_secs(15);

/// `GET /api/watch?session=S&pane=N[&host=H][&lines=N][&cols=C&rows=R][&as_shown=1][&links=1]`:
/// a pane live, as Server-Sent Events, while the device keeps it open
/// (`open`) and stays paired. The first `screen` event has every line as
/// `/api/read` with `styled` would give them, each later one only what
/// changed (`crate::styled::Patch`); nothing is sent while nothing
/// changes. A pane that cannot be read is a `problem` event, once. With
/// `cols` and `rows` the pane keeps the device's size while it is watched.
/// With `as_shown` the lines are the rows as the terminal shows them, and
/// each event says where the cursor is (`Patch::cursor`) and where the
/// screen begins (`Patch::screen`), also when only that changed. With
/// `links` a line with links has them as its third field
/// (`crate::styled::Line`).
fn watch(
    here: &Here,
    request: &HttpRequest,
    out: &mut impl Write,
    open: impl Fn() -> bool,
) -> std::io::Result<()> {
    let Some(device) = request.device(&here.dir) else {
        return Response::error("401 Unauthorized", "not paired").write_to(out);
    };
    let query = &request.query;
    fn number<T: std::str::FromStr>(query: &HashMap<String, String>, name: &str) -> Option<T> {
        query.get(name).and_then(|n| n.parse().ok())
    }
    let (Some(session), Some(pane)) = (query.get("session"), number(query, "pane")) else {
        return Response::error("400 Bad Request", "expected session, pane").write_to(out);
    };
    let read = ReadPane {
        host: query.get("host").filter(|h| !h.is_empty()).cloned(),
        session: session.clone(),
        pane,
        lines: Some(number(query, "lines").map_or(WATCH_LINES, |n: usize| n.min(READ_LINES))),
        fit: number(query, "cols")
            .zip(number(query, "rows"))
            .map(|(cols, rows)| FitSize { cols, rows }),
        styled: true,
        as_shown: query.get("as_shown").is_some_and(|v| v == "1"),
        links: query.get("links").is_some_and(|v| v == "1"),
    };
    let every = if read.host.is_some() {
        WATCH_THERE_EVERY
    } else {
        WATCH_EVERY
    };
    out.write_all(EVENT_STREAM)?;
    out.flush()?;
    let paired = || {
        load_devices(&here.dir)
            .iter()
            .any(|d| same_secret(&d.token, &device.token))
    };
    log(
        &request.peer,
        &format!("{} watches {session} pane {pane}", device.name),
    );
    let mut shown: Option<(
        Vec<crate::styled::Line>,
        Option<crate::styled::Cursor>,
        Option<usize>,
    )> = None;
    let mut problem: Option<String> = None;
    let (mut fitted, mut checked, mut beat) = (None::<Instant>, Instant::now(), Instant::now());
    loop {
        let began = Instant::now();
        if !open() {
            break;
        }
        if checked.elapsed() >= Duration::from_secs(1) {
            if !paired() {
                break;
            }
            checked = began;
        }
        let fitting = fitted.is_none_or(|at| at.elapsed() >= FIT_EVERY);
        if fitting {
            fitted = Some(began);
        }
        match read_pane(&read, &device.name, fitting) {
            Ok(value) => {
                problem = None;
                let cursor = serde_json::from_value(value["cursor"].clone()).unwrap_or_default();
                let screen = serde_json::from_value(value["screen"].clone()).unwrap_or_default();
                let links = if read.links {
                    serde_json::from_value(value["links"].clone()).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let lines = crate::styled::Styled {
                    text: value["text"].as_str().unwrap_or_default().to_owned(),
                    styles: serde_json::from_value(value["styles"].clone()).unwrap_or_default(),
                    links,
                    cursor,
                    screen,
                }
                .into_lines();
                let now = (lines, cursor, screen);
                if shown.as_ref() != Some(&now) {
                    let before = shown.as_ref().map_or(&[][..], |(lines, ..)| lines);
                    let patch = crate::styled::Patch {
                        cursor,
                        screen,
                        ..crate::styled::patch(before, &now.0)
                    };
                    let data = serde_json::to_string(&patch).map_err(std::io::Error::other)?;
                    write!(out, "event: screen\ndata: {data}\n\n")?;
                    shown = Some(now);
                    beat = began;
                }
            }
            Err(e) => {
                let said = format!("{e:#}");
                if problem.as_ref() != Some(&said) {
                    let data = serde_json::json!({ "error": said });
                    write!(out, "event: problem\ndata: {data}\n\n")?;
                    problem = Some(said);
                    beat = began;
                }
            }
        }
        if beat.elapsed() >= WATCH_HEARTBEAT {
            out.write_all(b":\n\n")?;
            beat = Instant::now();
        }
        out.flush()?;
        std::thread::sleep(every.saturating_sub(began.elapsed()));
    }
    log(&request.peer, &format!("{} stopped watching", device.name));
    Ok(())
}

/// How often `/api/state/live` looks whether the state changed: a change
/// shows on the phone within this, where it asked every five seconds before.
const STATE_EVERY: Duration = Duration::from_secs(2);

/// The state every open `/api/state/live` sends from: built once per
/// `STATE_EVERY` however many devices watch it.
static LIVE_STATE: LiveState = LiveState::new(STATE_EVERY);

/// One state for every live stream: the first stream that wants a newer one
/// than it has builds it, at most once per `every`; the others wait for it.
struct LiveState {
    every: Duration,
    built: std::sync::Mutex<Built>,
    ready: std::sync::Condvar,
}

/// The latest state built, its number (0: none yet) and when.
struct Built {
    number: u64,
    at: Option<Instant>,
    building: bool,
    state: serde_json::Value,
}

impl LiveState {
    const fn new(every: Duration) -> Self {
        Self {
            every,
            built: std::sync::Mutex::new(Built {
                number: 0,
                at: None,
                building: false,
                state: serde_json::Value::Null,
            }),
            ready: std::sync::Condvar::new(),
        }
    }

    /// A state newer than number `seen`, with its number: the one built
    /// within `every`, or else the next, built with `build` once `every` has
    /// passed since the last.
    fn after(
        &self,
        seen: u64,
        build: impl FnOnce() -> serde_json::Value,
    ) -> (u64, serde_json::Value) {
        let mut built = self.built.lock_ok();
        loop {
            // Older than `every`: built for streams that have ended since.
            let fresh = built.at.is_some_and(|at| at.elapsed() < self.every);
            if built.number > seen && fresh {
                return (built.number, built.state.clone());
            }
            if built.building {
                built = self
                    .ready
                    .wait(built)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                continue;
            }
            let wait = built
                .at
                .map_or(Duration::ZERO, |at| self.every.saturating_sub(at.elapsed()));
            if !wait.is_zero() {
                built = self
                    .ready
                    .wait_timeout(built, wait)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
                continue;
            }
            built.building = true;
            drop(built);
            // Ends the build even when `build` panics: the others would wait forever.
            let _building = Building(self);
            let state = build();
            let mut finished = self.built.lock_ok();
            finished.number += 1;
            finished.at = Some(Instant::now());
            finished.building = false;
            finished.state = state;
            self.ready.notify_all();
            return (finished.number, finished.state.clone());
        }
    }
}

/// Ends a build that did not finish, so another stream builds.
struct Building<'a>(&'a LiveState);

impl Drop for Building<'_> {
    fn drop(&mut self) {
        self.0.built.lock_ok().building = false;
        self.0.ready.notify_all();
    }
}

/// `GET /api/state/live`: the state as `/api/state` gives it, as Server-Sent
/// Events, while the device keeps it open (`open`) and stays paired; of each
/// session and pane only what the apps read (`lean`). The first `state`
/// event is all of it; a `change` event follows only when something besides
/// the panes' ages changed (`state_change`): the ages (`since`) count on by
/// themselves on the device. A comment every `live::HEARTBEAT` while nothing
/// changes, as on `/api/events`.
fn state_live(
    here: &Here,
    request: &HttpRequest,
    out: &mut impl Write,
    open: impl Fn() -> bool,
    shared: &LiveState,
) -> std::io::Result<()> {
    let Some(device) = request.device(&here.dir) else {
        return Response::error("401 Unauthorized", "not paired").write_to(out);
    };
    note_seen(&here.dir, &device.name, &request.peer, None);
    out.write_all(EVENT_STREAM)?;
    let paired = || {
        load_devices(&here.dir)
            .iter()
            .any(|d| same_secret(&d.token, &device.token))
    };
    let build = || lean(&(here.state)(None));
    let (mut number, mut sent) = shared.after(0, build);
    sent["device"] = device.name.clone().into();
    write!(out, "event: state\ndata: {sent}\n\n")?;
    out.flush()?;
    log(&request.peer, &format!("{} watches the state", device.name));
    let (mut sent_at, mut beat) = (Instant::now(), Instant::now());
    while open() && paired() {
        let (newer, mut now) = shared.after(number, build);
        number = newer;
        now["device"] = device.name.clone().into();
        if let Some(change) = state_change(&sent, &now, sent_at.elapsed().as_secs()) {
            write!(out, "event: change\ndata: {change}\n\n")?;
            (sent, sent_at, beat) = (now, Instant::now(), Instant::now());
        } else if beat.elapsed() >= crate::live::HEARTBEAT {
            out.write_all(b":\n\n")?;
            beat = Instant::now();
        }
        out.flush()?;
    }
    log(
        &request.peer,
        &format!("{} stopped watching the state", device.name),
    );
    Ok(())
}

/// Of `state` (as `state` gives it) what the apps read: the machine, its
/// version and the device; of each session (here and on the machines
/// reached) its name, panes, marks and its panes, of each pane where it
/// sits and what runs there. Not what the page shows besides, which
/// changes all the time while agents work (their last lines, the tokens
/// they used). An older imkr on another machine sends only the agents'
/// panes: those then.
fn lean(state: &serde_json::Value) -> serde_json::Value {
    use serde_json::{Map, Value};
    const SESSION: [&str; 7] = [
        "name",
        "panes",
        "dormant",
        "by",
        "keeper",
        "later",
        "questions",
    ];
    const PANE: [&str; 10] = [
        "pane",
        "program",
        "workspace",
        "dir",
        "state",
        "background",
        "since",
        "title",
        "rect",
        "notes",
    ];
    fn only(value: &Value, keys: &[&str]) -> Map<String, Value> {
        keys.iter()
            .filter_map(|k| Some(((*k).to_owned(), value.get(*k)?.clone())))
            .collect()
    }
    fn session(value: &Value) -> Value {
        let mut kept = only(value, &SESSION);
        let all = value["all_panes"].as_array().filter(|all| !all.is_empty());
        let (key, panes) = match all {
            Some(all) => ("all_panes", all),
            None => match value["agent_panes"].as_array() {
                Some(agents) => ("agent_panes", agents),
                None => return Value::Object(kept),
            },
        };
        let panes = panes
            .iter()
            .map(|p| Value::Object(only(p, &PANE)))
            .collect();
        kept.insert(key.to_owned(), Value::Array(panes));
        Value::Object(kept)
    }
    fn sessions(value: &Value) -> Value {
        value
            .as_array()
            .map_or_else(Vec::new, |all| all.iter().map(session).collect())
            .into()
    }
    let hosts: Vec<Value> = state["hosts"].as_array().map_or_else(Vec::new, |hosts| {
        hosts
            .iter()
            .map(|h| {
                let mut host = only(h, &["host", "problem"]);
                host.insert("sessions".into(), sessions(&h["sessions"]));
                Value::Object(host)
            })
            .collect()
    });
    let mut lean = only(state, &["machine", "version", "device"]);
    lean.insert("sessions".into(), sessions(&state["sessions"]));
    lean.insert("hosts".into(), hosts.into());
    Value::Object(lean)
}

/// How far a pane's age may lag behind the time since it was sent before it
/// counts as begun anew: whole seconds, rounded on both ends.
const AGE_SLACK: u64 = 2;

/// What to send for `now` when the device has `sent`, `aged` seconds ago:
/// `None` when they differ only in the panes' ages counting on. Otherwise
/// `now`, but with every session the device already has as it is now given
/// by its name alone, in its place in the list.
fn state_change(
    sent: &serde_json::Value,
    now: &serde_json::Value,
    aged: u64,
) -> Option<serde_json::Value> {
    if same_but_older(sent, now, aged) {
        return None;
    }
    let mut change = now.clone();
    shorten(&sent["sessions"], &mut change["sessions"], aged);
    if let Some(hosts) = change["hosts"].as_array_mut() {
        for host in hosts {
            if let Some(before) = sent["hosts"]
                .as_array()
                .and_then(|all| all.iter().find(|h| h["host"] == host["host"]))
            {
                shorten(&before["sessions"], &mut host["sessions"], aged);
            }
        }
    }
    Some(change)
}

/// Replaces each session of `now` that `sent` has, unchanged and alone
/// with its name, by that name.
fn shorten(sent: &serde_json::Value, now: &mut serde_json::Value, aged: u64) {
    let (Some(sent), Some(now)) = (sent.as_array(), now.as_array_mut()) else {
        return;
    };
    let named = |list: &[serde_json::Value], name: &serde_json::Value| {
        list.iter().filter(|s| s["name"] == *name).count()
    };
    let names: Vec<serde_json::Value> = now.iter().map(|s| s["name"].clone()).collect();
    for session in now.iter_mut() {
        let name = session["name"].clone();
        if !name.is_string()
            || named(sent, &name) != 1
            || names.iter().filter(|n| **n == name).count() != 1
        {
            continue;
        }
        if sent
            .iter()
            .find(|s| s["name"] == name)
            .is_some_and(|before| same_but_older(before, session, aged))
        {
            *session = name;
        }
    }
}

/// Whether `now` is `sent` with nothing changed but its ages (`since`)
/// counting on: by `aged` seconds, give or take `AGE_SLACK`, or not at all
/// (a pane without an agent). An age that lags further began anew.
fn same_but_older(sent: &serde_json::Value, now: &serde_json::Value, aged: u64) -> bool {
    use serde_json::Value;
    match (sent, now) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, old)| {
                    b.get(key)
                        .is_some_and(|new| match (key.as_str(), old, new) {
                            ("since", Value::Number(old), Value::Number(new)) => {
                                match (old.as_u64(), new.as_u64()) {
                                    // A pane without an agent stays at 0.
                                    (Some(old), Some(new)) => {
                                        new == old || new + AGE_SLACK >= old + aged
                                    }
                                    _ => old == new,
                                }
                            }
                            _ => same_but_older(old, new, aged),
                        })
                })
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(old, new)| same_but_older(old, new, aged))
        }
        _ => sent == now,
    }
}

/// What `imkr read [--styled]` printed on another machine, as `/api/read`
/// answers: `{"text", "styles"}` as it printed them, or its text. An imkr
/// there older than `--styled` ignores it and prints the text, which may
/// itself look like JSON: only an object with both counts.
fn styled_or_text(styled: bool, printed: &str) -> serde_json::Value {
    if styled
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(printed)
        && value["text"].is_string()
        && value.get("styles").is_some()
    {
        return value;
    }
    // `imkr read` ends the text with a line break of its own.
    serde_json::json!({ "text": printed.strip_suffix('\n').unwrap_or(printed) })
}

/// Gives pane `pane` of the session at `socket` the size of `device`'s
/// screen, or with `None` its own size back (`Request::Fit`). Never in the
/// way of reading: a session started by an older imkr does not know it,
/// and its pane is read at its own size.
fn fit(socket: &Path, pane: PaneId, device: &str, size: Option<(u16, u16)>) {
    let asked = Request::Fit {
        pane,
        holder: device.to_owned(),
        size,
    };
    if let Err(e) = crate::client::request_at(socket, asked) {
        eprintln!("imkr remote: pane {pane} keeps its size: {e:#}");
    }
}

#[derive(Deserialize)]
struct ReleasePane {
    #[serde(default)]
    host: Option<String>,
    session: String,
    pane: PaneId,
}

/// `device` stops showing a pane at its size (`/api/read` with `fit`):
/// it gets its own size back right away, not only when the lease ends.
fn release(body: &[u8], device: &str) -> Response {
    let Ok(release) = serde_json::from_slice::<ReleasePane>(body) else {
        return Response::error("400 Bad Request", "expected session, pane");
    };
    let pane = release.pane.to_string();
    let reply = match &release.host {
        Some(host) => known_machine(host, &release.session).and_then(|()| {
            let args = [
                "-s",
                &release.session,
                "read",
                "--pane",
                &pane,
                "--fit",
                "off",
                "--holder",
                device,
            ];
            ssh_output(host, &args, "").map(drop)
        }),
        None => session_path(&release.session).map(|path| fit(&path, release.pane, device, None)),
    };
    match reply {
        Ok(()) => Response::json(&serde_json::json!({})),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

// --- Other machines ---

/// How old the machines' sessions may get when this process asks them.
const HOSTS_EVERY: Duration = Duration::from_secs(15);

/// The sessions on the other machines. One session here asks them every
/// 5 s anyway, through ssh, for all (`crate::feed`); only when none runs
/// does this process ask, in the background, so a page never waits for
/// ssh.
fn other_machines() -> Vec<protocol::HostInfo> {
    // As the machine's watcher found them, else as the sessions here tell
    // (from servers that write no feed yet), else as this process asks.
    let fed = crate::feed::latest().and_then(|found| found.hosts);
    let mut found: Vec<protocol::HostInfo> = Vec::new();
    let mut asked = fed.is_some();
    let sessions = if asked {
        Vec::new()
    } else {
        crate::client::local_sessions()
    };
    for (host, answer) in fed.into_iter().flatten() {
        add_machine(&mut found, protocol::HostInfo::answered(host, answer));
    }
    for session in sessions {
        if session.dormant.is_some() {
            continue;
        }
        let Ok(path) = protocol::session_socket(&session.name) else {
            continue;
        };
        let Ok(value) = crate::client::request_at(&path, Request::Places) else {
            continue;
        };
        let Ok(hosts) = serde_json::from_value::<Vec<protocol::HostInfo>>(value) else {
            continue;
        };
        asked = true;
        for host in hosts {
            add_machine(&mut found, host);
        }
    }
    let mut found = if asked { found } else { polled_machines() };
    for (fresh, at) in ASKED_AGAIN.lock_ok().iter() {
        if at.elapsed() < HOSTS_EVERY
            && let Some(known) = found.iter_mut().find(|h| h.host == fresh.host)
        {
            *known = fresh.clone();
        }
    }
    found
}

/// A machine's sessions as asked right after the phone changed something
/// there, with when: newer than the look around, they count over it for
/// `HOSTS_EVERY`, so the phone sees the change at once.
static ASKED_AGAIN: std::sync::Mutex<Vec<(protocol::HostInfo, std::time::Instant)>> =
    std::sync::Mutex::new(Vec::new());

/// Asks `host` for its sessions again, after a change made there from here.
/// Without an answer the look around stays as it was.
fn ask_again(host: &str) {
    let Ok(sessions) = crate::client::remote_sessions_asking(host, false, Some(SSH_WITHIN)) else {
        return;
    };
    let fresh = protocol::HostInfo::answered(host.to_owned(), Ok(sessions));
    let mut asked = ASKED_AGAIN.lock_ok();
    asked.retain(|(known, at)| known.host != host && at.elapsed() < HOSTS_EVERY);
    asked.push((fresh, std::time::Instant::now()));
}

/// Adds `host` to the machines `found` so far, once: what one session got
/// as an answer counts over why another got none.
fn add_machine(found: &mut Vec<protocol::HostInfo>, host: protocol::HostInfo) {
    match found.iter_mut().find(|h| h.host == host.host) {
        Some(known) if known.problem.is_some() && host.problem.is_none() => *known = host,
        Some(_) => {}
        None => found.push(host),
    }
}

#[derive(Default)]
struct Polled {
    at: Option<std::time::Instant>,
    asking: bool,
    hosts: Vec<protocol::HostInfo>,
}

static POLLED: std::sync::Mutex<Polled> = std::sync::Mutex::new(Polled {
    at: None,
    asking: false,
    hosts: Vec::new(),
});

/// The machines' sessions as this process last asked them; asks again in
/// the background when that is longer than `HOSTS_EVERY` ago.
fn polled_machines() -> Vec<protocol::HostInfo> {
    let mut polled = POLLED.lock_ok();
    let stale = polled.at.is_none_or(|at| at.elapsed() >= HOSTS_EVERY);
    if stale && !polled.asking {
        polled.asking = true;
        std::thread::spawn(|| {
            let asked: Vec<_> = crate::client::known_hosts()
                .into_iter()
                .map(|host| {
                    std::thread::spawn(move || {
                        let answer =
                            crate::client::remote_sessions_asking(&host, false, Some(SSH_WITHIN))
                                .map_err(|e| format!("{e:#}"));
                        protocol::HostInfo::answered(host, answer)
                    })
                })
                .collect();
            let hosts = asked
                .into_iter()
                .filter_map(|asking| asking.join().ok())
                .collect();
            let mut polled = POLLED.lock_ok();
            *polled = Polled {
                at: Some(std::time::Instant::now()),
                asking: false,
                hosts,
            };
        });
    }
    polled.hosts.clone()
}

/// A session's board, asked for by `POST /api/questions` and
/// `/api/answer`: on this machine, or on `host`.
#[derive(Deserialize)]
struct BoardOf {
    #[serde(default)]
    host: Option<String>,
    session: String,
}

/// `POST /api/questions`: the open questions of a session's keeper, the
/// last answered ones and the keeper's last answers, each list as `imkr
/// question ls --json` gives it.
fn questions(dir: &Path, body: &[u8]) -> Response {
    let Ok(asked) = serde_json::from_slice::<BoardOf>(body) else {
        return Response::error("400 Bad Request", "expected session");
    };
    match board_of(dir, &asked) {
        Ok(value) => Response::json(&value),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

fn board_of(dir: &Path, asked: &BoardOf) -> Result<serde_json::Value> {
    use crate::question::LAST_ANSWERS;
    let session = asked.session.as_str();
    if let Some(host) = &asked.host {
        known_machine(host, session)?;
        // Commands every imkr with a board knows, so an older one answers.
        let run = |args: &[&str]| -> Result<serde_json::Value> {
            let args = [&["-s", session][..], args].concat();
            let out = ssh_output(host, &args, "")?;
            serde_json::from_str(&out).with_context(|| format!("{host} sent no list"))
        };
        let last = LAST_ANSWERS.to_string();
        let open = run(&["question", "ls", "--json"])?;
        let answered = run(&["question", "ls", "--answers", "--last", &last, "--json"])?;
        // An imkr from before the keeper's answers has none.
        let mut answers = run(&["answer", "ls", "--json"]).unwrap_or_default();
        if let Some(list) = answers.as_array_mut() {
            list.truncate(LAST_ANSWERS);
        }
        return Ok(serde_json::json!({
            "open": open,
            "answered": answered,
            "answers": if answers.is_array() { answers } else { serde_json::json!([]) },
        }));
    }
    if !protocol::valid_session_name(session) {
        bail!("no session {session}");
    }
    let board = crate::question::read(&crate::question::path_in(dir, session))?;
    let replies = crate::reply::read(&crate::reply::path_in(dir, session))?;
    Ok(serde_json::json!({
        "open": board.open().collect::<Vec<_>>(),
        "answered": board.answered().into_iter().take(LAST_ANSWERS).collect::<Vec<_>>(),
        "answers": replies.shown(false).into_iter().take(LAST_ANSWERS).collect::<Vec<_>>(),
    }))
}

/// How many of a keeper's answers a phone gets, the latest.
const ANSWERS_SENT: usize = 200;

/// `POST /api/answers`: the keeper's answers to the user's questions, the
/// latest first, as `imkr answer ls --json` lists them.
fn keeper_answers(dir: &Path, body: &[u8]) -> Response {
    let Ok(asked) = serde_json::from_slice::<BoardOf>(body) else {
        return Response::error("400 Bad Request", "expected session");
    };
    let session = asked.session.as_str();
    let list = || -> Result<serde_json::Value> {
        let mut list = if let Some(host) = &asked.host {
            known_machine(host, session)?;
            let out = ssh_output(host, &["-s", session, "answer", "ls", "--json"], "")?;
            serde_json::from_str(&out).with_context(|| format!("{host} sent no list"))?
        } else {
            if !protocol::valid_session_name(session) {
                bail!("no session {session}");
            }
            let replies = crate::reply::read(&crate::reply::path_in(dir, session))?;
            serde_json::to_value(replies.shown(false))?
        };
        if let Some(list) = list.as_array_mut() {
            list.truncate(ANSWERS_SENT);
        }
        Ok(list)
    };
    match list() {
        Ok(list) => Response::json(&serde_json::json!({ "answers": list })),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// `POST /api/reply`: the user on the paired `device` writes to the keeper
/// about its answer `id` (`imkr answer reply`).
fn follow_up(here: &Here, body: &[u8], device: &str) -> Response {
    #[derive(Deserialize)]
    struct Asked {
        #[serde(flatten)]
        board: BoardOf,
        id: u32,
        text: String,
    }
    let Ok(asked) = serde_json::from_slice::<Asked>(body) else {
        return Response::error("400 Bad Request", "expected session, id, text");
    };
    let text = asked.text.trim();
    if text.is_empty() {
        return Response::error("400 Bad Request", "a reply needs its text");
    }
    let session = asked.board.session.as_str();
    let id = asked.id;
    let done = if let Some(host) = &asked.board.host {
        known_machine(host, session).and_then(|()| {
            let label = format!("A{id}");
            let args = [
                "-s", session, "answer", "reply", &label, "--by", device, "--stdin",
            ];
            ssh_output(host, &args, text).map(drop)
        })
    } else if protocol::valid_session_name(session) {
        crate::reply::follow_up(
            &crate::reply::path_in(&here.dir, session),
            id,
            text,
            |note| (here.follow_up)(session, note, crate::heard::user_on(device)),
        )
    } else {
        Err(anyhow::anyhow!("no session {session}"))
    };
    match done {
        Ok(()) => Response::json(&serde_json::json!({ "id": id }))
            .noted(format!("{device} replied to A{id} of {session}")),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// `POST /api/answer`: the paired `device` answers open question `id`,
/// word for word, as `imkr question answer` does on the machine; an answer
/// given meanwhile is not overwritten (409).
fn answer(here: &Here, body: &[u8], device: &str) -> Response {
    #[derive(Deserialize)]
    struct Asked {
        #[serde(flatten)]
        board: BoardOf,
        id: u32,
        text: String,
    }
    let Ok(asked) = serde_json::from_slice::<Asked>(body) else {
        return Response::error("400 Bad Request", "expected session, id, text");
    };
    let text = asked.text.trim();
    if text.is_empty() {
        return Response::error("400 Bad Request", "an answer needs its text");
    }
    let session = asked.board.session.as_str();
    let id = asked.id;
    let done = if let Some(host) = &asked.board.host {
        known_machine(host, session).and_then(|()| {
            let label = format!("F{id}");
            let args = [
                "-s", session, "question", "answer", &label, "--open", "--by", device, "--stdin",
            ];
            ssh_output(host, &args, text).map(drop)
        })
    } else if protocol::valid_session_name(session) {
        let now = now();
        let origin = crate::question::Origin::Device(device.to_owned());
        crate::question::answer_and_tell(
            &crate::question::path_in(&here.dir, session),
            id,
            text,
            now,
            &origin,
            |note| (here.tell)(session, note),
        )
    } else {
        Err(anyhow::anyhow!("no session {session}"))
    };
    match done {
        Ok(()) => Response::json(&serde_json::json!({ "id": id, "state": "answered" }))
            .noted(format!("{device} answered F{id} of {session}")),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// Whether `session` runs on `host`, one of the machines the page shows:
/// nothing else is handed to ssh.
fn known_machine(host: &str, session: &str) -> Result<()> {
    if !protocol::valid_session_name(session) {
        bail!("no session {session}");
    }
    let machines = other_machines();
    let Some(machine) = machines.iter().find(|m| m.host == host) else {
        bail!("{host} is not one of the machines here");
    };
    let started = STARTED_THERE.has(host, session, Instant::now());
    if !started && !machine.sessions.iter().any(|s| s.name == session) {
        bail!("no session {session} on {host}");
    }
    Ok(())
}

fn session_path(name: &str) -> Result<PathBuf> {
    if !protocol::valid_session_name(name) {
        bail!("no session {name}");
    }
    protocol::session_socket(name)
}

// --- Terminal ---

/// Shows a pane over a WebSocket: output as binary messages, a first text
/// message with its size, `{"exited":true}` when it ends; binary messages
/// coming back are typed into it. With `fit` the pane takes the size in
/// `rows` and `cols` while shown; the page connects again for another.
/// Without, it only watches: the pane keeps its size, and the server cuts
/// the tap off when the size changes, so the page connects again.
fn terminal(mut stream: TcpStream, here: &Here, request: &HttpRequest) -> std::io::Result<()> {
    use tungstenite::{Message, protocol::Role};
    let Some(key) = request.header("sec-websocket-key") else {
        return Response::error("400 Bad Request", "not a WebSocket").write_to(&mut stream);
    };
    let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    )?;
    let mut ws = tungstenite::WebSocket::from_raw_socket(stream.try_clone()?, Role::Server, None);
    if request.query.get("attach").is_some_and(|a| a == "1") {
        return attach(ws, stream, here, request);
    }
    let text = |value: serde_json::Value| Message::text(value.to_string());
    let session = request.query.get("session").cloned().unwrap_or_default();
    let pane: Option<PaneId> = request.query.get("pane").and_then(|p| p.parse().ok());
    let fit = request.query.get("fit").is_some_and(|f| f == "1");
    let host = request.query.get("host").filter(|h| !h.is_empty());
    // The socket here, to end the tap with: the reading thread holds it too.
    let mut socket = None;
    let tapped = (|| -> Result<(Conn, serde_json::Value)> {
        let pane = pane.context("no pane")?;
        // Through ssh to `imkr proxy` there, as `imkr --host` does.
        let mut conn = if let Some(host) = host {
            known_machine(host, &session)?;
            Conn::remote(host, Some(&session), false)?
        } else {
            let path = session_path(&session)?;
            let unix = UnixStream::connect(&path)
                .with_context(|| format!("session {session} does not run"))?;
            socket = Some(unix.try_clone()?);
            Conn::local(unix, &path)?
        };
        let size = request
            .query
            .get("rows")
            .zip(request.query.get("cols"))
            .and_then(|(rows, cols)| Some((rows.parse::<u16>().ok()?, cols.parse::<u16>().ok()?)))
            .map(|(rows, cols)| (rows.clamp(3, 500), cols.clamp(10, 1000)));
        let tap = Request::Tap {
            pane,
            watch: !fit,
            size,
        };
        ClientMsg::Request(tap).write_to(&mut conn.writer)?;
        conn.writer.flush()?;
        match ServerMsg::read_from(&mut conn.reader)? {
            Some(ServerMsg::Reply(Ok(value))) => Ok((conn, value)),
            Some(ServerMsg::Reply(Err(message))) => bail!(message),
            _ => bail!("imkr there is too old to show panes, run `imkr update`"),
        }
    })();
    let (mut conn, reply) = match tapped {
        Ok(tapped) => tapped,
        Err(e) => {
            let _ = ws.send(text(serde_json::json!({ "error": format!("{e:#}") })));
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
    };
    if ws
        .send(text(serde_json::json!({
            "rows": reply["rows"], "cols": reply["cols"], "fit": fit,
        })))
        .is_err()
    {
        return Ok(());
    }
    let device = request.device(&here.dir).map_or_default(|d| d.name);
    let shown = match host {
        Some(host) => format!("{host}:{session} #{}", pane.unwrap_or_default()),
        None => format!("{session} #{}", pane.unwrap_or_default()),
    };
    note_seen(&here.dir, &device, &request.peer, Some(Some(shown)));
    let mut told = std::time::Instant::now();
    // Output comes in on its own thread; this one waits for input, briefly,
    // and passes on what came meanwhile.
    let (tx, rx) = mpsc::channel::<Option<Vec<u8>>>();
    let mut output = std::mem::replace(&mut conn.reader, Box::new(std::io::empty()));
    std::thread::Builder::new()
        .name("remote-tap".into())
        .spawn(move || {
            loop {
                match ServerMsg::read_from(&mut output) {
                    Ok(Some(ServerMsg::Output(bytes))) => {
                        if tx.send(Some(bytes)).is_err() {
                            break;
                        }
                    }
                    Ok(Some(ServerMsg::Exited)) => {
                        let _ = tx.send(None);
                        break;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
        })?;
    stream.set_read_timeout(Some(POLL))?;
    let ended = 'session: loop {
        match ws.read() {
            Ok(Message::Binary(bytes)) => {
                if ClientMsg::Input(bytes.to_vec())
                    .write_to(&mut conn.writer)
                    .and_then(|()| conn.writer.flush())
                    .is_err()
                {
                    break false;
                }
            }
            Ok(Message::Close(_)) => break false,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break false,
        }
        let mut pending = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(Some(bytes)) => pending.extend_from_slice(&bytes),
                Ok(None) => {
                    if !pending.is_empty() {
                        let _ = ws.send(Message::binary(pending));
                    }
                    break 'session true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // Cut off: the pane changed its size, or the server was
                // updated. The page connects again.
                Err(mpsc::TryRecvError::Disconnected) => break 'session false,
            }
        }
        if !pending.is_empty() && ws.send(Message::binary(pending)).is_err() {
            break false;
        }
        if told.elapsed() >= STILL_THERE {
            told = std::time::Instant::now();
            note_seen(&here.dir, &device, &request.peer, None);
        }
    };
    note_seen(&here.dir, &device, &request.peer, Some(None));
    if ended {
        let _ = ws.send(text(serde_json::json!({ "exited": true })));
    }
    let _ = ws.close(None);
    let _ = ws.flush();
    // Ends the ssh process for another machine; here, the socket.
    drop(conn);
    if let Some(socket) = socket {
        let _ = socket.shutdown(std::net::Shutdown::Both);
    }
    Ok(())
}

/// The client that shows `session` in a pty for a browser.
fn client_for_a_browser(
    exe: &Path,
    session: &str,
    host: Option<&str>,
) -> portable_pty::CommandBuilder {
    let mut cmd = portable_pty::CommandBuilder::new(exe);
    if let Some(host) = host {
        cmd.args(["--host", host]);
    }
    cmd.args(["-s", session]);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    // What it writes is read here at once, whatever the browser gets.
    cmd.env(crate::surface::RELAYED, "1");
    // The session asked for, not the one this process was started from.
    cmd.env_remove("IMKR_SOCKET");
    cmd.env_remove("IMKR_SESSION");
    // Nor a pane of it: the phone's view is no client nested in one.
    cmd.env_remove("IMKR_PANE");
    if let Some(home) = std::env::var_os("HOME") {
        cmd.cwd(home);
    }
    cmd
}

/// A whole session in the browser: `imkr` itself, as a client in a pty of
/// this process, so that the prefix, the sidebar and every window work as
/// in a terminal. Output and input as with a pane; a text message
/// `{"cols":C,"rows":R}` resizes it.
fn attach(
    mut ws: tungstenite::WebSocket<TcpStream>,
    stream: TcpStream,
    here: &Here,
    request: &HttpRequest,
) -> std::io::Result<()> {
    use portable_pty::{PtySize, native_pty_system};
    use tungstenite::Message;
    let text = |value: serde_json::Value| Message::text(value.to_string());
    let session = request.query.get("session").cloned().unwrap_or_default();
    let host = request.query.get("host").filter(|h| !h.is_empty());
    let number = |key: &str, default: u16| {
        request
            .query
            .get(key)
            .and_then(|n| n.parse::<u16>().ok())
            .unwrap_or(default)
    };
    let size = PtySize {
        rows: number("rows", 24).clamp(5, 500),
        cols: number("cols", 80).clamp(20, 1000),
        pixel_width: 0,
        pixel_height: 0,
    };
    let opened = (|| -> Result<_> {
        match host {
            Some(host) => known_machine(host, &session)?,
            None if !protocol::valid_session_name(&session) => bail!("no session {session}"),
            None => {}
        }
        let pair = native_pty_system().openpty(size)?;
        let cmd = client_for_a_browser(&protocol::own_exe()?, &session, host.map(String::as_str));
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader()?;
        // A copy of the master to type with: portable-pty's own writer types
        // Ctrl+D when dropped, which imkr would pass on to a pane.
        let fd = pair.master.as_raw_fd().context("no pty")?;
        // SAFETY: the master stays open while it is borrowed here.
        let writer = std::fs::File::from(
            unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?,
        );
        Ok((pair.master, child, reader, writer))
    })();
    let (master, mut child, mut reader, mut writer) = match opened {
        Ok(opened) => opened,
        Err(e) => {
            let _ = ws.send(text(serde_json::json!({ "error": format!("{e:#}") })));
            let _ = ws.close(None);
            let _ = ws.flush();
            return Ok(());
        }
    };
    if ws
        .send(text(serde_json::json!({
            "rows": size.rows, "cols": size.cols, "fit": true,
        })))
        .is_err()
    {
        let _ = child.kill();
        return Ok(());
    }
    let device = request.device(&here.dir).map_or_default(|d| d.name);
    let shown = match host {
        Some(host) => format!("{host}:{session}"),
        None => session.clone(),
    };
    note_seen(&here.dir, &device, &request.peer, Some(Some(shown)));
    let mut told = std::time::Instant::now();
    let (tx, rx) = mpsc::channel::<Option<Vec<u8>>>();
    std::thread::Builder::new()
        .name("remote-attach".into())
        .spawn(move || {
            let mut buf = [0u8; 16384];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(None);
                        break;
                    }
                    Ok(n) => {
                        if tx.send(Some(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        })?;
    stream.set_read_timeout(Some(POLL))?;
    let ended = 'session: loop {
        match ws.read() {
            Ok(Message::Binary(bytes)) => {
                if writer.write_all(&bytes).is_err() {
                    break false;
                }
            }
            Ok(Message::Text(message)) => {
                let size: serde_json::Value = serde_json::from_str(&message).unwrap_or_default();
                if let (Some(cols), Some(rows)) = (size["cols"].as_u64(), size["rows"].as_u64()) {
                    let _ = master.resize(PtySize {
                        rows: u16::try_from(rows).unwrap_or(u16::MAX).clamp(5, 500),
                        cols: u16::try_from(cols).unwrap_or(u16::MAX).clamp(20, 1000),
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
            }
            Ok(Message::Close(_)) => break false,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => break false,
        }
        let mut pending = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(Some(bytes)) => pending.extend_from_slice(&bytes),
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    if !pending.is_empty() {
                        let _ = ws.send(Message::binary(pending));
                    }
                    break 'session true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if !pending.is_empty() && ws.send(Message::binary(pending)).is_err() {
            break false;
        }
        if told.elapsed() >= STILL_THERE {
            told = std::time::Instant::now();
            note_seen(&here.dir, &device, &request.peer, None);
        }
    };
    note_seen(&here.dir, &device, &request.peer, Some(None));
    // The client goes, the session stays: as when a terminal is closed.
    let _ = child.kill();
    let _ = child.wait();
    if ended {
        let _ = ws.send(text(serde_json::json!({ "exited": true })));
    }
    let _ = ws.close(None);
    let _ = ws.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It confirms what it wrote to a pty that is read here, not what the
    /// phone got.
    #[test]
    fn the_client_for_a_browser_says_that_it_is_relayed() {
        for host in [None, Some("server")] {
            let cmd = client_for_a_browser(Path::new("imkr"), "one", host);
            let set = cmd.get_env(crate::surface::RELAYED);
            assert_eq!(set.and_then(|set| set.to_str()), Some("1"));
            assert!(cmd.get_env("IMKR_PANE").is_none());
        }
    }

    /// A machine one session reached and another did not shows as
    /// reached, once, whichever session answered first.
    /// The link in a notification is where the page is, or none.
    #[test]
    fn a_notification_links_to_the_page_only_where_others_reach_it() {
        let link = |listen: &str, change: fn(&mut Config)| {
            let mut config = Config {
                remote: true,
                remote_listen: Some(listen.into()),
                ..Config::default()
            };
            change(&mut config);
            page_link(&config)
        };
        let vpn = "100.64.9.1:4657";
        assert_eq!(link(vpn, |_| {}), "http://100.64.9.1:4657/");
        assert_eq!(link("192.168.1.5:4657", |_| {}), "", "stays on 127.0.0.1");
        assert_eq!(
            link("192.168.1.5:4657", |c| c.remote_plain_page = true),
            "http://192.168.1.5:4657/"
        );
        assert_eq!(link("127.0.0.1:4657", |_| {}), "");
        assert_eq!(link("nowhere", |_| {}), "");
        assert_eq!(link(vpn, |c| c.remote = false), "");
    }

    #[test]
    fn only_a_mistake_about_the_addresses_leaves_them_open() {
        let at = "remote_listen = \"127.0.0.1:5000\"\n";
        for other in [
            "",
            "[push]\nntfy = \"http://192.168.1.5/topic\"\n",
            "nerd_font = 7\nno_such = 1\n",
            "theme = = 1\n",
        ] {
            let config = says_where(&format!("{at}{other}")).expect(other);
            assert_eq!(config.remote_listen.as_deref(), Some("127.0.0.1:5000"));
        }
        for open in [
            "remote_listen = 5\n",
            "remote_tls_listen = = \"x\"\n",
            "remote_listn = \"127.0.0.1:5000\"\n",
            "remot_listen = \"127.0.0.1:5000\"\n",
            "[push]\nremote_listen = \"127.0.0.1:5000\"\n",
        ] {
            assert!(says_where(open).is_none(), "{open}");
        }
        assert!(says_where("").is_some(), "the defaults");
    }

    #[test]
    fn the_server_moves_only_once_other_addresses_stay() {
        let at = |page: &str| Addresses {
            wanted: "0.0.0.0:4657".parse().unwrap(),
            page: page.parse().unwrap(),
            tls: None,
        };
        let (here, vpn) = (at("127.0.0.1:4657"), at("100.64.9.1:4657"));
        let mut seen = here;
        assert!(!moved(here, &mut seen, here));
        assert!(!moved(here, &mut seen, vpn), "just came up");
        assert!(!moved(here, &mut seen, here), "and went again");
        assert!(!moved(here, &mut seen, vpn));
        assert!(moved(here, &mut seen, vpn));
    }

    #[test]
    fn one_background_server_holds_the_lock() {
        let dir = std::env::temp_dir().join(format!("imkr-run-lock-{}", std::process::id()));
        assert!(!runs_in_background(&dir));
        let held = run_alone(&dir).unwrap();
        assert!(runs_in_background(&dir));
        drop(held);
        // Another test's child may hold it until it has exec'd.
        assert!((0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            !runs_in_background(&dir)
        }));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_second_start_says_where_the_page_is_and_goes() {
        let vpn = "100.64.9.1:4657".parse().unwrap();
        let serving = |page: Option<&str>| {
            Some(Serving {
                pid: 7,
                version: "1.2.3".into(),
                page: page.map(|p| p.parse().unwrap()),
            })
        };
        let same = "imkr remote already serves on http://100.64.9.1:4657/ (imkr 1.2.3, process 7)";
        assert_eq!(serves_already(vpn, serving(Some("100.64.9.1:4657"))), same);
        assert_eq!(serves_already(vpn, serving(None)), same);
        assert_eq!(
            serves_already(vpn, serving(Some("127.0.0.1:4657"))),
            "imkr remote already serves on http://127.0.0.1:4657/ (imkr 1.2.3, process 7), and \
             moves to http://100.64.9.1:4657/ within seconds"
        );
    }

    #[test]
    fn an_answer_counts_over_a_problem() {
        let off = |host: &str| protocol::HostInfo::answered(host.into(), Err("timed out".into()));
        let on = |host: &str| protocol::HostInfo::answered(host.into(), Ok(Vec::new()));
        for order in [[off("laptop"), on("laptop")], [on("laptop"), off("laptop")]] {
            let mut found = Vec::new();
            for host in order {
                add_machine(&mut found, host);
            }
            assert_eq!(found, vec![on("laptop")]);
        }
        let mut found = Vec::new();
        add_machine(&mut found, off("desktop"));
        add_machine(&mut found, off("desktop"));
        assert_eq!(found, vec![off("desktop")]);
    }

    /// A world of its own for a test: devices, pairing code and who is
    /// connected in a fresh directory, and a state that only says who asked.
    /// What the tests' `Here` told keepers: session and line.
    static TOLD: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

    fn here(test: &str) -> Here {
        let dir = crate::testdir::root().join(format!("imkr-remote-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Here {
            dir,
            state: |device| serde_json::json!({ "machine": "test", "device": device }),
            tls: None,
            tell: |session, note| TOLD.lock_ok().push((session.to_owned(), note)),
            follow_up: |session, note, from| {
                TOLD.lock_ok()
                    .push((session.to_owned(), format!("{from}: {note}")));
                Ok(())
            },
            dictation: crate::transcribe::Transcribe::default(),
        }
    }

    fn ask(
        here: &Here,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Response {
        let request = HttpRequest {
            peer: "100.64.0.9".into(),
            method: method.into(),
            path: path.into(),
            query: HashMap::new(),
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: body.as_bytes().to_vec(),
        };
        route(here, &request)
    }

    fn body(response: &Response) -> serde_json::Value {
        serde_json::from_slice(&response.body).unwrap()
    }

    fn body_text(response: &Response) -> String {
        String::from_utf8_lossy(&response.body).into_owned()
    }

    fn with_device(here: &Here, name: &str, token: &str) {
        let device = Device {
            name: name.into(),
            token: token.into(),
            paired: now(),
            push: None,
        };
        save_devices(&here.dir, &[device]).unwrap();
    }

    fn endpoints(dir: &Path, kind: &str) -> Vec<String> {
        targets_in(dir, kind)
            .into_iter()
            .map(|t| t.endpoint)
            .collect()
    }

    /// What the app sends: an endpoint and the device's Web Push keys.
    fn registration(endpoint: &str) -> serde_json::Value {
        let (p256dh, auth, _) = crate::webpush::TEST_DEVICE;
        serde_json::json!({ "endpoint": endpoint, "p256dh": p256dh, "auth": auth })
    }

    /// A live connection to `here` as the app opens it, served on a
    /// thread; the end the app reads.
    fn listen_live(here: &Here, headers: &[(&str, &str)], on: &str) -> LiveEnd {
        let (app, served) = UnixStream::pair().unwrap();
        app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let request = HttpRequest {
            peer: "100.64.0.9".into(),
            method: "GET".into(),
            path: "/api/events".into(),
            query: HashMap::from([("on".to_owned(), on.to_owned())]),
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: Vec::new(),
        };
        let dir = here.dir.clone();
        let served = std::thread::spawn(move || {
            let here = Here {
                dir,
                state: |_| serde_json::Value::Null,
                tls: None,
                tell: |_, _| {},
                follow_up: |_, _, _| Ok(()),
                dictation: crate::transcribe::Transcribe::default(),
            };
            let mut served = served;
            let _ = events(&here, &request, &mut served, || true);
        });
        LiveEnd {
            reader: BufReader::new(app),
            served,
        }
    }

    struct LiveEnd {
        reader: BufReader<UnixStream>,
        served: std::thread::JoinHandle<()>,
    }

    impl LiveEnd {
        /// The status line and the headers.
        fn head(&mut self) -> String {
            let mut head = String::new();
            loop {
                let mut line = String::new();
                self.reader.read_line(&mut line).unwrap();
                head.push_str(&line);
                if line == "\r\n" || line.is_empty() {
                    return head;
                }
            }
        }

        /// The next event: its `id`, `event` and `data` lines, without
        /// heartbeats; `None` when the connection ended.
        fn next(&mut self) -> Option<(u64, String, String)> {
            let (mut id, mut event, mut data) = (None, None, None);
            loop {
                let mut line = String::new();
                if self.reader.read_line(&mut line).ok()? == 0 {
                    return None;
                }
                let line = line.trim_end_matches('\n');
                if line.is_empty() {
                    if let (Some(id), Some(event), Some(data)) = (id, event.take(), data.take()) {
                        return Some((id, event, data));
                    }
                    continue;
                }
                if let Some(v) = line.strip_prefix("id: ") {
                    id = v.parse().ok();
                } else if let Some(v) = line.strip_prefix("event: ") {
                    event = Some(v.to_owned());
                } else if let Some(v) = line.strip_prefix("data: ") {
                    data = Some(v.to_owned());
                }
            }
        }

        /// Whether the server ended the connection by itself.
        fn ended(mut self) -> bool {
            let mut rest = Vec::new();
            let closed = self.reader.read_to_end(&mut rest).is_ok();
            closed && self.served.join().is_ok()
        }
    }

    fn live_event(kind: &str, pane: u64) -> crate::push::Event {
        crate::push::Event {
            kind: kind.into(),
            machine: "workstation".into(),
            session: "php".into(),
            pane,
            agent: "claude".into(),
            text: "needs you".into(),
            ..crate::push::Event::default()
        }
    }

    #[test]
    fn a_device_listening_live_gets_what_it_asked_for_at_once() {
        let here = here("live-gets");
        let token = "ab".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let mut live = listen_live(&here, &[("authorization", &bearer)], "blocked,nonsense");
        let head = live.head();
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert!(head.contains("text/event-stream"), "{head}");
        let (ready, kind, _) = live.next().unwrap();
        assert_eq!((ready, kind.as_str()), (0, "ready"));
        // A kind it did not ask for passes it by; the one it did arrives.
        crate::live::spool(&here.dir, &live_event("failed", 1)).unwrap();
        let id = crate::live::spool(&here.dir, &live_event("blocked", 2)).unwrap();
        let (got, kind, data) = live.next().unwrap();
        assert_eq!((got, kind.as_str()), (id, "notice"));
        let data: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(data["pane"], 2);
        assert_eq!(data["id"], id);
        assert_eq!(data["kind"], "blocked");
        // `imkr push test` reaches every device listening.
        let test = crate::live::spool(&here.dir, &live_event("test", 0)).unwrap();
        assert_eq!(live.next().unwrap().0, test);
    }

    /// A board for session `keeper` in `here`: F1 open with a
    /// recommendation, F2 answered, F3 dropped; and one keeper answer.
    fn with_board(here: &Here) {
        use crate::question::Question;
        let file = crate::question::path_in(&here.dir, "keeper");
        crate::question::change(&file, |board| {
            for text in ["Delete the old branch?", "May the bee push?", "Gone"] {
                board.add(Question {
                    text: text.to_owned(),
                    recommend: Some("keep it".to_owned()),
                    at: 100,
                    ..Question::default()
                });
            }
            board.answer(2, "Yes,\nbut do not merge.", 200)?;
            board.drop(3, None, 300)
        })
        .unwrap();
        crate::question::locked(
            &crate::reply::path_in(&here.dir, "keeper"),
            "answer list",
            |replies: &mut crate::reply::Replies| {
                replies.add(crate::reply::Reply {
                    question: Some("how far?".to_owned()),
                    text: "Three of five.".to_owned(),
                    at: 400,
                    ..crate::reply::Reply::default()
                });
                Ok(())
            },
        )
        .unwrap();
    }

    #[test]
    fn a_paired_device_reads_a_sessions_questions_and_answers() {
        let here = here("questions-read");
        let token = "a1".repeat(32);
        with_device(&here, "pixel", &token);
        with_board(&here);
        let asked = r#"{"session": "keeper"}"#;
        let reply = ask(&here, "POST", "/api/questions", &[], asked);
        assert_eq!(reply.status, "401 Unauthorized", "not without the token");
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let reply = ask(&here, "POST", "/api/questions", &auth, asked);
        assert_eq!(reply.status, "200 OK", "{}", body_text(&reply));
        let got = body(&reply);
        let ids = |list: &str| -> Vec<u64> {
            got[list]
                .as_array()
                .unwrap()
                .iter()
                .map(|q| q["id"].as_u64().unwrap())
                .collect()
        };
        assert_eq!(ids("open"), [1]);
        assert_eq!(ids("answered"), [2], "the dropped one is no answer");
        assert_eq!(got["open"][0]["recommend"], "keep it");
        assert_eq!(got["answered"][0]["answer"], "Yes,\nbut do not merge.");
        assert_eq!(got["answers"][0]["text"], "Three of five.");
        let empty = ask(
            &here,
            "POST",
            "/api/questions",
            &auth,
            r#"{"session": "none"}"#,
        );
        assert_eq!(body(&empty)["open"], serde_json::json!([]));
        let bad = ask(
            &here,
            "POST",
            "/api/questions",
            &auth,
            r#"{"session": "../x"}"#,
        );
        assert_eq!(bad.status, "409 Conflict", "no path out of the state dir");
    }

    #[test]
    fn a_paired_device_reads_the_keepers_answers_and_replies_to_one() {
        let here = here("answers");
        let token = "c3".repeat(32);
        with_device(&here, "pixel", &token);
        with_board(&here);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let post =
            |path: &str, auth: &[(&str, &str)], body: &str| ask(&here, "POST", path, auth, body);
        let session = r#"{"session": "keeper"}"#;
        assert_eq!(
            post("/api/answers", &[], session).status,
            "401 Unauthorized"
        );
        let list = post("/api/answers", &auth, session);
        assert_eq!(list.status, "200 OK", "{}", body_text(&list));
        assert_eq!(body(&list)["answers"][0]["text"], "Three of five.");
        let outside = post("/api/answers", &auth, r#"{"session": "../x"}"#);
        assert_eq!(outside.status, "409 Conflict");

        let words = "x".repeat(900);
        let reply = serde_json::json!({ "session": "keeper", "id": 1, "text": words }).to_string();
        assert_eq!(post("/api/reply", &[], &reply).status, "401 Unauthorized");
        assert_eq!(post("/api/reply", &auth, &reply).status, "200 OK");
        let told = format!("the user on pixel: About your answer A1 (\"how far?\"): {words}");
        assert!(
            TOLD.lock_ok()
                .iter()
                .any(|(s, note)| s == "keeper" && *note == told),
            "whole, and about which answer"
        );
        let gone = r#"{"session": "keeper", "id": 9, "text": "x"}"#;
        assert_eq!(post("/api/reply", &auth, gone).status, "409 Conflict");
        let blank = r#"{"session": "keeper", "id": 1, "text": " "}"#;
        assert_eq!(post("/api/reply", &auth, blank).status, "400 Bad Request");
    }

    #[test]
    fn a_paired_device_answers_an_open_question_word_for_word_once() {
        let here = here("questions-answer");
        let token = "b2".repeat(32);
        with_device(&here, "pixel", &token);
        with_board(&here);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let answer = serde_json::json!({
            "session": "keeper", "id": 1, "text": "  Keep it; \"until\" Friday,\nthen delete it.\n",
        })
        .to_string();
        let reply = ask(&here, "POST", "/api/answer", &[], &answer);
        assert_eq!(reply.status, "401 Unauthorized");
        let reply = ask(&here, "POST", "/api/answer", &auth, &answer);
        assert_eq!(reply.status, "200 OK", "{}", body_text(&reply));
        let board = crate::question::read(&crate::question::path_in(&here.dir, "keeper")).unwrap();
        let f1 = &board.questions[0];
        assert_eq!(f1.state, crate::question::State::Answered);
        assert_eq!(
            f1.answer.as_deref(),
            Some("Keep it; \"until\" Friday,\nthen delete it.")
        );
        assert_eq!(
            f1.answered_by.as_deref(),
            Some("pixel"),
            "where it came from"
        );
        let told = |answer: &str| {
            TOLD.lock_ok()
                .iter()
                .filter(|(s, note)| s == "keeper" && note.contains(answer))
                .count()
        };
        assert_eq!(told("(paired device pixel): Keep it; \"until\" Friday,"), 1);
        // Answered once: a second answer, from here or a slower phone, is refused.
        let again = serde_json::json!({ "session": "keeper", "id": 1, "text": "No." }).to_string();
        let reply = ask(&here, "POST", "/api/answer", &auth, &again);
        assert_eq!(reply.status, "409 Conflict");
        assert!(
            body_text(&reply).contains("answered meanwhile"),
            "{}",
            body_text(&reply)
        );
        assert_eq!(
            told("): No."),
            0,
            "a refused answer tells the keeper nothing"
        );
        let board = crate::question::read(&crate::question::path_in(&here.dir, "keeper")).unwrap();
        assert_eq!(
            board.questions[0].answer.as_deref(),
            Some("Keep it; \"until\" Friday,\nthen delete it.")
        );
        let blank = serde_json::json!({ "session": "keeper", "id": 2, "text": " " }).to_string();
        assert_eq!(
            ask(&here, "POST", "/api/answer", &auth, &blank).status,
            "400 Bad Request"
        );
        let outside = serde_json::json!({ "session": "../x", "id": 1, "text": "x" }).to_string();
        assert_eq!(
            ask(&here, "POST", "/api/answer", &auth, &outside).status,
            "409 Conflict",
            "no path out of the state dir"
        );
        assert!(!here.dir.join("x.json").exists() && !here.dir.join("x.lock").exists());
        let gone = serde_json::json!({ "session": "keeper", "id": 9, "text": "x" }).to_string();
        assert_eq!(
            ask(&here, "POST", "/api/answer", &auth, &gone).status,
            "409 Conflict"
        );
    }

    #[test]
    fn a_question_reaches_a_device_that_listens_for_questions_with_its_number() {
        let here = here("live-question");
        let token = "c3".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let mut asking = listen_live(&here, &[("authorization", &bearer)], "question");
        asking.head();
        assert_eq!(asking.next().unwrap().1, "ready");
        let mut event = live_event("question", 0);
        event.question = Some(7);
        event.text = "asks F7".into();
        crate::live::spool(&here.dir, &live_event("blocked", 1)).unwrap();
        let id = crate::live::spool(&here.dir, &event).unwrap();
        let (got, kind, data) = asking.next().unwrap();
        assert_eq!((got, kind.as_str()), (id, "notice"), "blocked passed it by");
        let data: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_eq!(data["kind"], "question");
        assert_eq!(data["question"], 7);
        assert_eq!(
            data["text"], "asks F7",
            "the number, not the question's text"
        );
    }

    #[test]
    fn a_device_that_comes_back_gets_what_it_missed_once() {
        let here = here("live-back");
        let token = "ef".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let seen = crate::live::spool(&here.dir, &live_event("blocked", 1)).unwrap();
        // Gone: two events happen meanwhile, one of them before it went.
        let missed = [
            crate::live::spool(&here.dir, &live_event("blocked", 2)).unwrap(),
            crate::live::spool(&here.dir, &live_event("blocked", 3)).unwrap(),
        ];
        let after = seen.to_string();
        let mut live = listen_live(
            &here,
            &[("authorization", &bearer), ("last-event-id", &after)],
            "blocked",
        );
        live.head();
        assert_eq!(live.next().unwrap(), (seen, "ready".into(), "{}".into()));
        assert_eq!(live.next().unwrap().0, missed[0]);
        assert_eq!(live.next().unwrap().0, missed[1]);
        // And nothing again: the next is the next event.
        let next = crate::live::spool(&here.dir, &live_event("blocked", 4)).unwrap();
        assert_eq!(live.next().unwrap().0, next);

        // Back once more with the last id it got: nothing of it again.
        let after = next.to_string();
        let mut again = listen_live(
            &here,
            &[("authorization", &bearer), ("last-event-id", &after)],
            "blocked",
        );
        again.head();
        assert_eq!(again.next().unwrap(), (next, "ready".into(), "{}".into()));
        assert!(live.ended(), "the newer connection ends the older");
        let newer = crate::live::spool(&here.dir, &live_event("blocked", 5)).unwrap();
        assert_eq!(again.next().unwrap().0, newer);
        let live = again;

        // Without an id it starts at the newest: nothing old again.
        let mut fresh = listen_live(&here, &[("authorization", &bearer)], "blocked");
        fresh.head();
        assert_eq!(fresh.next().unwrap(), (newer, "ready".into(), "{}".into()));
        // The newer connection of the same device ended the older one.
        assert!(live.ended());
    }

    #[test]
    fn a_phone_that_goes_ends_its_live_connection_without_a_write() {
        let here = here("live-gone");
        let token = "56".repeat(32);
        with_device(&here, "phone", &token);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut app = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (served, _) = listener.accept().unwrap();
        let request = HttpRequest {
            peer: "100.64.0.9".into(),
            method: "GET".into(),
            path: "/api/events".into(),
            query: HashMap::new(),
            headers: HashMap::from([("authorization".to_owned(), format!("Bearer {token}"))]),
            body: Vec::new(),
        };
        let dir = here.dir.clone();
        let (done, ended) = mpsc::channel();
        std::thread::spawn(move || {
            let here = Here {
                dir,
                state: |_| serde_json::Value::Null,
                tls: None,
                tell: |_, _| {},
                follow_up: |_, _, _| Ok(()),
                dictation: crate::transcribe::Transcribe::default(),
            };
            let tcp = served.try_clone().unwrap();
            let mut served = served;
            let _ = events(&here, &request, &mut served, || still_open(&tcp));
            done.send(()).unwrap();
        });
        let mut head = [0u8; 12];
        app.read_exact(&mut head).unwrap();
        assert_eq!(&head, b"HTTP/1.1 200");
        // Still there: it goes on.
        assert!(ended.recv_timeout(Duration::from_secs(6)).is_err());
        app.shutdown(std::net::Shutdown::Both).unwrap();
        assert!(ended.recv_timeout(Duration::from_secs(7)).is_ok(), "ended");
    }

    #[test]
    fn only_a_paired_device_listens_live_and_forgetting_it_ends_that() {
        let here = here("live-paired");
        let token = "12".repeat(32);
        with_device(&here, "phone", &token);
        for headers in [
            vec![],
            vec![("authorization", format!("Bearer {}", "34".repeat(32)))],
        ] {
            let headers: Vec<(&str, &str)> =
                headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            let mut live = listen_live(&here, &headers, "blocked");
            let head = live.head();
            assert!(head.starts_with("HTTP/1.1 401"), "{head}");
            assert!(live.ended());
        }
        let bearer = format!("Bearer {token}");
        let mut live = listen_live(
            &here,
            &[("authorization", &bearer), ("last-event-id", "soon")],
            "blocked",
        );
        assert!(live.head().starts_with("HTTP/1.1 400"));
        let mut live = listen_live(&here, &[("authorization", &bearer)], "blocked");
        live.head();
        assert_eq!(live.next().unwrap().1, "ready");
        assert_eq!(forget(&here.dir, "phone").unwrap(), 1);
        // Ended by the server, within the watch's half second.
        let start = std::time::Instant::now();
        assert!(live.ended());
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_device_takes_notifications_until_it_is_forgotten() {
        let here = here("push");
        let token = "cd".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let endpoint = "https://ntfy.example/upSecretTopic123?up=1";
        let mut asked = registration(endpoint);
        asked["on"] = serde_json::json!(["blocked", "done", "nonsense"]);
        let reply = ask(&here, "POST", "/api/push", &auth, &asked.to_string());
        assert_eq!(reply.status, "200 OK", "{}", body_text(&reply));
        assert_eq!(body(&reply)["on"], serde_json::json!(["blocked", "done"]));
        // The log line names the host, never the endpoint, which is the secret.
        let note = reply.note.clone().unwrap();
        assert!(note.contains("ntfy.example"), "{note}");
        assert!(!note.contains("upSecretTopic123"), "{note}");
        assert_eq!(endpoints(&here.dir, "blocked"), [endpoint]);
        assert_eq!(endpoints(&here.dir, "done"), [endpoint]);
        assert_eq!(endpoints(&here.dir, "failed"), Vec::<String>::new());
        assert_eq!(endpoints(&here.dir, "test"), [endpoint]);
        let debug = format!(
            "{:?} {:?}",
            load_devices(&here.dir),
            targets_in(&here.dir, "test")
        );
        assert!(!debug.contains("upSecretTopic123"), "{debug}");
        assert!(!debug.contains(crate::webpush::TEST_DEVICE.1), "{debug}");

        // Without kinds: the default of `[push]`.
        let reply = ask(
            &here,
            "POST",
            "/api/push",
            &auth,
            &registration(endpoint).to_string(),
        );
        assert_eq!(
            body(&reply)["on"],
            serde_json::json!(["blocked", "failed", "account"])
        );

        // Not without the keys: nothing is sent unencrypted.
        for missing in ["p256dh", "auth"] {
            let mut asked = registration(endpoint);
            asked.as_object_mut().unwrap().remove(missing);
            let reply = ask(&here, "POST", "/api/push", &auth, &asked.to_string());
            assert_eq!(reply.status, "400 Bad Request", "{missing}");
            assert!(
                body_text(&reply).contains("Web Push keys"),
                "{}",
                body_text(&reply)
            );
        }
        // Nothing but an allowed address, and only from a paired device.
        let reply = ask(
            &here,
            "POST",
            "/api/push",
            &auth,
            &registration("http://ntfy.example/x").to_string(),
        );
        assert_eq!(reply.status, "400 Bad Request");
        assert!(
            body_text(&reply).contains("must be an https address"),
            "{}",
            body_text(&reply)
        );
        let reply = ask(
            &here,
            "POST",
            "/api/push",
            &[],
            &registration("https://evil.example/x").to_string(),
        );
        assert_eq!(reply.status, "401 Unauthorized");
        assert_eq!(endpoints(&here.dir, "blocked"), [endpoint]);

        // `null` stops them; so does forgetting the device.
        let reply = ask(&here, "POST", "/api/push", &auth, r#"{"endpoint": null}"#);
        assert_eq!(reply.status, "200 OK");
        assert_eq!(endpoints(&here.dir, "test"), Vec::<String>::new());
        assert!(
            !std::fs::read_to_string(devices_path(&here.dir))
                .unwrap()
                .contains("p256dh")
        );
        ask(
            &here,
            "POST",
            "/api/push",
            &auth,
            &registration(endpoint).to_string(),
        );
        assert_eq!(endpoints(&here.dir, "blocked"), [endpoint]);
        assert_eq!(forget(&here.dir, "phone").unwrap(), 1);
        assert_eq!(endpoints(&here.dir, "test"), Vec::<String>::new());
        let reply = ask(
            &here,
            "POST",
            "/api/push",
            &auth,
            &registration(endpoint).to_string(),
        );
        assert_eq!(reply.status, "401 Unauthorized");
    }

    #[test]
    fn notifications_go_over_https_or_stay_inside() {
        for good in [
            "https://ntfy.sh/upAbc?up=1",
            "https://push.example:8443/x",
            "http://127.0.0.1:8080/up",
            "http://[::1]:80/up",
            "http://100.64.0.1/up",
            "http://100.127.255.254:2586/up",
            "http://localhost/up",
        ] {
            assert!(endpoint_allowed(good), "{good}");
        }
        for bad in [
            "http://ntfy.sh/upAbc",
            "http://10.0.0.2/up",
            "http://100.128.0.1/up",
            "http://192.168.1.5:2586/up",
            "http://127.0.0.1@evil.example/up",
            "https://user@ntfy.sh/up",
            "ftp://ntfy.sh/x",
            "file:///etc/passwd",
            "https://",
            "https://x/ y",
            "ntfy.sh/topic",
        ] {
            assert!(!endpoint_allowed(bad), "{bad}");
        }
        assert!(!endpoint_allowed(&format!(
            "https://x/{}",
            "a".repeat(MAX_ENDPOINT)
        )));
    }

    #[test]
    fn a_bearer_token_logs_in_like_the_cookie() {
        let here = here("bearer");
        let token = "ab".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let reply = ask(
            &here,
            "GET",
            "/api/state",
            &[("authorization", &bearer)],
            "",
        );
        assert_eq!(reply.status, "200 OK");
        assert_eq!(body(&reply)["device"], "phone");
        // The page's cookie keeps working.
        let cookie = format!("{COOKIE}={token}");
        let reply = ask(&here, "GET", "/api/state", &[("cookie", &cookie)], "");
        assert_eq!(body(&reply)["device"], "phone");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn a_wrong_bearer_token_is_turned_away() {
        let here = here("wrong-bearer");
        let token = "ab".repeat(32);
        with_device(&here, "phone", &token);
        // Turned away means something only if the right token gets in.
        let right = format!("Bearer {token}");
        let reply = ask(&here, "GET", "/api/state", &[("authorization", &right)], "");
        assert_eq!(reply.status, "200 OK");
        let mut wrong = token.clone();
        wrong.replace_range(63.., "c");
        for header in [
            format!("Bearer {wrong}"),
            format!("Bearer {}", &token[..63]),
            "Bearer ".to_owned(),
            format!("Basic {token}"),
        ] {
            let reply = ask(
                &here,
                "GET",
                "/api/state",
                &[("authorization", &header)],
                "",
            );
            assert_eq!(reply.status, "401 Unauthorized", "{header}");
            assert_eq!(body(&reply)["error"], "not paired");
        }
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// Devices taking notifications at the same moment (every app asks on
    /// start) each change the one devices file: none may lose another's
    /// change, and the file must never be left torn, where every device
    /// would read as unpaired.
    #[test]
    fn devices_changed_at_once_all_keep_their_change() {
        let here = here("at-once");
        let names: Vec<String> = (0..8).map(|i| format!("phone{i}")).collect();
        let devices: Vec<Device> = names
            .iter()
            .map(|name| Device {
                name: name.clone(),
                token: format!("{name:0>64}"),
                paired: now(),
                push: None,
            })
            .collect();
        save_devices(&here.dir, &devices).unwrap();
        std::thread::scope(|scope| {
            for device in &devices {
                let dir = &here.dir;
                scope.spawn(move || {
                    for round in 0..25 {
                        let endpoint = format!("https://push.example/{}/{round}", device.name);
                        let body = registration(&endpoint).to_string();
                        let reply = set_push(dir, device, body.as_bytes());
                        assert_eq!(reply.status, "200 OK", "{}", body_text(&reply));
                    }
                });
            }
        });
        let mut kept = endpoints(&here.dir, "test");
        kept.sort();
        let wanted: Vec<String> = names
            .iter()
            .map(|name| format!("https://push.example/{name}/24"))
            .collect();
        assert_eq!(kept, wanted);
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// Writers of one file at once, without a lock (who is connected, a
    /// state file): each write lands whole or is replaced whole.
    #[test]
    fn private_files_written_at_once_are_never_torn() {
        let here = here("written-at-once");
        let path = here.dir.join("file.json");
        let texts: Vec<String> = (0..8).map(|i| format!("{i}").repeat(4096)).collect();
        std::thread::scope(|scope| {
            for text in &texts {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..50 {
                        write_private(path, text.as_bytes()).unwrap();
                    }
                });
            }
        });
        let left = std::fs::read_to_string(&path).unwrap();
        assert!(texts.contains(&left), "torn: {left:.20}…");
        let others: Vec<_> = std::fs::read_dir(&here.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|name| name != "file.json")
            .collect();
        assert!(others.is_empty(), "left behind: {others:?}");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// Sessions started on other machines are known at once, and only
    /// until the look around lists them: the list does not grow with
    /// every start from the phone.
    /// The devices are read again whenever the file is replaced, as
    /// `imkr remote forget` in another process does, even within the same
    /// second and at the same size.
    #[test]
    fn a_forgotten_device_is_gone_at_once() {
        let here = here("forgotten-at-once");
        let device = |name: &str| Device {
            name: name.into(),
            token: format!("{name:0>64}"),
            paired: 1,
            push: None,
        };
        save_devices(&here.dir, &[device("aaaa")]).unwrap();
        assert_eq!(device_names(&here.dir), ["aaaa"]);
        save_devices(&here.dir, &[device("bbbb")]).unwrap();
        assert_eq!(device_names(&here.dir), ["bbbb"]);
        // Written by another process, as `imkr remote forget` would.
        let text = serde_json::to_vec_pretty(&[device("cccc")]).unwrap();
        let other = here.dir.join("other.json");
        std::fs::write(&other, text).unwrap();
        std::fs::rename(&other, devices_path(&here.dir)).unwrap();
        assert_eq!(device_names(&here.dir), ["cccc"]);
        std::fs::remove_file(devices_path(&here.dir)).unwrap();
        assert_eq!(device_names(&here.dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// A device whose token is gone from the file is turned away with its
    /// next request, also when the file has the time and size it had: the
    /// change came within one tick of the kernel's clock.
    #[test]
    fn a_forgotten_device_is_turned_away_in_the_same_tick() {
        let here = here("forgotten-same-tick");
        let device = |name: &str| Device {
            name: name.into(),
            token: format!("{name:0>64}"),
            paired: 1,
            push: None,
        };
        let status = |name: &str| {
            let bearer = format!("Bearer {}", device(name).token);
            ask(
                &here,
                "GET",
                "/api/state",
                &[("authorization", &bearer)],
                "",
            )
            .status
        };
        save_devices(&here.dir, &[device("lost")]).unwrap();
        assert_eq!(status("lost"), "200 OK");
        let text = serde_json::to_string_pretty(&[device("kept")]).unwrap();
        crate::seen::rewrite_unnoticed(&devices_path(&here.dir), &text);
        assert_eq!(status("lost"), "401 Unauthorized", "still let in");
        assert_eq!(status("kept"), "200 OK");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// It serves the phones here, whoever had it started: as a paired
    /// machine's it would reach no other machine and answer for its user.
    #[test]
    fn imkr_remote_by_itself_is_no_paired_machines() {
        let command = detached().unwrap();
        let gone: Vec<_> = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name)
            .collect();
        assert!(
            gone.contains(&crate::pairing::GATED_ENV.as_ref()),
            "{gone:?}"
        );
    }

    #[test]
    fn sessions_started_there_are_kept_only_a_while() {
        let started = Started::new();
        let first = Instant::now();
        for n in 0..100 {
            started.add("desktop", &format!("s{n}"), first);
        }
        assert!(started.has("desktop", "s7", first));
        assert!(!started.has("laptop", "s7", first));
        let later = first + STARTED_KEPT + Duration::from_secs(1);
        assert!(!started.has("desktop", "s7", later));
        started.add("desktop", "new", later);
        assert_eq!(started.len(), 1);
        assert!(started.has("desktop", "new", later));
    }

    /// A page on another site whose name was made to point here (DNS
    /// rebinding) sends its own name as Host, and Origin to match: it gets
    /// 421 for everything an unpaired visitor could ask, and burns no try
    /// of the pairing code.
    #[test]
    fn a_name_that_is_not_this_machines_is_misdirected() {
        let here = here("misdirected");
        let code = new_code(&here.dir).unwrap();
        let wrong = "code=AAAA-AAAA&name=x";
        for (method, path, body) in [
            ("POST", "/pair", wrong),
            ("GET", "/pair", ""),
            ("GET", "/", ""),
            ("POST", "/api/pair", r#"{"code":"AAAA-AAAA"}"#),
            ("GET", "/api/state", ""),
        ] {
            for _ in 0..PAIR_TRIES {
                let reply = ask(
                    &here,
                    method,
                    path,
                    &[
                        ("host", "rebound.example:4657"),
                        ("origin", "http://rebound.example:4657"),
                    ],
                    body,
                );
                assert_eq!(reply.status, "421 Misdirected Request", "{method} {path}");
            }
        }
        // The same files for everyone: nothing to hide under any name.
        let reply = ask(&here, "GET", "/manifest.json", &[("host", "x")], "");
        assert_eq!(reply.status, "200 OK");
        // The code is still good: none of those counted.
        let right = format!("code={code}&name=phone");
        let names = [
            "127.0.0.1:4657".to_owned(),
            "[::1]:4657".to_owned(),
            "100.64.1.2".to_owned(),
            format!("{}:4657", protocol::machine_name()),
            "localhost:4657".to_owned(),
        ];
        for host in &names {
            let reply = ask(&here, "GET", "/pair", &[("host", host)], "");
            assert_eq!(reply.status, "200 OK", "{host}");
        }
        let reply = ask(
            &here,
            "POST",
            "/pair",
            &[("host", "127.0.0.1:4657")],
            &right,
        );
        assert_eq!(reply.status, "303 See Other");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn own_names_are_this_machine_and_its_vpn_names() {
        let names = ["laptop".to_owned(), "Laptop-7".to_owned()];
        for host in [
            "laptop",
            "LAPTOP:4657",
            "laptop.tail1234.ts.net:4657",
            "laptop.netbird.cloud",
            "laptop-7.local.",
            "192.168.1.20:4657",
            "[fe80::1]:4657",
            "localhost",
        ] {
            assert!(own_host(host, &names), "{host}");
        }
        for host in [
            "rebound.example",
            "laptop.rebound.example",
            "laptop.ts.net.rebound.example",
            "laptopx",
            "evil-laptop.tail1234.ts.net",
            "",
        ] {
            assert!(!own_host(host, &names), "{host}");
        }
    }

    #[test]
    fn only_a_bearer_token_of_a_tokens_size_is_compared() {
        let here = here("odd-tokens");
        // Stored tokens a comparison would match: an empty one (a damaged
        // file) and an oversized one.
        let long = "a".repeat(MAX_TOKEN + 1);
        let devices = [("empty", ""), ("long", long.as_str())].map(|(name, token)| Device {
            name: name.into(),
            token: token.into(),
            paired: now(),
            push: None,
        });
        save_devices(&here.dir, &devices).unwrap();
        for header in [
            "Bearer ".to_owned(),
            format!("Bearer {long}"),
            format!("bearer {long}"),
            format!("Bearer  {long}"),
            format!("Token {long}"),
        ] {
            let reply = ask(
                &here,
                "GET",
                "/api/state",
                &[("authorization", &header)],
                "",
            );
            assert_eq!(reply.status, "401 Unauthorized", "{header:.20}");
        }
        for cookie in [format!("{COOKIE}="), format!("{COOKIE}={long}")] {
            let reply = ask(&here, "GET", "/api/state", &[("cookie", &cookie)], "");
            assert_eq!(reply.status, "401 Unauthorized", "{cookie:.20}");
        }
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn an_expired_code_is_refused_and_said_to_be_no_more_than_expired() {
        let here = here("expired");
        let code = new_code(&here.dir).unwrap();
        let path = pairing_path(&here.dir);
        let mut pairing: Pairing = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        pairing.until = now() - 1;
        std::fs::write(&path, serde_json::to_vec(&pairing).unwrap()).unwrap();
        let right = serde_json::json!({ "code": code, "name": "x" }).to_string();
        let reply = ask(&here, "POST", "/api/pair", &[], &right);
        assert_eq!(reply.status, "403 Forbidden");
        assert_eq!(body(&reply)["error"], CODE_EXPIRED);
        assert!(load_devices(&here.dir).is_empty());
        // No code at all reads the same.
        std::fs::remove_file(&path).unwrap();
        let reply = ask(&here, "POST", "/api/pair", &[], &right);
        assert_eq!(body(&reply)["error"], CODE_EXPIRED);
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// `imkr remote pair` while `imkr remote` starts up: the code it
    /// printed stays good, the remote shows that one instead of its own.
    #[test]
    fn a_code_made_while_the_remote_starts_stays_good() {
        let here = here("code-at-start");
        let code = new_code(&here.dir).unwrap();
        assert_eq!(code_at_start(&here.dir).unwrap(), code);
        let asked = serde_json::json!({ "code": code, "name": "Pixel" }).to_string();
        let reply = ask(&here, "POST", "/api/pair", &[], &asked);
        assert_eq!(
            reply.status, "200 OK",
            "the code pair printed was made wrong"
        );
        // Used, or expired, the remote makes a new one.
        let fresh = code_at_start(&here.dir).unwrap();
        assert_ne!(fresh, code);
        let path = pairing_path(&here.dir);
        let mut pairing: Pairing = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        pairing.until = now() - 1;
        std::fs::write(&path, serde_json::to_vec(&pairing).unwrap()).unwrap();
        assert_ne!(code_at_start(&here.dir).unwrap(), fresh);
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn an_app_pairs_in_json_and_its_token_works() {
        let here = here("api-pair");
        let code = new_code(&here.dir).unwrap();
        let json = [("content-type", "application/json")];
        let asked = serde_json::json!({ "code": code.to_lowercase(), "name": "Pixel" }).to_string();
        let reply = ask(&here, "POST", "/api/pair", &json, &asked);
        assert_eq!(reply.status, "200 OK");
        let paired = body(&reply);
        assert_eq!(paired["name"], "Pixel");
        assert_eq!(paired["version"], env!("CARGO_PKG_VERSION"));
        assert!(paired["machine"].is_string());
        let token = paired["token"].as_str().unwrap();
        assert_eq!(token.len(), 64);
        let bearer = format!("Bearer {token}");
        let reply = ask(
            &here,
            "GET",
            "/api/state",
            &[("authorization", &bearer)],
            "",
        );
        assert_eq!(reply.status, "200 OK");
        assert_eq!(body(&reply)["device"], "Pixel");
        // The code was good once.
        let reply = ask(&here, "POST", "/api/pair", &json, &asked);
        assert_eq!(reply.status, "403 Forbidden");
        assert_eq!(body(&reply)["error"], CODE_EXPIRED);
        // Not from another site's page, and not without a code.
        let other = [
            ("origin", "http://evil.example"),
            ("host", "100.64.0.1:4657"),
        ];
        let reply = ask(&here, "POST", "/api/pair", &other, &asked);
        assert_eq!(body(&reply)["error"], "wrong origin");
        let reply = ask(&here, "POST", "/api/pair", &json, "{}");
        assert_eq!(reply.status, "400 Bad Request");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// A device that gives this machine's name is refused, the code kept
    /// for a second try with the device's own name; on the page too.
    #[test]
    fn a_device_is_not_named_like_the_machine() {
        let here = here("api-named-as-machine");
        let code = new_code(&here.dir).unwrap();
        let machine = protocol::machine_name();
        for name in [machine.clone(), format!(" {} ", machine.to_uppercase())] {
            let asked = serde_json::json!({ "code": code, "name": name }).to_string();
            let reply = ask(&here, "POST", "/api/pair", &[], &asked);
            assert_eq!(reply.status, "422 Unprocessable Entity");
            assert_eq!(body(&reply)["error"], NAMED_AS_MACHINE);
        }
        let form = format!("code={code}&name={machine}");
        let reply = ask(&here, "POST", "/pair", &[], &form);
        assert!(String::from_utf8_lossy(&reply.body).contains("not of the device"));
        assert!(load_devices(&here.dir).is_empty());
        let asked = serde_json::json!({ "code": code, "name": "Pixel 9" }).to_string();
        let reply = ask(&here, "POST", "/api/pair", &[], &asked);
        assert_eq!(reply.status, "200 OK");
        assert_eq!(body(&reply)["name"], "Pixel 9");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn wrong_codes_from_the_app_count_towards_the_tries() {
        let here = here("api-tries");
        let code = new_code(&here.dir).unwrap();
        let wrong = serde_json::json!({ "code": "ZZZZ-ZZZZ", "name": "x" }).to_string();
        for _ in 1..PAIR_TRIES {
            let reply = ask(&here, "POST", "/api/pair", &[], &wrong);
            assert_eq!(reply.status, "403 Forbidden");
            assert_eq!(body(&reply)["error"], "Wrong code.");
        }
        // The last try on the page: one count for both.
        let reply = ask(&here, "POST", "/pair", &[], "code=ZZZZ-ZZZZ&name=x");
        assert_eq!(reply.status, "403 Forbidden");
        let right = serde_json::json!({ "code": code, "name": "x" }).to_string();
        let reply = ask(&here, "POST", "/api/pair", &[], &right);
        assert_eq!(reply.status, "403 Forbidden");
        assert_eq!(body(&reply)["error"], CODE_EXPIRED);
        assert!(load_devices(&here.dir).is_empty());
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn plain_http_outside_a_vpn_is_warned_about() {
        let at = |ip: &str| SocketAddr::new(ip.parse().unwrap(), PORT);
        assert!(cleartext_warning(at("127.0.0.1")).is_none());
        assert!(cleartext_warning(at("100.64.1.2")).is_none());
        assert!(cleartext_warning(at("::1")).is_none());
        assert!(cleartext_warning(at("0.0.0.0")).is_some());
        assert!(cleartext_warning(at("192.168.1.20")).is_some());
        assert!(cleartext_warning(at("100.128.0.1")).is_some());
    }

    #[test]
    fn a_trickling_client_loses_its_connection_at_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(b"GET / HTTP/1.1\r\nX").unwrap();
            // A byte now and then, then silence: both must end at the deadline.
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(100));
                if stream.write_all(b"X").is_err() {
                    return;
                }
            }
            std::thread::sleep(Duration::from_secs(3));
        });
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(Timed::new(stream));
        let started = std::time::Instant::now();
        let read = read_request_within(&mut reader, Duration::from_millis(400), |_| None);
        assert!(read.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        drop(reader);
        client.join().unwrap();
    }

    /// The same deadline on the apps' TLS port, where the handshake and
    /// each TLS record take many reads: a byte now and then must not
    /// stretch it read by read.
    #[test]
    fn a_trickling_tls_client_loses_its_connection_at_the_deadline() {
        let dir = crate::testdir::root().join("remote-tls-trickle");
        let identity = crate::remote_tls::load_or_create(&dir).unwrap();
        let config = crate::remote_tls::server_config(&identity).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            // A handshake record of 200 bytes, sent a byte at a time.
            stream.write_all(&[0x16, 0x03, 0x01, 0x00, 0xc8]).unwrap();
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if stream.write_all(&[0]).is_err() {
                    return;
                }
            }
        });
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let connection = rustls::ServerConnection::new(config).unwrap();
        let mut reader = BufReader::new(rustls::StreamOwned::new(connection, Timed::new(stream)));
        let started = std::time::Instant::now();
        let read = read_request_within(&mut reader, Duration::from_millis(400), |_| None);
        assert!(read.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        drop(reader);
        client.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The deadline covers the body too: a head sent whole and a body a
    /// byte at a time must not hold the connection.
    #[test]
    fn a_trickling_body_loses_its_connection_at_the_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .write_all(b"POST /pair HTTP/1.1\r\nContent-Length: 100\r\n\r\n")
                .unwrap();
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if stream.write_all(b"a").is_err() {
                    return;
                }
            }
        });
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(Timed::new(stream));
        let started = std::time::Instant::now();
        let read = read_request_within(&mut reader, Duration::from_millis(400), |_| None);
        assert!(read.is_err());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
        drop(reader);
        client.join().unwrap();
    }

    /// A recording to dictate is large and comes over a phone's link: it
    /// has the time `large` gives it, not the head's.
    #[test]
    fn a_recording_has_longer_than_a_head() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let size = MAX_BODY + 4;
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            let head = format!("POST /api/dictate HTTP/1.1\r\nContent-Length: {size}\r\n\r\n");
            stream.write_all(head.as_bytes()).unwrap();
            for _ in 0..4 {
                std::thread::sleep(Duration::from_millis(250));
                stream.write_all(&vec![1; size / 4]).unwrap();
            }
        });
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(Timed::new(stream));
        let request = read_request_within(&mut reader, Duration::from_millis(400), |_| {
            Some(Duration::from_secs(5))
        })
        .unwrap()
        .unwrap();
        assert_eq!(request.body.len(), size);
        assert_eq!(
            reader.get_ref().tcp().read_timeout().unwrap(),
            Some(Duration::from_secs(30))
        );
        client.join().unwrap();
    }

    #[test]
    fn a_whole_request_is_read_and_the_timeout_put_back() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .write_all(b"POST /x?a=1 HTTP/1.1\r\nContent-Length: 2\r\n\r\nhi")
                .unwrap();
        });
        let (stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let mut reader = BufReader::new(Timed::new(stream));
        let request = read_request_within(&mut reader, Duration::from_secs(5), |_| None)
            .unwrap()
            .unwrap();
        assert_eq!(request.path, "/x");
        assert_eq!(request.body, b"hi");
        assert_eq!(
            reader.get_ref().tcp().read_timeout().unwrap(),
            Some(Duration::from_secs(30))
        );
        client.join().unwrap();
    }

    /// One address gets its share of the connections, not all of them:
    /// the measured case was 64 idle connections from one address and the
    /// 65th, anyone's, closed unanswered.
    #[test]
    fn one_address_takes_only_its_share() {
        static BUDGET: Budget = Budget::new(4, 2);
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let first = BUDGET.take(ip("192.168.1.66")).unwrap();
        let _second = BUDGET.take(ip("192.168.1.66")).unwrap();
        assert!(BUDGET.take(ip("192.168.1.66")).is_none());
        assert!(BUDGET.take(ip("::ffff:192.168.1.66")).is_none());
        let _phone = BUDGET.take(ip("100.64.1.2")).unwrap();
        let _page = BUDGET.take(ip("127.0.0.1")).unwrap();
        // Full in all.
        assert!(BUDGET.take(ip("100.64.1.3")).is_none());
        drop(first);
        assert!(BUDGET.take(ip("192.168.1.66")).is_some());
    }

    /// An IPv6 host makes up addresses in its /64: they count as one.
    #[test]
    fn an_ipv6_network_counts_as_one_address() {
        static BUDGET: Budget = Budget::new(8, 2);
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();
        let _a = BUDGET.take(ip("2001:db8:1:2::1")).unwrap();
        let _b = BUDGET.take(ip("2001:db8:1:2:aaaa:bbbb:cccc:dddd")).unwrap();
        assert!(BUDGET.take(ip("2001:db8:1:2:1234::9")).is_none());
        let other = BUDGET.take(ip("2001:db8:1:3::1"));
        assert!(other.is_some());
        assert_eq!(BUDGET.open(), 3);
    }

    /// A session as `/api/state` lists it, its agent `since` seconds in its state.
    fn listed(name: &str, state: &str, since: u64) -> serde_json::Value {
        let pane = serde_json::json!({
            "pane": 0, "program": "claude", "workspace": 1, "dir": "imkr", "state": state,
            "since": since, "title": "", "rect": {"x": 0, "y": 0, "w": 80, "h": 24}, "notes": 0,
            "tail": "the agent's last lines", "meta": "opus · 12k",
        });
        // A shell beside it: its age stays 0.
        let shell = serde_json::json!({
            "pane": 1, "program": "sh", "workspace": 1, "dir": "imkr", "state": "", "since": 0,
            "title": "", "rect": {"x": 80, "y": 0, "w": 80, "h": 24}, "notes": 0,
        });
        serde_json::json!({
            "name": name, "panes": 2, "windows": 1, "by": "", "keeper": false, "questions": 0,
            "agents": {state: 1}, "agent_panes": [pane.clone()], "all_panes": [pane, shell],
        })
    }

    fn listing(
        sessions: Vec<serde_json::Value>,
        there: Vec<serde_json::Value>,
    ) -> serde_json::Value {
        serde_json::json!({
            "machine": "proofbox", "version": "0.21.0", "device": null, "sessions": sessions,
            "hosts": [{"host": "laptop", "sessions": there}],
        })
    }

    /// Of the state the live stream sends what the apps read: not the
    /// agents' last lines or tokens, which change all the time.
    #[test]
    fn the_live_state_has_what_the_apps_read() {
        let mut old = listed("old", "idle", 5);
        old["all_panes"] = serde_json::json!([]);
        let lean = lean(&listing(vec![listed("a", "working", 3)], vec![old]));
        let a = &lean["sessions"][0];
        assert_eq!(a["name"], "a");
        assert!(
            a.get("agent_panes").is_none() && a.get("agents").is_none(),
            "{a}"
        );
        let pane = &a["all_panes"][0];
        assert_eq!(pane["state"], "working");
        assert_eq!(pane["since"], 3);
        assert_eq!(pane["rect"]["w"], 80);
        assert!(
            pane.get("tail").is_none() && pane.get("meta").is_none(),
            "{pane}"
        );
        // Waiting in the background: working with the flag, which apps
        // from before do not read (Bug #1804).
        let mut waits = listed("w", "working", 3);
        waits["all_panes"][0]["background"] = true.into();
        let waits = super::lean(&listing(vec![waits], vec![]));
        assert_eq!(waits["sessions"][0]["all_panes"][0]["background"], true);
        assert_eq!(waits["sessions"][0]["all_panes"][0]["state"], "working");
        // An older imkr there: its agents' panes are all there is.
        let old = &lean["hosts"][0]["sessions"][0];
        assert_eq!(old["agent_panes"][0]["state"], "idle", "{old}");
        assert!(old.get("all_panes").is_none(), "{old}");
        assert_eq!(lean["machine"], "proofbox");
        assert_eq!(lean["hosts"][0]["host"], "laptop");
    }

    /// Ages counting on are no change; an age begun anew, another state or a
    /// session more is. A change gives every session the device has as it
    /// is now by its name alone.
    #[test]
    fn only_a_change_goes_to_the_device_and_only_what_changed() {
        let sent = lean(&listing(
            vec![listed("a", "working", 10), listed("b", "idle", 100)],
            vec![listed("c", "done", 50)],
        ));
        let older = lean(&listing(
            vec![listed("a", "working", 40), listed("b", "idle", 130)],
            vec![listed("c", "done", 80)],
        ));
        assert_eq!(state_change(&sent, &older, 30), None);
        // Rounded at both ends: a second short is still the same age.
        let rounded = lean(&listing(
            vec![listed("a", "working", 39), listed("b", "idle", 129)],
            vec![listed("c", "done", 79)],
        ));
        assert_eq!(state_change(&sent, &rounded, 30), None);
        // Begun anew in the same state: the age has to be sent.
        let anew = lean(&listing(
            vec![listed("a", "working", 40), listed("b", "idle", 2)],
            vec![listed("c", "done", 80)],
        ));
        let change = state_change(&sent, &anew, 30).expect("an age begun anew");
        assert_eq!(change["sessions"][0], "a");
        assert_eq!(change["sessions"][1]["all_panes"][0]["since"], 2);
        assert_eq!(change["hosts"][0]["sessions"][0], "c");
        // Another state there, a new session here, in its place.
        let moved = lean(&listing(
            vec![
                listed("a", "working", 40),
                listed("aa", "working", 0),
                listed("b", "idle", 130),
            ],
            vec![listed("c", "blocked", 0)],
        ));
        let change = state_change(&sent, &moved, 30).expect("changed");
        assert_eq!(change["sessions"][0], "a");
        assert_eq!(change["sessions"][1]["name"], "aa");
        assert_eq!(change["sessions"][2], "b");
        assert_eq!(
            change["hosts"][0]["sessions"][0]["all_panes"][0]["state"],
            "blocked"
        );
        assert_eq!(change["machine"], "proofbox");
        // A session gone: the list without it.
        let gone = lean(&listing(
            vec![listed("b", "idle", 130)],
            vec![listed("c", "done", 80)],
        ));
        let change = state_change(&sent, &gone, 30).expect("one gone");
        assert_eq!(change["sessions"], serde_json::json!(["b"]));
    }

    /// Two sessions of one name: neither is given by its name, which would
    /// not say which.
    #[test]
    fn a_name_twice_goes_whole() {
        let sent = lean(&listing(
            vec![
                listed("a", "idle", 1),
                listed("a", "idle", 1),
                listed("b", "idle", 1),
            ],
            vec![],
        ));
        let mut now = sent.clone();
        now["sessions"][2] =
            lean(&listing(vec![listed("b", "done", 0)], vec![]))["sessions"][0].clone();
        let change = state_change(&sent, &now, 0).expect("b changed");
        assert_eq!(change["sessions"][0]["name"], "a");
        assert_eq!(change["sessions"][1]["name"], "a");
        assert_eq!(change["sessions"][2]["all_panes"][0]["state"], "done");
    }

    /// However many streams wait, the state is built once per period; a
    /// state built for streams that ended long ago is not handed out.
    #[test]
    fn the_live_state_is_built_once_for_every_stream() {
        static BUILT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let build = || {
            let n = BUILT.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            std::thread::sleep(Duration::from_millis(20));
            serde_json::json!({ "built": n })
        };
        let shared = std::sync::Arc::new(LiveState::new(Duration::from_millis(300)));
        let streams: Vec<_> = (0..4)
            .map(|_| {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let (first, a) = shared.after(0, build);
                    let (second, b) = shared.after(first, build);
                    (first, a, second, b)
                })
            })
            .collect();
        let seen: Vec<_> = streams.into_iter().map(|s| s.join().unwrap()).collect();
        assert_eq!(
            BUILT.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "{seen:?}"
        );
        for (first, a, second, b) in &seen {
            assert_eq!((*first, a["built"].as_u64()), (1, Some(1)));
            assert_eq!((*second, b["built"].as_u64()), (2, Some(2)));
        }
        std::thread::sleep(Duration::from_millis(350));
        let (_, late) = shared.after(0, build);
        assert_eq!(late["built"], 3, "a stream long after gets a new state");
    }

    static LIVE_SHOWN: std::sync::Mutex<Option<serde_json::Value>> = std::sync::Mutex::new(None);

    /// The live stream: the whole state first, a change only when there is
    /// one, then it ends when the device goes.
    #[test]
    fn the_state_streams_to_a_paired_device() {
        let mut here = here("state-live");
        here.state = |_| LIVE_SHOWN.lock_ok().clone().unwrap_or_default();
        let token = "e".repeat(64);
        with_device(&here, "phone", &token);
        *LIVE_SHOWN.lock_ok() = Some(listing(vec![listed("a", "working", 1)], vec![]));
        let request = HttpRequest {
            peer: "100.64.0.9".into(),
            method: "GET".into(),
            path: "/api/state/live".into(),
            query: HashMap::new(),
            headers: [("authorization".to_owned(), format!("Bearer {token}"))].into(),
            body: Vec::new(),
        };
        let shared = LiveState::new(Duration::from_millis(5));
        let looks = std::cell::Cell::new(0);
        let mut out = Vec::new();
        let open = || {
            looks.set(looks.get() + 1);
            if looks.get() == 4 {
                *LIVE_SHOWN.lock_ok() = Some(listing(vec![listed("a", "done", 0)], vec![]));
            }
            looks.get() < 8
        };
        state_live(&here, &request, &mut out, open, &shared).unwrap();
        let out = String::from_utf8(out).unwrap();
        let (head, events) = out.split_once("\r\n\r\n").unwrap();
        assert!(
            head.starts_with("HTTP/1.1 200 OK") && head.contains("text/event-stream"),
            "{head}"
        );
        let events: Vec<&str> = events.split_terminator("\n\n").collect();
        assert_eq!(events.len(), 2, "{events:?}");
        let state: serde_json::Value =
            serde_json::from_str(events[0].strip_prefix("event: state\ndata: ").unwrap()).unwrap();
        assert_eq!(state["device"], "phone");
        assert_eq!(state["sessions"][0]["all_panes"][0]["state"], "working");
        assert!(state["sessions"][0]["all_panes"][0].get("tail").is_none());
        let change: serde_json::Value =
            serde_json::from_str(events[1].strip_prefix("event: change\ndata: ").unwrap()).unwrap();
        assert_eq!(change["sessions"][0]["all_panes"][0]["state"], "done");
        // A device forgotten, or one never paired, gets nothing of it.
        save_devices(&here.dir, &[]).unwrap();
        let mut out = Vec::new();
        state_live(&here, &request, &mut out, || true, &shared).unwrap();
        assert!(String::from_utf8(out).unwrap().starts_with("HTTP/1.1 401"));
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// A paired device's live connection moves to `STREAMS`, giving its
    /// place among the connections back; anyone else's stays where it is.
    #[test]
    fn a_paired_stream_leaves_the_connections_budget() {
        static GENERAL: Budget = Budget::new(4, 4);
        let here = here("streams-budget");
        with_device(&here, "phone", &"f".repeat(64));
        let ip: IpAddr = "100.64.1.2".parse().unwrap();
        let request = |path: &str, token: &str| HttpRequest {
            peer: ip.to_string(),
            method: "GET".into(),
            path: path.into(),
            query: HashMap::new(),
            headers: [("authorization".to_owned(), format!("Bearer {token}"))].into(),
            body: Vec::new(),
        };
        let streams_before = STREAMS.open();
        for path in [
            "/api/events",
            "/api/watch",
            "/api/conversation/live",
            "/api/state/live",
            "/ws",
        ] {
            let place = GENERAL.take(ip).unwrap();
            let place = place_for(place, &request(path, &"f".repeat(64)), &here.dir).unwrap();
            assert!(std::ptr::eq(place.budget, &raw const STREAMS), "{path}");
            assert_eq!(GENERAL.open(), 0, "{path}");
            assert_eq!(STREAMS.open(), streams_before + 1, "{path}");
        }
        for (path, token) in [
            ("/api/events", "0".repeat(64)),
            ("/api/state", "f".repeat(64)),
        ] {
            let place = GENERAL.take(ip).unwrap();
            let place = place_for(place, &request(path, &token), &here.dir).unwrap();
            assert!(std::ptr::eq(place.budget, &raw const GENERAL), "{path}");
        }
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn no_more_connections_than_slots() {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let first = Slot::take(&COUNT, 2).unwrap();
        let _second = Slot::take(&COUNT, 2).unwrap();
        assert!(Slot::take(&COUNT, 2).is_none());
        drop(first);
        assert!(Slot::take(&COUNT, 2).is_some());
    }

    #[test]
    fn a_closed_firewall_is_pointed_out() {
        let addr: SocketAddr = "100.64.1.2:4657".parse().unwrap();
        let on = "ENABLED=yes\n";
        let other = "-A ufw-user-input -p tcp --dport 22 -j ACCEPT\n";
        let open = "-A ufw-user-input -i wt0 -p tcp --dport 4657 -j ACCEPT\n";
        let hint = ufw_hint(on, other, addr, Some("wt0")).unwrap();
        assert!(hint.contains("sudo ufw allow in on wt0 to any port 4657 proto tcp"));
        assert_eq!(ufw_hint(on, open, addr, Some("wt0")), None);
        assert_eq!(ufw_hint("ENABLED=no\n", other, addr, None), None);
        let local: SocketAddr = "127.0.0.1:4657".parse().unwrap();
        assert_eq!(ufw_hint(on, other, local, None), None);
    }

    #[test]
    fn queries_are_decoded() {
        let q = parse_query("session=my%20work&pane=3&code=ABCD-EFGH&x=a+b&bad=%zz&end=%4");
        assert_eq!(q["session"], "my work");
        assert_eq!(q["pane"], "3");
        assert_eq!(q["code"], "ABCD-EFGH");
        assert_eq!(q["x"], "a b");
        assert_eq!(q["bad"], "%zz");
        assert_eq!(q["end"], "%4");
    }

    #[test]
    fn qr_codes_are_square_and_framed() {
        let lines = qr_lines("http://100.64.56.232:4657/pair?code=ABCD-EFGH").unwrap();
        let cells = |line: &str| line.matches('▀').count();
        let width = cells(&lines[0]);
        // Two rows per line, and a light frame around the code.
        assert_eq!(lines.len(), width.div_ceil(2));
        assert!(lines.iter().all(|l| cells(l) == width));
        assert!(lines[0].starts_with("\x1b[97;107m▀"));
    }

    #[test]
    fn codes_match_loosely() {
        assert!(same_code("ABCD-EFGH", "abcdefgh"));
        assert!(same_code("ABCD-EFGH", " abcd efgh "));
        assert!(!same_code("ABCD-EFGH", "ABCD-EFGJ"));
    }

    #[test]
    fn keys_and_read_need_a_paired_device() {
        let here = here("keys-read-guest");
        for path in ["/api/keys", "/api/read"] {
            let reply = ask(&here, "POST", path, &[], r#"{"session":"work","pane":0}"#);
            assert_eq!(reply.status, "401 Unauthorized", "{path}");
        }
        for path in ["/api/conversation", "/api/conversation/live"] {
            let reply = ask(&here, "GET", path, &[], "");
            assert_eq!(reply.status, "401 Unauthorized", "{path}");
        }
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// What is typed in a conversation is marked as such on the way to
    /// another machine too; an older app, and the terminal, do not say so.
    #[test]
    fn another_machine_hears_that_no_dialog_is_seen() {
        let marked = |body: &str| {
            let send: Send = serde_json::from_str(body).unwrap();
            let keys: TypeKeys = serde_json::from_str(body).unwrap();
            [
                send_there(&send, "4", "me").contains(&"--no-dialog"),
                keys_there(&keys, "4", "enter", "me").contains(&"--no-dialog"),
            ]
        };
        let talk = r#"{"session":"work","pane":4,"text":"yes","keys":["enter"],"no_dialog":true}"#;
        assert_eq!(marked(talk), [true; 2]);
        let old = r#"{"session":"work","pane":4,"text":"yes","keys":["enter"]}"#;
        assert_eq!(marked(old), [false; 2]);
    }

    #[test]
    fn later_and_notes_need_a_paired_device() {
        let here = here("later-notes-guest");
        for (path, body) in [
            ("/api/later", r#"{"session":"work","set":true}"#),
            ("/api/notes", r#"{"session":"work","pane":0}"#),
        ] {
            let reply = ask(&here, "POST", path, &[], body);
            assert_eq!(reply.status, "401 Unauthorized", "{path}");
        }
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// What is not a mark or an edit is refused before a session or ssh is
    /// asked; a machine that is not one of those here never gets the call.
    #[test]
    fn later_and_notes_check_what_they_are_asked() {
        let here = here("later-notes-check");
        let token = "ce".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let asked = |path: &str, body: &str| ask(&here, "POST", path, &auth, body);
        for (path, body) in [
            ("/api/later", r#"{"session":"work"}"#),
            ("/api/later", r#"{"session":"work","set":"yes"}"#),
            ("/api/notes", r#"{"session":"work"}"#),
            (
                "/api/notes",
                r#"{"session":"work","pane":0,"edit":{"op":"send","index":0}}"#,
            ),
            (
                "/api/notes",
                r#"{"session":"work","pane":0,"edit":{"op":"burn","text":"x"}}"#,
            ),
        ] {
            assert_eq!(asked(path, body).status, "400 Bad Request", "{body}");
        }
        for (path, body) in [
            ("/api/later", r#"{"session":"no/such","set":true}"#),
            ("/api/notes", r#"{"session":"no/such","pane":0}"#),
            (
                "/api/later",
                r#"{"host":"nowhere","session":"work","set":false}"#,
            ),
            (
                "/api/notes",
                r#"{"host":"nowhere","session":"work","pane":0,"edit":{"op":"add","text":"x"}}"#,
            ),
        ] {
            let reply = asked(path, body);
            assert_eq!(reply.status, "409 Conflict", "{body}");
        }
        let elsewhere = asked(
            "/api/later",
            r#"{"host":"nowhere","session":"work","set":true}"#,
        );
        assert!(
            body_text(&elsewhere).contains("nowhere is not one of the machines here"),
            "{}",
            body_text(&elsewhere)
        );
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn sessions_windows_and_panes_need_a_paired_device() {
        let here = here("start-close-guest");
        for (path, body) in [
            ("/api/dirs", r#"{"dir":"~"}"#),
            ("/api/start", r#"{"dir":"~"}"#),
            ("/api/split", r#"{"session":"work","pane":0,"how":"below"}"#),
            ("/api/close", r#"{"session":"work","close":"session"}"#),
        ] {
            let reply = ask(&here, "POST", path, &[], body);
            assert_eq!(reply.status, "401 Unauthorized", "{path}");
        }
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// A folder is a plain path, never shell text, here and on the way to
    /// another machine; what names no pane, window or session closes
    /// nothing. All refused before a session or ssh is asked.
    #[test]
    fn starting_and_closing_check_what_they_are_asked() {
        let here = here("start-close-check");
        let token = "cf".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let asked = |path: &str, body: &str| ask(&here, "POST", path, &auth, body);
        for (path, body) in [
            ("/api/start", r#"{"dir":"/tmp/x; rm -rf ~"}"#),
            ("/api/start", r#"{"host":"laptop","dir":"/tmp/$(id)"}"#),
            ("/api/start", r#"{"host":"laptop","dir":"~/a`id`"}"#),
            (
                "/api/start",
                r#"{"dir":"/tmp/a
b"}"#,
            ),
            ("/api/start", r#"{"dir":"tmp/relative"}"#),
            ("/api/start", r#"{"dir":"~root/x"}"#),
            ("/api/start", r#"{"dir":"/tmp","name":"no such/name"}"#),
            (
                "/api/start",
                r#"{"dir":"/tmp","shell":true,"message":"ls"}"#,
            ),
            ("/api/start", r#"{"name":"x"}"#),
            ("/api/dirs", r#"{"host":"laptop","dir":"/srv/$HOME"}"#),
            ("/api/dirs", r#"{"dir":"../up"}"#),
            (
                "/api/split",
                r#"{"session":"work","pane":0,"how":"diagonal"}"#,
            ),
            ("/api/split", r#"{"session":"work","how":"below"}"#),
            ("/api/close", r#"{"session":"work"}"#),
            ("/api/close", r#"{"session":"work","close":"pane"}"#),
            (
                "/api/close",
                r#"{"session":"work","close":"session","pane":3}"#,
            ),
            (
                "/api/close",
                r#"{"session":"work","close":"window","pane":3}"#,
            ),
            ("/api/close", r#"{"session":"work","close":"everything"}"#),
        ] {
            let reply = asked(path, body);
            assert_eq!(reply.status, "400 Bad Request", "{path} {body}");
        }
        for (path, body) in [
            ("/api/start", r#"{"host":"nowhere","dir":"~/x"}"#),
            ("/api/dirs", r#"{"host":"nowhere","dir":"~"}"#),
            (
                "/api/split",
                r#"{"session":"no/such","pane":0,"how":"beside"}"#,
            ),
            (
                "/api/split",
                r#"{"host":"nowhere","session":"work","pane":0,"how":"window"}"#,
            ),
            ("/api/close", r#"{"session":"no/such","close":"session"}"#),
            (
                "/api/close",
                r#"{"session":"nosuch","close":"pane","pane":1}"#,
            ),
            (
                "/api/close",
                r#"{"host":"nowhere","session":"work","close":"window","window":2}"#,
            ),
        ] {
            let reply = asked(path, body);
            assert_eq!(reply.status, "409 Conflict", "{path} {body}");
        }
        let elsewhere = asked("/api/start", r#"{"host":"nowhere","dir":"~/x"}"#);
        assert!(
            body_text(&elsewhere).contains("nowhere is not one of the machines here"),
            "{}",
            body_text(&elsewhere)
        );
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn a_folder_is_a_plain_path() {
        for dir in [
            "/",
            "~",
            "~/Development/imkr",
            "/srv/my code/x-1_2.3",
            "/tmp/ä",
        ] {
            assert_eq!(plain_dir(dir), Ok(()), "{dir}");
        }
        for dir in [
            "", "x", "./x", "../x", "~x", "/a/~/b", "/a;b", "/a|b", "/a&b", "/a$b", "/a`b`",
            "/a'b", "/a\"b", "/a\\b", "/a(b)", "/a*", "/a?", "/a[1]", "/a{b}", "/a<b", "/a>b",
            "/a!b", "/a#b", "/a\nb", "/a\tb",
        ] {
            assert!(plain_dir(dir).is_err(), "{dir:?}");
        }
    }

    /// An imkr from before `later` and `notepad` answers with its whole
    /// help; the app is told in one line that it is too old instead.
    #[test]
    fn an_older_imkr_there_is_named_too_old() {
        let old = anyhow::anyhow!("ssh laptop: unknown arguments: -s work later\n\nimkr …");
        let said = format!("{:#}", older_there("laptop", old));
        assert_eq!(
            said,
            "the imkr on laptop is too old for this: update it there"
        );
        let other = format!("{:#}", older_there("laptop", anyhow::anyhow!("no pane 3")));
        assert_eq!(other, "no pane 3");
    }

    #[test]
    fn keys_are_checked_before_anything_is_typed() {
        let here = here("keys-check");
        let token = "cd".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let keys = |body: &str| ask(&here, "POST", "/api/keys", &auth, body);
        // Unknown names, also for another machine: refused here, so
        // nothing but a known key name ever reaches ssh.
        for body in [
            r#"{"session":"work","pane":0,"keys":["ctrl-x"]}"#,
            r#"{"host":"laptop","session":"work","pane":0,"keys":["esc","--help"]}"#,
            r#"{"session":"work","pane":0,"keys":["up,down"]}"#,
        ] {
            let reply = keys(body);
            assert_eq!(reply.status, "400 Bad Request", "{body}");
            assert!(body_text(&reply).contains("is no key imkr types"), "{body}");
        }
        let reply = keys(r#"{"session":"work","pane":0,"keys":[]}"#);
        assert_eq!(reply.status, "400 Bad Request");
        let reply = keys(r#"{"session":"work","keys":["esc"]}"#);
        assert_eq!(reply.status, "400 Bad Request");
        // A known key for a session that does not exist gets past the check.
        let reply = keys(r#"{"session":"no/such","pane":0,"keys":["ctrl-c","esc"]}"#);
        assert_eq!(reply.status, "409 Conflict");
        // Backspace, the phone typing straight into a pane, is a known key too.
        let reply = keys(r#"{"session":"no/such","pane":0,"keys":["backspace"]}"#);
        assert_eq!(reply.status, "409 Conflict");
        // Ctrl-L, the app's Clear key, as well.
        let reply = keys(r#"{"session":"no/such","pane":0,"keys":["ctrl-l"]}"#);
        assert_eq!(reply.status, "409 Conflict");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn scrolling_wants_a_session_a_pane_and_lines() {
        let here = here("scroll-check");
        let token = "ab".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let scroll = |body: &str| ask(&here, "POST", "/api/scroll", &auth, body);
        for body in [
            r#"{"session":"work","pane":0}"#,
            r#"{"session":"work","lines":3}"#,
            r#"{"session":"work","pane":0,"lines":"3; rm"}"#,
        ] {
            assert_eq!(scroll(body).status, "400 Bad Request", "{body}");
        }
        let reply = scroll(r#"{"session":"no/such","pane":0,"lines":-3}"#);
        assert_eq!(reply.status, "409 Conflict");
        // Not paired: nothing.
        let reply = ask(
            &here,
            "POST",
            "/api/scroll",
            &[],
            r#"{"session":"work","pane":0,"lines":3}"#,
        );
        assert_eq!(reply.status, "401 Unauthorized");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// Another machine's `imkr read --styled`: its JSON, or from an imkr
    /// that ignores the option the text, also text that parses as JSON.
    #[test]
    fn a_read_from_another_machine_is_styled_only_when_it_says_so() {
        let styled = r#"{"styles":[[[0,3,1,null,0]]],"text":"red"}"#;
        assert_eq!(
            styled_or_text(true, &format!("{styled}\n")),
            serde_json::from_str::<serde_json::Value>(styled).unwrap()
        );
        for plain in ["$ ls\n", "42\n", "{\"text\":\"a\"}\n"] {
            assert_eq!(
                styled_or_text(true, plain),
                serde_json::json!({ "text": plain.trim_end() }),
                "{plain}"
            );
        }
        assert_eq!(
            styled_or_text(false, &format!("{styled}\n")),
            serde_json::json!({ "text": styled })
        );
    }

    #[test]
    fn reading_wants_a_session_and_a_pane() {
        let here = here("read-check");
        let token = "ef".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let auth = [("authorization", bearer.as_str())];
        let reply = ask(&here, "POST", "/api/read", &auth, r#"{"session":"work"}"#);
        assert_eq!(reply.status, "400 Bad Request");
        let reply = ask(
            &here,
            "POST",
            "/api/read",
            &auth,
            r#"{"session":"no/such","pane":1}"#,
        );
        assert_eq!(reply.status, "409 Conflict");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn an_app_paired_before_tls_learns_the_port_and_certificate() {
        let mut here = here("api-tls");
        let token = "cd".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let offer = |ip: [u8; 4], same_ip| TlsOffer {
            app_address: SocketAddr::new(IpAddr::from(ip), 4658),
            same_ip,
        };
        here.tls = Some((offer([100, 64, 1, 2], true), "ab".repeat(32)));
        let asked = ask(&here, "GET", "/api/tls", &[("authorization", &bearer)], "");
        assert_eq!(asked.status, "200 OK");
        assert_eq!(
            body(&asked),
            serde_json::json!({ "host": null, "port": 4658, "fingerprint": "ab".repeat(32) })
        );
        // Listening on a LAN address only: the app is told where.
        here.tls = Some((offer([192, 168, 1, 20], false), "ab".repeat(32)));
        let asked = ask(&here, "GET", "/api/tls", &[("authorization", &bearer)], "");
        assert_eq!(body(&asked)["host"], "192.168.1.20");
        // Only a paired device is told anything.
        let stranger = ask(&here, "GET", "/api/tls", &[], "");
        assert_eq!(stranger.status, "401 Unauthorized");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn the_tls_port_serves_only_the_apps_api() {
        let here = here("tls-only-api");
        let token = "ef".repeat(32);
        with_device(&here, "phone", &token);
        let bearer = format!("Bearer {token}");
        let request = |path: &str| HttpRequest {
            peer: "192.168.1.30".into(),
            method: "GET".into(),
            path: path.into(),
            query: HashMap::new(),
            headers: [("authorization".to_owned(), bearer.clone())].into(),
            body: Vec::new(),
        };
        let state = route_tls(&here, &request("/api/state"));
        assert_eq!(state.status, "200 OK");
        assert_eq!(body(&state)["device"], "phone");
        for path in ["/", "/pair", "/ws", "/xterm.js", "/contact/join"] {
            assert_eq!(
                route_tls(&here, &request(path)).status,
                "404 Not Found",
                "{path}"
            );
        }
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    /// Other people's imkrs are answered over TLS only, never a browser.
    #[test]
    fn contacts_come_in_over_tls_only() {
        let here = here("contact-plain");
        let json = [("content-type", "application/json")];
        for path in ["/contact/join", "/contact/message"] {
            let reply = ask(&here, "POST", path, &json, r#"{"text":"hi"}"#);
            assert_eq!(reply.status, "426 Upgrade Required", "{path}");
            assert!(body(&reply)["error"].to_string().contains("imkr update"));
        }
        let session = crate::channel::Session::for_test();
        let request = |path: &str, headers: &[(&str, &str)]| HttpRequest {
            peer: "192.168.1.30".into(),
            method: "POST".into(),
            path: path.into(),
            query: HashMap::new(),
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: Vec::new(),
        };
        let browser = [json[0], ("origin", "https://evil.example")];
        let reply = route_contact(&request("/contact/message", &browser), &session);
        assert_eq!(body(&reply)["error"], "only for imkr");
        // An imkr without a token.
        let reply = route_contact(&request("/contact/message", &json), &session);
        assert_eq!(body(&reply)["error"], "no token");
        let reply = route_contact(&request("/contact/else", &json), &session);
        assert_eq!(reply.status, "404 Not Found");
        let _ = std::fs::remove_dir_all(&here.dir);
    }

    #[test]
    fn plain_http_on_the_tls_port_is_told_why() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .write_all(b"GET /api/state HTTP/1.1\r\n\r\n")
            .unwrap();
        let (stream, _) = listener.accept().unwrap();
        assert!(crate::channel::speaks_plain(&stream).unwrap());
        assert!(refuse_plain(stream).is_err(), "for the log");
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 426 "), "{answer}");
        assert!(answer.contains("TLS only"), "{answer}");
    }

    #[test]
    fn the_plain_page_stays_on_this_machine_and_in_the_vpn() {
        let at = |ip: &str| SocketAddr::new(ip.parse().unwrap(), PORT);
        for private in ["127.0.0.1", "::1", "100.64.1.2"] {
            assert_eq!(page_addr(at(private), false), at(private));
            assert_eq!(page_moved(at(private), at(private)), None);
        }
        for open in ["192.168.1.20", "100.128.0.1", "8.8.8.8", "fd00::1"] {
            assert_eq!(page_addr(at(open), false), at("127.0.0.1"), "{open}");
            assert_eq!(page_addr(at(open), true), at(open), "opted in");
        }
        let everywhere = page_addr(at("0.0.0.0"), false);
        assert!(stays_private(everywhere.ip()), "{everywhere}");
        let said = page_moved(at("192.168.1.20"), at("127.0.0.1")).unwrap();
        for way_out in ["tailscale serve 4657", "remote_plain_page = true"] {
            assert!(said.contains(way_out), "{said}");
        }
    }

    #[test]
    fn the_pairing_link_carries_the_tls_port_and_fingerprint() {
        let page = SocketAddr::new(IpAddr::from([100, 64, 1, 2]), PORT);
        let tls = SocketAddr::new(IpAddr::from([192, 168, 1, 20]), 4658);
        let fingerprint = "0f".repeat(32);
        assert_eq!(
            pair_url(page, "ABCD-EFGH", Some((tls, &fingerprint))),
            format!(
                "http://100.64.1.2:4657/pair?code=ABCD-EFGH&tls=192.168.1.20:4658&fp={fingerprint}"
            )
        );
        assert_eq!(
            pair_url(page, "ABCD-EFGH", None),
            "http://100.64.1.2:4657/pair?code=ABCD-EFGH"
        );
    }

    #[test]
    fn the_tls_port_follows_the_page_unless_set() {
        let page = SocketAddr::new(IpAddr::from([100, 64, 1, 2]), PORT);
        let port = crate::remote_tls::TLS_PORT;
        assert_eq!(port, 4658);
        assert_eq!(
            tls_addr_from(page, None).unwrap(),
            SocketAddr::new(page.ip(), port)
        );
        assert_eq!(tls_addr_from(page, Some(" ")).unwrap().ip(), page.ip());
        // The LAN opt-in.
        assert_eq!(
            tls_addr_from(page, Some("192.168.1.20")).unwrap(),
            SocketAddr::new(IpAddr::from([192, 168, 1, 20]), port)
        );
        assert_eq!(
            tls_addr_from(page, Some("0.0.0.0:9000")).unwrap().port(),
            9000
        );
        assert!(tls_addr_from(page, Some("wifi")).is_err());
        // Every address: the link names one a phone can reach.
        let everywhere = SocketAddr::new(IpAddr::from([0, 0, 0, 0]), port);
        let told = app_address(everywhere);
        assert!(!told.ip().is_unspecified(), "{told}");
        assert_eq!(told.port(), port);
    }

    #[test]
    fn listen_addresses_parse() {
        let addr = listen_addr(Some("100.64.1.2")).unwrap();
        assert_eq!(addr, SocketAddr::new(IpAddr::from([100, 64, 1, 2]), PORT));
        let addr = listen_addr(Some("0.0.0.0:8080")).unwrap();
        assert_eq!(addr.port(), 8080);
        assert!(listen_addr(Some("phone")).is_err());
    }

    #[test]
    fn only_own_pages_count() {
        let request = |origin: Option<&str>| HttpRequest {
            peer: String::new(),
            method: "POST".into(),
            path: "/api/send".into(),
            query: HashMap::new(),
            headers: [("host", Some("100.64.1.2:4657")), ("origin", origin)]
                .into_iter()
                .filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned())))
                .collect(),
            body: Vec::new(),
        };
        assert!(request(Some("http://100.64.1.2:4657")).same_origin());
        assert!(request(Some("https://100.64.1.2:4657/")).same_origin());
        assert!(!request(Some("https://evil.example")).same_origin());
        assert!(request(None).same_origin());
    }

    /// A WAV the way the apps send it: a header and a little silence.
    fn recording() -> Vec<u8> {
        let mut wav = b"RIFF\x2c\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80\x3e\x00\x00\x00\x7d\x00\x00\x02\x00\x10\x00data\x08\x00\x00\x00".to_vec();
        wav.extend_from_slice(&[0; 8]);
        wav
    }

    fn dictating(here: &Here, token: &str, kind: &str, body: Vec<u8>) -> Response {
        let bearer = format!("Bearer {token}");
        let request = HttpRequest {
            peer: "100.64.0.9".into(),
            method: "POST".into(),
            path: "/api/dictate".into(),
            query: HashMap::new(),
            headers: HashMap::from([
                ("authorization".to_owned(), bearer),
                ("content-type".to_owned(), kind.to_owned()),
            ]),
            body,
        };
        route(here, &request)
    }

    const PHONE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// The apps show a microphone only when the machine says so; nobody
    /// unpaired learns even that.
    #[test]
    fn the_microphone_is_offered_only_with_a_service() {
        let mut here = here("dictate-offered");
        with_device(&here, "phone", PHONE);
        let auth = format!("Bearer {PHONE}");
        let asked = |here: &Here| ask(here, "GET", "/api/dictate", &[("authorization", &auth)], "");
        assert_eq!(body(&asked(&here)), serde_json::json!({ "on": false }));
        here.dictation.url = Some("http://127.0.0.1:1/transcribe".into());
        assert_eq!(body(&asked(&here)), serde_json::json!({ "on": true }));
        let stranger = ask(&here, "GET", "/api/dictate", &[], "");
        assert_eq!(stranger.status, "401 Unauthorized");
        // Without a service, a recording gets the reason, not a guess.
        here.dictation.url = None;
        let off = dictating(&here, PHONE, "audio/wav", recording());
        assert_eq!(off.status, "404 Not Found");
        assert!(
            body_text(&off).contains("[transcribe] url"),
            "{}",
            body_text(&off)
        );
    }

    /// Both forms, through the route as the app calls it, against a fake
    /// service: the recording goes on unchanged, its text comes back.
    #[test]
    fn a_recording_comes_back_as_text_in_both_forms() {
        use crate::transcribe::{Api, tests::fake_service};
        let mut here = here("dictate-forms");
        with_device(&here, "phone", PHONE);
        for (api, path, field) in [
            (Api::Openai, "/v1/audio/transcriptions", "file"),
            (Api::WhisperService, "/transcribe", "audio"),
        ] {
            let (url, served) = fake_service(
                200,
                r#"{"text":"Der Keeper soll die Pane rebasen."}"#,
                Duration::ZERO,
            );
            here.dictation.url = Some(format!("{url}{path}"));
            here.dictation.api = api;
            let answer = dictating(&here, PHONE, "audio/wav", recording());
            assert_eq!(answer.status, "200 OK", "{}", body_text(&answer));
            assert_eq!(
                body(&answer),
                serde_json::json!({ "text": "Der Keeper soll die Pane rebasen." })
            );
            // The log says how much, never what.
            let note = answer.note.unwrap();
            assert!(note.starts_with("dictated 0 kB in "), "{note}");
            let got = served.join();
            assert_eq!(got.line.trim(), format!("POST {path} HTTP/1.1"));
            assert_eq!(got.field(field).unwrap(), recording());
        }
    }

    /// A service that fails is said as the machine's gateway failing: a
    /// 401 from it must not read as this phone being unpaired.
    #[test]
    fn a_failing_service_is_a_bad_gateway() {
        use crate::transcribe::tests::fake_service;
        let mut here = here("dictate-fails");
        with_device(&here, "phone", PHONE);
        for (status, said) in [
            (502, r#"{"detail":"CUDA out of memory"}"#),
            (401, r#"{"error":"bad key"}"#),
        ] {
            let (url, served) = fake_service(status, said, Duration::ZERO);
            here.dictation.url = Some(url);
            let answer = dictating(&here, PHONE, "audio/wav", recording());
            served.join();
            assert_eq!(answer.status, "502 Bad Gateway", "{status}");
            let text = body_text(&answer);
            assert!(text.contains(&format!("failed ({status})")), "{text}");
        }
    }

    #[test]
    fn only_a_wav_recording_is_taken() {
        let mut here = here("dictate-wav");
        with_device(&here, "phone", PHONE);
        here.dictation.url = Some("http://127.0.0.1:1/transcribe".into());
        assert_eq!(
            dictating(&here, PHONE, "audio/ogg", recording()).status,
            "415 Unsupported Media Type"
        );
        assert_eq!(
            dictating(&here, PHONE, "audio/wav", b"not a recording".to_vec()).status,
            "400 Bad Request"
        );
        let mut long = recording();
        long.resize(crate::transcribe::MAX_AUDIO + 1, 0);
        let answer = dictating(&here, PHONE, "audio/wav", long);
        assert_eq!(answer.status, "413 Content Too Large");
        assert!(body_text(&answer).contains("two minutes"));
        assert_eq!(
            dictating(&here, "f".repeat(64).as_str(), "audio/wav", recording()).status,
            "401 Unauthorized"
        );
    }

    /// Two at once at most: a third is told to wait, and its turn comes
    /// once one is done.
    #[test]
    fn no_more_than_two_recordings_at_once() {
        static BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let setting = crate::transcribe::Transcribe {
            url: Some("http://127.0.0.1:1/".into()),
            ..crate::transcribe::Transcribe::default()
        };
        let request = HttpRequest {
            peer: String::new(),
            method: "POST".into(),
            path: "/api/dictate".into(),
            query: HashMap::new(),
            headers: HashMap::from([("content-type".to_owned(), "audio/wav".to_owned())]),
            body: recording(),
        };
        let first = Slot::take(&BUSY, MAX_DICTATING).unwrap();
        let _second = Slot::take(&BUSY, MAX_DICTATING).unwrap();
        let said = dictate(&setting, &request, &BUSY, |_, _| Ok("x".into()));
        assert_eq!(said.status, "503 Service Unavailable");
        drop(first);
        let said = dictate(&setting, &request, &BUSY, |_, _| Ok("x".into()));
        assert_eq!(said.status, "200 OK");
    }

    /// Megabytes only from a paired device, and only to dictate: the same
    /// size from anyone else is turned away before it is read.
    #[test]
    fn a_long_body_only_from_a_paired_device_to_dictate() {
        let here = here("dictate-body");
        with_device(&here, "phone", PHONE);
        let size = MAX_BODY + 1;
        let cases = [
            ("/api/dictate", PHONE, true),
            ("/api/dictate", "ffffffff", false),
            ("/api/send", PHONE, false),
        ];
        for (path, token, taken) in cases {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let head = format!(
                "POST {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Type: audio/wav\r\n\
                 Content-Length: {size}\r\n\r\n"
            );
            let client = std::thread::spawn(move || {
                let mut stream = TcpStream::connect(addr).unwrap();
                stream.write_all(head.as_bytes()).unwrap();
                let _ = stream.write_all(&vec![0; size]);
            });
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut reader = BufReader::new(Timed::new(stream));
            let read = read_app_request(&mut reader, &here.dir, HEAD_WITHIN);
            assert_eq!(
                read.is_ok(),
                taken,
                "{path} {token}: {:?}",
                read.as_ref().err()
            );
            if let Ok(Some(request)) = read {
                assert_eq!(request.body.len(), size);
            }
            drop(reader);
            client.join().unwrap();
        }
    }

    /// #2064: a stranger's request writes into the log without pairing.
    #[test]
    fn the_log_holds_no_sequence_of_a_stranger() {
        let line = log_line(
            "now",
            "10.0.0.9",
            "TLS: GET /\x1b]0;x\x07\u{9b}2J\r\nnow fake",
        );
        assert_eq!(line, "now 10.0.0.9 TLS: GET /]0;x2J now fake");
    }
}

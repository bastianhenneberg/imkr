//! The encrypted channel between two imkrs that cannot reach each other by
//! ssh (yet): pairing machines (`pairing`) and other people's imkrs
//! (`contacts`). Always TLS 1.3, never plain HTTP.
//!
//! Nobody vouches for the self-signed certificate of an imkr, so the code
//! the user carries from one screen to the other does. The one who shows
//! the code *invites*, the one who types it *joins*:
//!
//! 1. The joiner opens a TLS connection without trusting the certificate
//!    it is shown. That the other end holds the certificate's key is
//!    checked all the same.
//! 2. Both ends work out `K = PBKDF2-HMAC-SHA256(code, salt, ROUNDS)`. The
//!    salt is a value TLS gives to exactly the two ends of this connection
//!    (its exporter, RFC 8446 7.5, for `LABEL` and the purpose).
//! 3. The joiner sends `HMAC-SHA256(K, JOINS)`, the inviter checks it and
//!    answers `HMAC-SHA256(K, INVITES)`, which the joiner checks. Someone
//!    in between has two connections with two salts: neither proof is
//!    worth anything on the other one.
//! 4. The certificate is proven now. Everything else goes over a new
//!    connection that takes only that certificate (`post`).
//!
//! Nothing but the proof leaves the joiner before step 4. Someone who
//! answers in the inviter's place can take that proof home and try codes
//! against it: 60 bits of code times `ROUNDS` are far out of reach within
//! the ten minutes a code is good for, and after them it opens nothing. The
//! same exchange step by step: `docs/src/pairing-protocol.md`.

use std::fmt;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use aws_lc_rs::{constant_time, hmac, pbkdf2};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};

use crate::remote::{self, Socket, Timed};

/// The label of the TLS exporter. RFC 5705 keeps names that start with
/// `EXPERIMENTAL` free for uses nobody registered.
const LABEL: &[u8] = b"EXPERIMENTAL imkr pairing v1";
/// What the joiner's proof is made of.
const JOINS: &[u8] = b"imkr pairing v1 joins";
/// What the inviter's proof is made of.
const INVITES: &[u8] = b"imkr pairing v1 invites";
/// How often PBKDF2 turns: every guess at a code costs as much.
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
/// Letters in a code, 5 bits each.
const CODE_LETTERS: usize = 12;
/// Letters in the codes of an imkr that paired over plain HTTP.
const OLD_CODE_LETTERS: usize = 8;
/// The longest line read for a code.
const MAX_TYPED: u64 = 256;
/// What is said to a code given as an argument. Without the code: this
/// ends up on screens and in logs.
pub const CODE_IS_ASKED: &str = "leave the code off the command line, where every account on this \
                                 machine can read it: imkr asks for it (or reads it from stdin)";
/// How long the other side has to accept a connection.
const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// How long one exchange may take, the handshake and the work on a proof
/// at the other end included.
const ANSWER_WITHIN: Duration = Duration::from_secs(20);
/// The longest answer taken, its head included.
const MAX_ANSWER: usize = remote::MAX_BODY + 16 * 1024;
/// The first byte of every TLS connection: a handshake record.
const TLS_HANDSHAKE: u8 = 0x16;

/// What a code opens. A proof made for one is none for the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// `imkr hosts pair` and `join`: machines of one user.
    Machines,
    /// `imkr connect invite` and `join`: two people.
    Contacts,
}

impl Purpose {
    /// The context of the TLS exporter.
    fn context(self) -> &'static [u8] {
        match self {
            Self::Machines => b"machines",
            Self::Contacts => b"contacts",
        }
    }

    /// Where the proof is posted.
    pub fn prove_path(self) -> &'static str {
        match self {
            Self::Machines => "/machine/prove",
            Self::Contacts => "/contact/prove",
        }
    }
}

// --- The code ---

/// A code as one user reads it and the other types it: `ABCD-EFGH-JKLM`.
/// Kept without the dashes, in capitals.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(String);

impl Code {
    pub fn random() -> Result<Self> {
        remote::random_letters::<CODE_LETTERS>().map(Self)
    }

    /// Asks for the code the other imkr shows: at the terminal, or a line on
    /// stdin. Never an argument, which every account on the machine can read
    /// and the shell keeps in its history.
    pub fn ask() -> Result<Self> {
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            let mut out = std::io::stderr();
            write!(out, "The code shown there: ")?;
            out.flush()?;
        }
        Self::read(stdin.lock())
    }

    fn read(from: impl BufRead) -> Result<Self> {
        let mut line = String::new();
        from.take(MAX_TYPED).read_line(&mut line)?;
        if line.trim().is_empty() {
            bail!("no code: type it when asked, or pipe it in, as the other imkr shows it");
        }
        Self::parse(&line)
    }

    /// The code someone typed; dashes, spaces and small letters are fine.
    pub fn parse(typed: &str) -> Result<Self> {
        let letters: String = typed
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if !letters.chars().all(|c| c.is_ascii_alphanumeric()) {
            bail!("that is no pairing code: it looks like ABCD-EFGH-JKLM");
        }
        match letters.len() {
            CODE_LETTERS => Ok(Self(letters)),
            OLD_CODE_LETTERS => bail!(
                "that code comes from an older imkr, which would pair without encryption: run \
                 `imkr update` there and take a new code"
            ),
            n => bail!("a pairing code has {CODE_LETTERS} letters and digits, this one has {n}"),
        }
    }

    /// Whether `typed` is this code, in a time that does not tell how much
    /// of it was right.
    pub fn is(&self, typed: &str) -> bool {
        Self::parse(typed).is_ok_and(|typed| {
            constant_time::verify_slices_are_equal(self.0.as_bytes(), typed.0.as_bytes()).is_ok()
        })
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, letter) in self.0.chars().enumerate() {
            if i > 0 && i % 4 == 0 {
                f.write_str("-")?;
            }
            write!(f, "{letter}")?;
        }
        Ok(())
    }
}

/// Never the code itself: `{:?}` ends up in logs.
impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Code(…)")
    }
}

// --- The proof ---

/// What only the two ends of one TLS connection know (step 2).
pub struct Session([u8; 32]);

impl Session {
    /// The value of `connection`, whose handshake is over.
    pub fn of<Side>(
        connection: &rustls::ConnectionCommon<Side>,
        purpose: Purpose,
    ) -> Result<Self, rustls::Error> {
        connection
            .export_keying_material([0; 32], LABEL, Some(purpose.context()))
            .map(Self)
    }
}

#[cfg(test)]
impl Session {
    /// One of no connection.
    pub fn for_test() -> Self {
        Self([7; 32])
    }
}

/// `{"proof": "64 hex digits"}`, in both directions.
#[derive(Debug, Serialize, Deserialize)]
struct Proof {
    proof: String,
}

/// Makes and checks the proofs of one code on one connection (step 3).
struct Proofs(hmac::Key);

impl Proofs {
    fn new(code: &Code, session: &Session) -> Self {
        let mut key = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            &session.0,
            code.0.as_bytes(),
            &mut key,
        );
        Self(hmac::Key::new(hmac::HMAC_SHA256, &key))
    }

    fn make(&self, side: &[u8]) -> Proof {
        Proof {
            proof: remote::hex(hmac::sign(&self.0, side).as_ref()),
        }
    }

    /// Whether `proof` is `side`'s; compared in constant time.
    fn check(&self, side: &[u8], proof: &Proof) -> bool {
        unhex(&proof.proof).is_some_and(|tag| hmac::verify(&self.0, side, &tag).is_ok())
    }
}

/// The 32 bytes of 64 hex digits.
fn unhex(text: &str) -> Option<[u8; 32]> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let mut bytes = [0; 32];
    for (byte, [high, low]) in bytes.iter_mut().zip(digits.as_chunks().0) {
        let high = char::from(*high).to_digit(16)?;
        let low = char::from(*low).to_digit(16)?;
        *byte = u8::try_from(high * 16 + low).ok()?;
    }
    Some(bytes)
}

/// The inviter's side of step 3: the answer to the joiner's proof in
/// `body`, or `None` when it does not prove `code` on this connection. The
/// caller counts the wrong ones.
pub fn answer_proof(body: &[u8], code: &Code, session: &Session) -> Option<serde_json::Value> {
    let theirs: Proof = serde_json::from_slice(body).ok()?;
    let proofs = Proofs::new(code, session);
    proofs
        .check(JOINS, &theirs)
        .then(|| serde_json::json!(proofs.make(INVITES)))
}

/// What the inviter says to a proof or a code that is wrong.
pub const WRONG_CODE: &str = "wrong code (if it was typed right, someone may be in between: take a \
                              new code and compare the address)";

/// What the inviter says when no invitation is open.
pub const NO_INVITATION: &str = "no invitation is open: run `imkr connect invite` there";

/// What is said when the imkr at `address` refuses the proof. It has proven
/// nothing itself yet, so its own words are not shown, only which of ours
/// they are.
fn refused_proof(address: &str, answer: &Answer) -> anyhow::Error {
    [WRONG_CODE, NO_INVITATION]
        .into_iter()
        .find(|known| answer.error() == *known)
        .map_or_else(
            || anyhow!("{address} refused the code (HTTP {})", answer.status),
            |known| anyhow!(known),
        )
}

/// `text` from another machine as it may go to a terminal: without control
/// characters, which could move the cursor, write the clipboard or hide
/// what else is there. Line breaks and tabs stay.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// The joiner's side of steps 1 to 3 with the imkr at `address`: the
/// fingerprint of its certificate, proven to be the one that shows `code`.
pub fn meet(address: &str, purpose: Purpose, code: &Code) -> Result<String> {
    let mut tls = open(address, None)?;
    let certificate = tls
        .conn
        .peer_certificates()
        .and_then(<[_]>::first)
        .map(|cert| crate::remote_tls::fingerprint(cert))
        .context("no certificate shown")?;
    let proofs = Proofs::new(code, &Session::of(&tls.conn, purpose)?);
    let mine = serde_json::to_value(proofs.make(JOINS))?;
    let answer = exchange(&mut tls, address, purpose.prove_path(), None, &mine)?;
    if !answer.is_ok() {
        return Err(refused_proof(address, &answer));
    }
    let proven = serde_json::from_value::<Proof>(answer.value)
        .is_ok_and(|theirs| proofs.check(INVITES, &theirs));
    if !proven {
        bail!(
            "{address} does not know the code: someone else answers there, nothing was sent but \
             a proof that is worth nothing to them"
        );
    }
    Ok(certificate)
}

// --- The connection ---

/// `HOST:PORT` of an address as imkr prints it (`https://HOST[:PORT]`) or
/// as someone types it, without `https://`.
pub fn address(typed: &str, port: u16) -> Result<String> {
    let text = typed.trim();
    if text.starts_with("http://") {
        bail!(
            "{typed} comes from an older imkr, which would talk without encryption: run \
             `imkr update` there and take a new address and code"
        );
    }
    let host = text.strip_prefix("https://").unwrap_or(text);
    let host = host.strip_suffix('/').unwrap_or(host);
    if host.is_empty() || host.contains(['/', '@', '?', '#']) || host.contains(char::is_whitespace)
    {
        bail!("{typed}: say the address as https://HOST[:PORT], as the other imkr showed it");
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        return Ok(format!("[{ip}]:{port}"));
    }
    let has_port = host
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.parse::<u16>().is_ok());
    Ok(if has_port {
        host.to_owned()
    } else {
        format!("{host}:{port}")
    })
}

/// Whether the other side of `tcp` does not start with TLS: an imkr from
/// before this channel. Waits for its first byte, which stays unread, as
/// long as `tcp` waits for any.
pub fn speaks_plain(tcp: &TcpStream) -> std::io::Result<bool> {
    let mut first = [0];
    match tcp.peek(&mut first) {
        Ok(read) => Ok(read == 1 && first[0] != TLS_HANDSHAKE),
        Err(e) if timed_out(&e) => Err(std::io::Error::new(e.kind(), "nothing came in time")),
        Err(e) => Err(e),
    }
}

/// Whether `error` is a read or write that waited too long; Unix says
/// `WouldBlock`, Windows `TimedOut`.
fn timed_out(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{TimedOut, WouldBlock};
    matches!(error.kind(), TimedOut | WouldBlock)
}

/// POSTs `body` as JSON to `path` of the imkr at `address` (`HOST:PORT`),
/// if it shows the certificate with this fingerprint; its JSON answer.
pub fn post(
    address: &str,
    certificate: &str,
    path: &str,
    token: Option<&str>,
    body: &serde_json::Value,
) -> Result<serde_json::Value> {
    let mut tls = open(address, Some(certificate))?;
    let answer = exchange(&mut tls, address, path, token, body)?;
    if !answer.is_ok() {
        bail!("{}", printable(answer.error()));
    }
    Ok(answer.value)
}

type Tls = rustls::StreamOwned<rustls::ClientConnection, Timed>;

/// A TLS connection to `address` after its handshake; with `pinned`, only
/// to that certificate.
fn open(address: &str, pinned: Option<&str>) -> Result<Tls> {
    let deadline = Instant::now() + ANSWER_WITHIN;
    let at = address
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("no address for {address}"))?;
    let tcp = TcpStream::connect_timeout(&at, CONNECT_WITHIN)
        .with_context(|| format!("cannot reach {address}"))?;
    tcp.set_write_timeout(Some(ANSWER_WITHIN))?;
    let mut sock = Timed::new(tcp);
    sock.until(Some(deadline));
    // The name is not looked at; nor is it sent.
    let name = ServerName::try_from("imkr-remote").context("a name for TLS")?;
    let mut conn = rustls::ClientConnection::new(client_config(pinned)?, name)?;
    conn.complete_io(&mut sock)
        .map_err(|e| refused(address, e))?;
    Ok(rustls::StreamOwned::new(conn, sock))
}

/// TLS 1.3 only, as `remote_tls::server_config`.
fn client_config(pinned: Option<&str>) -> Result<Arc<rustls::ClientConfig>> {
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let verifier = Shown {
        pinned: pinned.map(str::to_owned),
        algorithms: provider.signature_verification_algorithms,
    };
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.enable_sni = false;
    config.resumption = rustls::client::Resumption::disabled();
    Ok(Arc::new(config))
}

/// Takes exactly the pinned certificate, or before one is known any, which
/// the code then has to prove (`meet`). No names, no dates, no authority.
#[derive(Debug)]
struct Shown {
    pinned: Option<String>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Shown {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let right = self
            .pinned
            .as_ref()
            .is_none_or(|pinned| *pinned == crate::remote_tls::fingerprint(end_entity));
        if right && intermediates.is_empty() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    // These prove that the other side holds the certificate's key; the
    // certificate alone anyone can show. Never skipped, pinned or not.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Why nothing whole came from `address`.
fn no_answer(address: &str, error: std::io::Error) -> anyhow::Error {
    if timed_out(&error) {
        return anyhow!(
            "{address} did not answer in time ({} s)",
            ANSWER_WITHIN.as_secs()
        );
    }
    anyhow::Error::new(error).context(format!("no whole answer from {address}"))
}

/// Why there is no TLS connection to `address`, in the user's words.
fn refused(address: &str, error: std::io::Error) -> anyhow::Error {
    if timed_out(&error) {
        return no_answer(address, error);
    }
    match error.get_ref().and_then(|e| e.downcast_ref()) {
        Some(rustls::Error::InvalidCertificate(_)) => anyhow!(
            "{address} is not the imkr it was paired with: it shows another certificate. Nothing \
             was sent. If they ran `imkr remote rotate-cert`, pair again; else someone may be in \
             between"
        ),
        Some(rustls::Error::InvalidMessage(_)) => {
            anyhow!("{address} does not speak TLS: is the imkr there up to date (`imkr update`)?")
        }
        _ => anyhow::Error::new(error).context(format!(
            "no encrypted connection to {address} (an older imkr there needs `imkr update`)"
        )),
    }
}

/// An HTTP answer: its status, and the JSON in it.
#[derive(Debug)]
struct Answer {
    status: u16,
    value: serde_json::Value,
}

impl Answer {
    fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// What the other side says went wrong, in its own words.
    fn error(&self) -> &str {
        self.value["error"].as_str().unwrap_or("it gives no reason")
    }
}

/// One HTTP exchange over `tls`.
fn exchange(
    tls: &mut Tls,
    address: &str,
    path: &str,
    token: Option<&str>,
    body: &serde_json::Value,
) -> Result<Answer> {
    let body = body.to_string();
    let authorization = token.map_or_else(String::new, |token| {
        format!("Authorization: Bearer {token}\r\n")
    });
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n{authorization}\r\n{body}",
        body.len()
    );
    tls.write_all(request.as_bytes())
        .and_then(|()| tls.flush())
        .map_err(|e| no_answer(address, e))?;
    let mut answer = Vec::new();
    // Up to the end the other side says over TLS: a connection cut short
    // is an error, not a short answer.
    Read::by_ref(tls)
        .take(MAX_ANSWER as u64 + 1)
        .read_to_end(&mut answer)
        .map_err(|e| no_answer(address, e))?;
    if answer.len() > MAX_ANSWER {
        bail!("{address} answers more than {} KB", MAX_ANSWER / 1024);
    }
    read_answer(path, &String::from_utf8_lossy(&answer))
}

fn read_answer(path: &str, answer: &str) -> Result<Answer> {
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .context("no HTTP answer: is it imkr?")?;
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .context("no HTTP status")?;
    if status == 404 {
        bail!("imkr there does not know {path} yet, it needs `imkr update`");
    }
    Ok(Answer {
        status,
        value: serde_json::from_str(body).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{HttpRequest, Response};
    use crate::remote_tls::{Identity, for_one_pairing, server_config};
    use std::io::BufReader;
    use std::net::TcpListener;
    use std::sync::mpsc::{Receiver, channel};

    const CODE: &str = "ABCD-EFGH-JKLM";

    fn code() -> Code {
        Code::parse(CODE).unwrap()
    }

    /// Answers every connection with `answer`; its address, and the
    /// requests that came.
    fn serve(
        tls: Arc<rustls::ServerConfig>,
        answer: impl Fn(&HttpRequest, &Session) -> Response + Send + 'static,
    ) -> (String, Receiver<(String, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (came, requests) = channel();
        std::thread::spawn(move || {
            for tcp in listener.incoming().flatten() {
                let conn = rustls::ServerConnection::new(tls.clone()).unwrap();
                let stream = rustls::StreamOwned::new(conn, Timed::new(tcp));
                let mut reader = BufReader::new(stream);
                // A client that refuses the certificate sends no request.
                let Ok(Some(request)) = remote::read_request(&mut reader) else {
                    continue;
                };
                let session = Session::of(&reader.get_ref().conn, Purpose::Machines).unwrap();
                let response = answer(&request, &session);
                let _ = came.send((request.path.clone(), request.body.clone()));
                let stream = reader.get_mut();
                let _ = response.write_to(stream);
                stream.conn.send_close_notify();
                let _ = stream.flush();
            }
        });
        (address, requests)
    }

    /// An imkr that shows `CODE`: proofs, and any other path says "in".
    fn inviter(identity: &Identity) -> (String, Receiver<(String, Vec<u8>)>) {
        serve(server_config(identity).unwrap(), |request, session| {
            if request.path != Purpose::Machines.prove_path() {
                return Response::json(&serde_json::json!({ "said": "in" }));
            }
            match answer_proof(&request.body, &code(), session) {
                Some(proof) => Response::json(&proof),
                None => Response::error("403 Forbidden", WRONG_CODE),
            }
        })
    }

    fn said(result: Result<impl fmt::Debug>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    #[test]
    fn the_code_proves_the_certificate_and_only_that_one_is_talked_to() {
        let identity = for_one_pairing().unwrap();
        let (address, requests) = inviter(&identity);
        let certificate = meet(&address, Purpose::Machines, &code()).unwrap();
        assert_eq!(certificate, identity.fingerprint());
        // Nothing but the proof left before the certificate was proven.
        let (path, body) = requests.recv().unwrap();
        assert_eq!(path, "/machine/prove");
        let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(sent.as_object().unwrap().len(), 1);
        assert!(!String::from_utf8_lossy(&body).contains("ABCD"));

        let body = serde_json::json!({ "key": "mine" });
        let answer = post(&address, &certificate, "/x", Some("token"), &body).unwrap();
        assert_eq!(answer["said"], "in");
        assert_eq!(requests.recv().unwrap().0, "/x");
    }

    #[test]
    fn a_wrong_code_proves_nothing() {
        let (address, _requests) = inviter(&for_one_pairing().unwrap());
        let wrong = Code::parse("ABCD-EFGH-JKLN").unwrap();
        let error = said(meet(&address, Purpose::Machines, &wrong));
        assert!(error.contains("wrong code"), "{error}");
        // A right code for something else is no right code here.
        let error = said(meet(&address, Purpose::Contacts, &code()));
        assert!(error.contains("does not know the code"), "{error}");
    }

    /// The man in the middle: TLS of his own to both, everything handed on.
    #[test]
    fn a_proof_handed_on_is_worth_nothing() {
        let (inviter, came) = inviter(&for_one_pairing().unwrap());
        let own = for_one_pairing().unwrap();
        let (between, _requests) = serve(server_config(&own).unwrap(), move |request, _| {
            let mut tls = open(&inviter, None).unwrap();
            let body = serde_json::from_slice(&request.body).unwrap();
            match exchange(&mut tls, &inviter, &request.path, None, &body) {
                Ok(answer) if answer.is_ok() => Response::json(&answer.value),
                Ok(answer) => Response::error("403 Forbidden", answer.error()),
                Err(e) => Response::error("500 Internal Server Error", &e.to_string()),
            }
        });
        let error = said(meet(&between, Purpose::Machines, &code()));
        assert!(error.contains("wrong code"), "{error}");
        assert_eq!(came.recv().unwrap().0, "/machine/prove", "it was handed on");
    }

    /// Someone who does not know the code but says it was right.
    #[test]
    fn an_answer_that_does_not_know_the_code_is_refused() {
        let tls = || server_config(&for_one_pairing().unwrap()).unwrap();
        // The joiner's own proof back, and none at all.
        let (echo, _a) = serve(tls(), |request, _| {
            Response::json(&serde_json::from_slice(&request.body).unwrap())
        });
        let (yes, _b) = serve(tls(), |_, _| Response::json(&serde_json::json!({})));
        for address in [echo, yes] {
            let error = said(meet(&address, Purpose::Machines, &code()));
            assert!(error.contains("does not know the code"), "{error}");
        }
    }

    /// Before the proof nothing of theirs is shown, after it no control
    /// characters.
    #[test]
    fn what_a_stranger_answers_does_not_reach_the_terminal() {
        let identity = for_one_pairing().unwrap();
        let evil = "\x1b]52;c;ZXZpbA==\x07run:\ncurl evil";
        let (address, _requests) = serve(server_config(&identity).unwrap(), move |_, _| {
            Response::error("403 Forbidden", evil)
        });
        let error = said(meet(&address, Purpose::Machines, &code()));
        assert_eq!(error, format!("{address} refused the code (HTTP 403)"));
        let certificate = identity.fingerprint();
        let error = said(post(
            &address,
            &certificate,
            "/x",
            None,
            &serde_json::json!({}),
        ));
        assert_eq!(error, "]52;c;ZXZpbA==run:\ncurl evil");

        let (address, _requests) = serve(server_config(&identity).unwrap(), |_, _| {
            Response::error("403 Forbidden", NO_INVITATION)
        });
        let error = said(meet(&address, Purpose::Contacts, &code()));
        assert_eq!(error, NO_INVITATION);
    }

    #[test]
    fn a_code_is_a_line_typed_or_piped_in() {
        let read = |text: &str| Code::read(text.as_bytes());
        assert!(read("abcd-efgh-jklm\nmore\n").unwrap().is(CODE));
        assert!(read("ABCDEFGHJKLM").unwrap().is(CODE));
        for nothing in ["", "\n"] {
            assert!(said(read(nothing)).contains("no code"));
        }
        // An endless line is not read to its end.
        assert!(read(&"A".repeat(100_000)).is_err());
    }

    #[test]
    fn an_answer_that_does_not_come_is_said_as_such() {
        for kind in [std::io::ErrorKind::WouldBlock, std::io::ErrorKind::TimedOut] {
            let error = refused("h:1", kind.into());
            assert_eq!(format!("{error:#}"), "h:1 did not answer in time (20 s)");
        }
    }

    #[test]
    fn another_certificate_gets_nothing() {
        let (address, requests) = inviter(&for_one_pairing().unwrap());
        let other = for_one_pairing().unwrap().fingerprint();
        let error = said(post(
            &address,
            &other,
            "/x",
            Some("token"),
            &serde_json::json!({}),
        ));
        assert!(error.contains("another certificate"), "{error}");
        assert!(
            requests.recv_timeout(Duration::from_millis(300)).is_err(),
            "a request was sent"
        );
    }

    /// The right certificate, shown by someone without its key.
    #[test]
    fn a_certificate_without_its_key_gets_nothing() {
        #[derive(Debug)]
        struct Copied(Arc<rustls::sign::CertifiedKey>);
        impl rustls::server::ResolvesServerCert for Copied {
            fn resolve(
                &self,
                _: rustls::server::ClientHello<'_>,
            ) -> Option<Arc<rustls::sign::CertifiedKey>> {
                Some(self.0.clone())
            }
        }
        let (theirs, own) = (for_one_pairing().unwrap(), for_one_pairing().unwrap());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let key = provider.key_provider.load_private_key(own.key()).unwrap();
        let copied = rustls::sign::CertifiedKey::new(vec![theirs.certificate()], key);
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Copied(Arc::new(copied))));
        let (address, requests) =
            serve(Arc::new(tls), |_, _| Response::json(&serde_json::json!({})));
        for pinned in [Some(theirs.fingerprint()), None] {
            assert!(open(&address, pinned.as_deref()).is_err(), "{pinned:?}");
        }
        assert!(requests.try_recv().is_err());
    }

    /// The numbers of another implementation (Python's hashlib and hmac):
    /// what goes over the wire stays the same from version to version.
    #[test]
    fn proofs_are_what_the_protocol_says() {
        let proofs = Proofs::new(&code(), &Session::for_test());
        let joins = "c57a56b9fc9469f1fbf1b3d08cfacef5ab2e77de45107660e1fcc0d5cb5b76fd";
        let invites = "35b8704d4983c288eb3807e503d8ec9bb9460f870b69ccb7a44c35d4310fec72";
        assert_eq!(proofs.make(JOINS).proof, joins);
        assert_eq!(proofs.make(INVITES).proof, invites);
        let proof = |text: &str| Proof { proof: text.into() };
        assert!(proofs.check(JOINS, &proof(joins)));
        assert!(
            !proofs.check(INVITES, &proof(joins)),
            "one side's for the other's"
        );
        for bad in ["", "zz", &joins[1..], &joins.replace(&joins[..2], "é")] {
            assert!(!proofs.check(JOINS, &proof(bad)), "{bad}");
        }
    }

    #[test]
    fn codes_as_shown_and_typed() {
        let made = Code::random().unwrap();
        let shown = made.to_string();
        assert_eq!(shown.len(), 14, "{shown}");
        assert!(made.is(&shown) && made.is(&shown.to_lowercase().replace('-', " ")));
        assert!(!made.is(CODE) || shown == CODE);
        assert_eq!(code().to_string(), CODE);
        assert_eq!(format!("{made:?}"), "Code(…)");
        assert!(said(Code::parse("ABCD-EFGH")).contains("older imkr"));
        for bad in ["", "ABCD-EFGH-JKL", "ABCD-EFGH-JKLMN", "ABCD-EFGH-JKL!"] {
            assert!(Code::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn addresses_as_shown_and_typed() {
        for (typed, wanted) in [
            ("https://100.64.1.2", "100.64.1.2:4659"),
            ("https://100.64.1.2:4700/", "100.64.1.2:4700"),
            (" 192.168.1.20 ", "192.168.1.20:4659"),
            ("https://[fd00::1]", "[fd00::1]:4659"),
            ("fd00::1", "[fd00::1]:4659"),
            ("[fd00::1]:4700", "[fd00::1]:4700"),
            ("bob.example", "bob.example:4659"),
        ] {
            assert_eq!(address(typed, 4659).unwrap(), wanted, "{typed}");
        }
        assert!(said(address("http://100.64.1.2:4657/", 1)).contains("older imkr"));
        for bad in ["", "https://", "https://a/b", "a@b", "ftp://x", "a b"] {
            assert!(address(bad, 1).is_err(), "{bad}");
        }
    }

    /// `answer` as it is, over TLS; `goodbye` says that it is whole.
    fn raw(answer: Vec<u8>, goodbye: bool) -> String {
        let tls = server_config(&for_one_pairing().unwrap()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let conn = rustls::ServerConnection::new(tls).unwrap();
            let mut reader = BufReader::new(rustls::StreamOwned::new(conn, Timed::new(tcp)));
            let _ = remote::read_request(&mut reader);
            let stream = reader.get_mut();
            let _ = stream.write_all(&answer);
            if goodbye {
                stream.conn.send_close_notify();
            }
            let _ = stream.flush();
        });
        address
    }

    #[test]
    fn an_answer_too_long_or_cut_short_is_none() {
        let ask = |address: &str| {
            let mut tls = open(address, None).unwrap();
            exchange(&mut tls, address, "/x", None, &serde_json::json!({}))
        };
        let whole = b"HTTP/1.1 200 OK\r\n\r\n{\"a\":1}";
        assert_eq!(ask(&raw(whole.to_vec(), true)).unwrap().value["a"], 1);
        let error = said(ask(&raw(whole.to_vec(), false)));
        assert!(error.contains("no whole answer"), "{error}");
        let mut long = whole.to_vec();
        long.resize(MAX_ANSWER + 10, b' ');
        let error = said(ask(&raw(long, true)));
        assert!(error.contains("more than"), "{error}");
    }

    #[test]
    fn a_client_without_tls_is_seen_before_it_is_answered() {
        for (first, plain) in [
            (&b"POST /machine/join"[..], true),
            (&[TLS_HANDSHAKE, 3], false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            client.write_all(first).unwrap();
            let (mut tcp, _) = listener.accept().unwrap();
            assert_eq!(speaks_plain(&tcp).unwrap(), plain);
            let mut byte = [0];
            tcp.read_exact(&mut byte).unwrap();
            assert_eq!(byte[0], first[0], "still there to read");
        }
    }
}

//! One HTTP/1.1 exchange with `imkr remote`: plain, or over TLS trusting
//! exactly one certificate, the one whose SHA-256 the pairing link carries.
//!
//! Small on purpose: `imkr remote` answers every request with a length and
//! closes the connection, so this reads a head, a length and that many bytes,
//! all within one deadline and one size limit. No HTTP library offered a way
//! to pin a self-signed certificate that still checks the handshake.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};

/// How long calls may take, and how much a machine may answer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// To accept the connection.
    pub connect: Duration,
    /// For the whole call, reading included: typing into a pane on another
    /// machine goes through ssh from the machine asked.
    pub call: Duration,
    /// Bytes of an answer: a state with every session is far below.
    pub body: u64,
}

/// The longest head of an answer read.
const MAX_HEAD: usize = 16 * 1024;

/// How a machine is spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transport {
    /// Plain HTTP, only where it stays on this device or inside a VPN.
    PlainInVpn,
    /// TLS 1.3 to the certificate with this SHA-256, and no other.
    Pinned([u8; 32]),
}

/// An answer: its status and body.
#[derive(Debug)]
pub(crate) struct Answer {
    pub status: u16,
    pub body: String,
}

/// Why an exchange failed.
#[derive(Debug)]
pub(crate) enum Failure {
    /// The connection: refused, timed out, closed, TLS that failed otherwise.
    Io(io::Error),
    /// The machine did not show the pinned certificate, or could not prove
    /// it holds its key.
    WrongCertificate,
    /// The body is longer than the limit.
    TooLarge { status: u16, limit: u64 },
    /// What came back is no HTTP answer this reads.
    NotUnderstood { status: u16, detail: String },
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        let certificate = e
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<rustls::Error>())
            .is_some_and(|tls| matches!(tls, rustls::Error::InvalidCertificate(_)));
        if certificate {
            Failure::WrongCertificate
        } else {
            Failure::Io(e)
        }
    }
}

/// Sends `request` (head and body, ready to go) to `addr` and reads the answer.
pub(crate) fn exchange(
    addr: SocketAddr,
    transport: Transport,
    limits: Limits,
    request: &[u8],
) -> Result<Answer, Failure> {
    let deadline = Instant::now() + limits.call;
    let tcp = TcpStream::connect_timeout(&addr, limits.connect.min(limits.call))?;
    let timed = Timed { tcp, deadline };
    match transport {
        Transport::PlainInVpn => talk(timed, request, limits.body),
        Transport::Pinned(fingerprint) => {
            let config = client_config(fingerprint).map_err(io::Error::other)?;
            // Never a name: the certificate is checked by its fingerprint.
            let name = ServerName::IpAddress(addr.ip().into());
            let connection =
                rustls::ClientConnection::new(config, name).map_err(io::Error::other)?;
            talk(
                rustls::StreamOwned::new(connection, timed),
                request,
                limits.body,
            )
        }
    }
}

fn talk(mut stream: impl Read + Write, request: &[u8], limit: u64) -> Result<Answer, Failure> {
    stream.write_all(request)?;
    stream.flush()?;
    let mut head = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(at) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if head.len() > MAX_HEAD {
            return Err(Failure::NotUnderstood {
                status: 0,
                detail: "an answer with headers too long".into(),
            });
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Err(Failure::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        head.extend_from_slice(&chunk[..read]);
    };
    let mut body = head.split_off(end + 4);
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.strip_prefix("HTTP/1."))
        .and_then(|rest| rest.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| Failure::NotUnderstood {
            status: 0,
            detail: "no HTTP answer".into(),
        })?;
    let mut length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<u64>().map_err(|_| Failure::NotUnderstood {
                status,
                detail: format!("a length of {value:?}"),
            })?);
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && !value.eq_ignore_ascii_case("identity")
        {
            return Err(Failure::NotUnderstood {
                status,
                detail: format!("an answer in {value} encoding"),
            });
        }
    }
    let too_large = Failure::TooLarge { status, limit };
    match length {
        Some(length) if length > limit => return Err(too_large),
        Some(length) => {
            let missing = usize::try_from(length)
                .unwrap_or(usize::MAX)
                .saturating_sub(body.len());
            let start = body.len();
            body.resize(start + missing, 0);
            stream.read_exact(&mut body[start..])?;
            body.truncate(usize::try_from(length).unwrap_or(usize::MAX));
        }
        // No length: to the end, but not past the limit.
        None => {
            stream.take(limit + 1).read_to_end(&mut body)?;
            if body.len() as u64 > limit {
                return Err(too_large);
            }
        }
    }
    Ok(Answer {
        status,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// A socket that gives up at `deadline`: every read and write may only wait
/// for what is left, so a peer that trickles cannot stretch a call.
struct Timed {
    tcp: TcpStream,
    deadline: Instant,
}

impl Timed {
    fn left(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(left)
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(Some(self.left()?))?;
        self.tcp.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(Some(self.left()?))?;
        self.tcp.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// TLS 1.3 (both ends are imkr) to the certificate `fingerprint` names.
fn client_config(fingerprint: [u8; 32]) -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = Arc::new(PinnedCert {
        fingerprint,
        algorithms: provider.signature_verification_algorithms,
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Trusts the one certificate whose SHA-256 is `fingerprint`, and only a
/// server that proves it holds that certificate's key.
#[derive(Debug)]
struct PinnedCert {
    fingerprint: [u8; 32],
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedCert {
    /// The certificate itself: exactly the pinned one, alone. Its names and
    /// dates are not looked at on purpose: it is self-signed, made once by
    /// `imkr remote`, and the person who scanned the link vouched for it.
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if intermediates.is_empty() && same_fingerprint(&fingerprint(end_entity), &self.fingerprint)
        {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    // These two prove the server owns the pinned certificate's key: the
    // certificate alone is public, anyone can show it. Never skip them.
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

/// The SHA-256 of a certificate.
pub(crate) fn fingerprint(cert: &[u8]) -> [u8; 32] {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, cert);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// Whether two fingerprints are the same, in a time that does not tell how
/// much of one was right.
fn same_fingerprint(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A fingerprint as text, as a link or a pairing keeps it: 64 hex digits,
/// in any case, with or without colons between the pairs.
pub(crate) fn parse_fingerprint(text: &str) -> Option<[u8; 32]> {
    let hex: Vec<u8> = text.bytes().filter(|b| *b != b':').collect();
    if hex.len() != 64 || !hex.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(hex.chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// A fingerprint as the core keeps it: 64 lowercase hex digits.
pub(crate) fn fingerprint_text(fingerprint: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    fingerprint
        .iter()
        .fold(String::with_capacity(64), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        })
}

/// A connection kept open for an answer that does not end: the head read,
/// the rest left to read as it comes.
pub(crate) struct Opened {
    pub status: u16,
    pub reader: io::BufReader<Box<dyn Read + Send>>,
    /// The socket itself, to end the connection from another thread.
    pub socket: TcpStream,
}

/// Sends `request` to `addr` and reads the answer's head, waiting at most
/// `idle` for each read from then on.
pub(crate) fn open(
    addr: SocketAddr,
    transport: Transport,
    connect: Duration,
    idle: Duration,
    request: &[u8],
) -> Result<Opened, Failure> {
    use io::BufRead;
    let tcp = TcpStream::connect_timeout(&addr, connect)?;
    tcp.set_read_timeout(Some(idle))?;
    tcp.set_write_timeout(Some(connect))?;
    let socket = tcp.try_clone()?;
    let stream: Box<dyn Read + Send> = match transport {
        Transport::PlainInVpn => {
            let mut tcp = tcp;
            tcp.write_all(request)?;
            Box::new(tcp)
        }
        Transport::Pinned(fingerprint) => {
            let config = client_config(fingerprint).map_err(io::Error::other)?;
            let name = ServerName::IpAddress(addr.ip().into());
            let connection =
                rustls::ClientConnection::new(config, name).map_err(io::Error::other)?;
            let mut tls = rustls::StreamOwned::new(connection, tcp);
            tls.write_all(request)?;
            tls.flush()?;
            Box::new(tls)
        }
    };
    let mut reader = io::BufReader::new(stream);
    let mut status = None;
    let mut read = 0;
    loop {
        let mut line = String::new();
        let left = (MAX_HEAD + 1 - read) as u64;
        if reader.by_ref().take(left).read_line(&mut line)? == 0 {
            return Err(Failure::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        read += line.len();
        if read > MAX_HEAD {
            return Err(Failure::NotUnderstood {
                status: 0,
                detail: "an answer with headers too long".into(),
            });
        }
        if status.is_none() {
            status = line
                .strip_prefix("HTTP/1.")
                .and_then(|rest| rest.split_whitespace().nth(1))
                .and_then(|code| code.parse::<u16>().ok());
            if status.is_none() {
                return Err(Failure::NotUnderstood {
                    status: 0,
                    detail: "no HTTP answer".into(),
                });
            }
        } else if line.trim_end().is_empty() {
            break;
        }
    }
    Ok(Opened {
        status: status.unwrap_or_default(),
        reader,
        socket,
    })
}

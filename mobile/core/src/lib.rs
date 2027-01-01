//! Shared core of the imkr mobile apps.
//!
//! Everything both apps need lives here, so the Android (Kotlin/Compose) and
//! Apple (`SwiftUI`) apps only write views. Nothing in this crate may be
//! specific to one platform.

uniffi::setup_scaffolding!();

mod client;
mod http;
mod live;
mod markdown;
mod notice;
mod screen;
mod sessions;
mod state_watch;
mod talk;
mod talk_watch;
mod watch;

pub use client::{
    BoardQuestion, ClientError, CloseTarget, ImkrClient, KeeperAnswer, NewPane, NewSession,
    NotepadEdit, Paired, PaneFit, PaneKey, PaneNote, PaneSplit, SessionBoard, SessionStarts,
    StartedSession, State, dictation_limit_seconds, pair, upgrade_to_tls,
};
pub use live::{Listener, LiveError, LiveEvent};
pub use markdown::{TextBlock, TextCell, TextRow, TextSpan};
pub use notice::{Notice, NoticeError, NoticeKind, PushTarget, parse_notice};
pub use screen::{PaneCells, PaneLink, PaneScreen, PaneSpan};
pub use sessions::{AgentDot, AgentState, LaterMark, Machine, Pane, Session};
pub use state_watch::StateWatch;
pub use talk::{
    AskKind, LineKind, StepState, Talk, TalkAsk, TalkBefore, TalkBy, TalkFile, TalkLine, TalkLog,
    TalkNote, TalkOption, TalkQuestion, TalkRow, TalkStep, TalkWhat, TalkWhole,
};
pub use talk_watch::{TalkUpdate, TalkWatch};
pub use watch::{PaneUpdate, PaneWatch};

/// A pairing link as `imkr remote pair` shows it in its QR code:
/// `http://<host>:<port>/pair?code=<code>&tls=<host>:<port>&fp=<sha-256>`.
/// The address in front is the page's, for a browser; the app goes to the
/// one after `tls=`, trusting the certificate `fp` names. A link from an
/// imkr before TLS has neither: the app speaks plain HTTP to the page's
/// address, and only inside a VPN.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairLink {
    /// Address of the machine running `imkr remote`, without the scheme:
    /// its TLS port's when the link has one.
    pub host: String,
    pub port: u16,
    /// The one-time pairing code.
    pub code: String,
    /// The SHA-256 of the machine's certificate, 64 lowercase hex digits.
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PairLinkError {
    #[error("This is not an imkr pairing link.")]
    NotAPairLink,
    #[error("The pairing link has no code.")]
    MissingCode,
    /// The certificate part is there but damaged: half of it, or not a
    /// SHA-256. Never read as a link without one.
    #[error("The pairing link's certificate part is damaged: scan or copy it again.")]
    BadCertificate,
}

/// Version of the core, shown in the app.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Reads a scanned or pasted pairing link.
#[uniffi::export]
pub fn parse_pair_link(text: &str) -> Result<PairLink, PairLinkError> {
    let rest = text
        .trim()
        .strip_prefix("http://")
        .ok_or(PairLinkError::NotAPairLink)?;
    let (authority, path) = rest.split_once('/').ok_or(PairLinkError::NotAPairLink)?;
    let query = path
        .strip_prefix("pair?")
        .ok_or(PairLinkError::NotAPairLink)?;
    let (host, port) = split_host_port(authority).ok_or(PairLinkError::NotAPairLink)?;
    let param = |name: &str| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    };
    let code = param("code")
        .filter(|code| !code.is_empty())
        .ok_or(PairLinkError::MissingCode)?;
    let (host, port, fingerprint) = match (param("tls"), param("fp")) {
        (None, None) => (host, port, None),
        (Some(tls), Some(fp)) => {
            let (host, port) = split_host_port(tls).ok_or(PairLinkError::BadCertificate)?;
            let fingerprint = http::parse_fingerprint(fp).ok_or(PairLinkError::BadCertificate)?;
            (host, port, Some(http::fingerprint_text(&fingerprint)))
        }
        _ => return Err(PairLinkError::BadCertificate),
    };
    Ok(PairLink {
        host,
        port,
        code: code.to_owned(),
        fingerprint,
    })
}

/// `host:port`, with an IPv6 host in brackets (`[::1]:8080`).
fn split_host_port(authority: &str) -> Option<(String, u16)> {
    let (host, port) = authority.rsplit_once(':')?;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() {
        return None;
    }
    Some((host.to_owned(), port.parse().ok()?))
}

/// A loopback port nothing listens on, for a machine that is gone: a
/// connection to it is refused while the returned streams live. Held, not
/// given up: a port given up is free again, and the next
/// `bind("127.0.0.1:0")` of a test running beside may get it and answer.
/// The listener goes, the connection it took keeps its port: no other bind
/// gets it, and no connection picks it as its source port, which a
/// connection to it could otherwise get: to itself.
#[cfg(test)]
pub(crate) fn refused_port() -> (u16, impl Sized) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let near = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (far, _) = listener.accept().unwrap();
    (port, (near, far))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_link_imkr_web_shows() {
        let link = parse_pair_link("http://100.97.56.10:7681/pair?code=ab12cd").unwrap();
        assert_eq!(
            link,
            PairLink {
                host: "100.97.56.10".into(),
                port: 7681,
                code: "ab12cd".into(),
                fingerprint: None,
            }
        );
    }

    /// As `imkr remote pair` prints it (`pair_url` in src/remote.rs).
    const FP: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";

    #[test]
    fn reads_the_tls_port_and_certificate() {
        let text =
            format!("http://100.64.1.2:4657/pair?code=ABCD-EFGH&tls=192.168.1.20:4658&fp={FP}");
        assert_eq!(
            parse_pair_link(&text).unwrap(),
            PairLink {
                host: "192.168.1.20".into(),
                port: 4658,
                code: "ABCD-EFGH".into(),
                fingerprint: Some(FP.into()),
            }
        );
        // Typed by hand, as `imkr remote pair` shows it to people: still one.
        let shown: String = FP
            .to_uppercase()
            .as_bytes()
            .chunks(2)
            .map(|p| std::str::from_utf8(p).unwrap())
            .collect::<Vec<_>>()
            .join(":");
        let text = format!("http://h:1/pair?fp={shown}&code=X&tls=[fd00::1]:4658");
        let link = parse_pair_link(&text).unwrap();
        assert_eq!(link.fingerprint.as_deref(), Some(FP));
        assert_eq!((link.host.as_str(), link.port), ("fd00::1", 4658));
    }

    #[test]
    fn a_damaged_certificate_part_is_refused_not_dropped() {
        for query in [
            format!("code=X&fp={FP}"),
            "code=X&tls=192.168.1.20:4658".to_owned(),
            format!("code=X&tls=192.168.1.20:4658&fp={}", &FP[..62]),
            format!("code=X&tls=192.168.1.20:4658&fp={}zz", &FP[..62]),
            format!("code=X&tls=192.168.1.20:4658&fp=+{}", &FP[..63]),
            format!("code=X&tls=192.168.1.20&fp={FP}"),
        ] {
            assert_eq!(
                parse_pair_link(&format!("http://100.64.1.2:4657/pair?{query}")),
                Err(PairLinkError::BadCertificate),
                "{query}"
            );
        }
    }

    #[test]
    fn reads_an_ipv6_host() {
        let link = parse_pair_link("http://[fd00::1]:7681/pair?code=x").unwrap();
        assert_eq!(link.host, "fd00::1");
    }

    #[test]
    fn refuses_other_links() {
        assert_eq!(
            parse_pair_link("https://example.com/"),
            Err(PairLinkError::NotAPairLink)
        );
        assert_eq!(
            parse_pair_link("http://host:7681/"),
            Err(PairLinkError::NotAPairLink)
        );
        assert_eq!(
            parse_pair_link("http://host/pair?code=x"),
            Err(PairLinkError::NotAPairLink)
        );
        assert_eq!(
            parse_pair_link("http://host:7681/pair?code="),
            Err(PairLinkError::MissingCode)
        );
    }
}

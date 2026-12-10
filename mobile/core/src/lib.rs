//! Shared core of the imkr mobile apps.
//!
//! Everything both apps need lives here, so the Android (Kotlin/Compose) and
//! Apple (`SwiftUI`) apps only write views. Nothing in this crate may be
//! specific to one platform.

uniffi::setup_scaffolding!();

mod client;
mod sessions;

pub use client::{ClientError, ImkrClient, Paired, PaneKey, State, pair};
pub use sessions::{AgentDot, AgentState, Machine, Pane, Session};

/// A pairing link as `imkr remote pair` shows it in its QR code:
/// `http://<host>:<port>/pair?code=<code>`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairLink {
    /// Address of the machine running `imkr remote`, without the scheme.
    pub host: String,
    pub port: u16,
    /// The one-time pairing code.
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum PairLinkError {
    #[error("This is not an imkr pairing link.")]
    NotAPairLink,
    #[error("The pairing link has no code.")]
    MissingCode,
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
    let code = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("code="))
        .filter(|code| !code.is_empty())
        .ok_or(PairLinkError::MissingCode)?;
    Ok(PairLink {
        host,
        port,
        code: code.to_owned(),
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
                code: "ab12cd".into()
            }
        );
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

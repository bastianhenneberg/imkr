//! What imkr knows about an agent's session that its transcript does not
//!: which imkr session it ran in, who started that, whether it is a
//! keeper, and under which account it ran when, also across a switch of the
//! account in the same conversation (`Ctrl+B s c`).
//!
//! One file per agent session, `agent-sessions/<id>.json` in imkr's state
//! folder, kept by the server as the agent's hooks report. ai-brain-harness
//! reads it when it reports usage and splits the transcript's tokens by the
//! accounts' stretches: a transcript names no account, every account's
//! folder links the same `projects/`.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// The agent session as imkr saw it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The agent's own session id, the file's name.
    pub session: String,
    /// `claude`, `codex`, …
    pub tool: String,
    /// The imkr session it runs in, e.g. `verbrauch-sitzungen`.
    pub agent: String,
    /// Who started that session (`laptop:imker/0`), when someone did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// A keeper's session (`imkr keeper`).
    #[serde(default)]
    pub keeper: bool,
    /// When imkr first saw it, ISO 8601 in UTC.
    pub started: String,
    /// Under which account it ran from when, oldest first; the last one
    /// open.
    pub accounts: Vec<Stretch>,
}

/// A stretch of the session in one account.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stretch {
    /// The account as AI Brain names it: the login's name before the `@`,
    /// in small letters (`alice`), not imkr's `standard`.
    pub account: String,
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

/// The folder of the records.
pub fn dir() -> Result<PathBuf> {
    Ok(crate::persist::state_dir()?.join("agent-sessions"))
}

/// What is known of the session where it is seen, see `note`.
pub struct Seen<'a> {
    pub session: &'a str,
    pub tool: &'a str,
    pub account: &'a str,
    pub agent: &'a str,
    pub by: Option<&'a str>,
    pub keeper: bool,
}

/// Notes that `seen.session` runs in `seen.account` at `now` (ISO 8601):
/// a new record, or a new stretch when the account changed. Writes only
/// what changed; says whether it wrote.
pub fn note(dir: &Path, seen: &Seen, now: &str) -> Result<bool> {
    let valid = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if seen.session.is_empty() || !seen.session.chars().all(valid) || seen.session.starts_with('.')
    {
        return Ok(false);
    }
    let path = dir.join(format!("{}.json", seen.session));
    let old: Option<Record> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let mut record = old.clone().unwrap_or_else(|| Record {
        session: seen.session.to_owned(),
        tool: seen.tool.to_owned(),
        started: now.to_owned(),
        ..Record::default()
    });
    seen.agent.clone_into(&mut record.agent);
    record.by = seen.by.map(str::to_owned);
    record.keeper = seen.keeper;
    if record.accounts.last().map(|s| s.account.as_str()) != Some(seen.account) {
        if let Some(last) = record.accounts.last_mut() {
            last.until = Some(now.to_owned());
        }
        record.accounts.push(Stretch {
            account: seen.account.to_owned(),
            from: now.to_owned(),
            until: None,
        });
    }
    if old.as_ref() == Some(&record) {
        return Ok(false);
    }
    std::fs::create_dir_all(dir)?;
    let part = path.with_extension("json.part");
    std::fs::write(&part, serde_json::to_string_pretty(&record)?)?;
    std::fs::rename(&part, &path)?;
    Ok(true)
}

/// `seconds` since 1970 as ISO 8601 in UTC: `2026-11-02T09:12:00Z`.
pub fn iso(seconds: u64) -> String {
    #[expect(
        clippy::cast_possible_wrap,
        reason = "u64::MAX / 86_400 fits in an i64"
    )]
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_iso_in_utc() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_796_204_520), "2026-12-02T09:42:00Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn a_switch_of_the_account_starts_a_new_stretch() {
        let dir = crate::testdir::root().join(format!("imkr-sittings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut seen = Seen {
            session: "518e05aa-6de1",
            tool: "claude",
            account: "department",
            agent: "verbrauch-sitzungen",
            by: Some("laptop:imker/0"),
            keeper: false,
        };
        assert!(note(&dir, &seen, "2026-11-02T09:12:00Z").unwrap());
        // Reported again in the same account: nothing to write.
        assert!(!note(&dir, &seen, "2026-11-02T09:30:00Z").unwrap());
        seen.account = "acme";
        assert!(note(&dir, &seen, "2026-11-02T10:40:00Z").unwrap());
        let text = std::fs::read_to_string(dir.join("518e05aa-6de1.json")).unwrap();
        let record: Record = serde_json::from_str(&text).unwrap();
        assert_eq!(record.started, "2026-11-02T09:12:00Z");
        assert_eq!(record.by.as_deref(), Some("laptop:imker/0"));
        assert_eq!(
            record.accounts,
            [
                Stretch {
                    account: "department".into(),
                    from: "2026-11-02T09:12:00Z".into(),
                    until: Some("2026-11-02T10:40:00Z".into()),
                },
                Stretch {
                    account: "acme".into(),
                    from: "2026-11-02T10:40:00Z".into(),
                    until: None,
                },
            ]
        );
        // A session id that is no file name is left alone.
        seen.session = "../x";
        assert!(!note(&dir, &seen, "2026-11-02T11:00:00Z").unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }
}

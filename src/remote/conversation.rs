//! The conversation of an agent for the apps: a part of it, and live.

use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::{
    EVENT_STREAM, Here, HttpRequest, Response, WATCH_HEARTBEAT, known_machine, load_devices, log,
    same_secret, session_path,
};
use crate::conversation::{Place, Query, Shown};
use crate::layout::PaneId;

/// `GET /api/conversation?session=S&pane=N[&host=H]` and of
/// `conversation::Query` what is asked for: a `conversation::Shown`.
pub(super) fn part(asked: &HashMap<String, String>) -> Response {
    let (place, query) = match wanted(asked) {
        Ok(wanted) => wanted,
        Err(refused) => return refused,
    };
    let shown = place
        .ask(&query)
        .and_then(|shown| Ok(serde_json::to_value(shown)?));
    match shown {
        Ok(shown) => Response::json(&shown),
        Err(e) => Response::error("409 Conflict", &format!("{e:#}")),
    }
}

/// `GET /api/conversation/live`, asked like `part`: a conversation as
/// Server-Sent Events, while the device keeps it open (`open`) and stays
/// paired. The first `conversation` event is what `part` would give, each
/// later one what changed since; with the cursor of the last one it goes on
/// where another stream stopped. What cannot be read is a `problem` event,
/// once.
pub(super) fn live(
    here: &Here,
    request: &HttpRequest,
    out: &mut impl Write,
    open: impl Fn() -> bool,
) -> std::io::Result<()> {
    let Some(device) = request.device(&here.dir) else {
        return Response::error("401 Unauthorized", "not paired").write_to(out);
    };
    let (place, mut query) = match wanted(&request.query) {
        Ok(wanted) => wanted,
        Err(refused) => return refused.write_to(out),
    };
    (query.before, query.entry) = (None, None);
    out.write_all(EVENT_STREAM)?;
    out.flush()?;
    log(
        &request.peer,
        &format!("{} follows a conversation", device.name),
    );
    let paired = || {
        let devices = load_devices(&here.dir);
        devices.iter().any(|d| same_secret(&d.token, &device.token))
    };
    let mut told = Told::default();
    let mut checked = Instant::now();
    while open() {
        if checked.elapsed() >= Duration::from_secs(1) {
            if !paired() {
                break;
            }
            checked = Instant::now();
        }
        let more = told.tell(place.ask(&query), &mut query, out)?;
        out.flush()?;
        if !more {
            std::thread::sleep(place.pause());
        }
    }
    log(&request.peer, &format!("{} stopped following", device.name));
    Ok(())
}

/// What a stream sent last, and when.
struct Told {
    shown: Option<Shown>,
    problem: Option<String>,
    at: Instant,
}

impl Default for Told {
    fn default() -> Self {
        Self {
            shown: None,
            problem: None,
            at: Instant::now(),
        }
    }
}

impl Told {
    /// Sends `answer` when it has news, else now and then a comment, which
    /// keeps the connection. Returns whether there is more at once.
    fn tell(
        &mut self,
        answer: Result<Shown>,
        query: &mut Query,
        out: &mut impl Write,
    ) -> std::io::Result<bool> {
        let mut more = false;
        match answer {
            Ok(shown) => {
                let over = self.problem.take().is_some();
                query.since.clone_from(&shown.page.cursor);
                // Without news it still says that the problem is over.
                if over || shown.is_news(self.shown.as_ref()) {
                    let data = serde_json::to_string(&shown).map_err(std::io::Error::other)?;
                    write!(out, "event: conversation\ndata: {data}\n\n")?;
                    self.at = Instant::now();
                }
                more = shown.page.more;
                self.shown = Some(shown);
            }
            Err(e) => {
                let said = format!("{e:#}");
                if self.problem.as_ref() != Some(&said) {
                    let data = serde_json::json!({ "error": said });
                    write!(out, "event: problem\ndata: {data}\n\n")?;
                    self.at = Instant::now();
                    self.problem = Some(said);
                }
            }
        }
        if self.at.elapsed() >= WATCH_HEARTBEAT {
            out.write_all(b":\n\n")?;
            self.at = Instant::now();
        }
        Ok(more)
    }
}

/// The pane and the part of its conversation a request names, or what it is
/// refused with.
fn wanted(asked: &HashMap<String, String>) -> Result<(Place, Query), Response> {
    let missing = || Response::error("400 Bad Request", "expected session, pane");
    let session = asked.get("session").ok_or_else(missing)?;
    let pane: PaneId = number(asked, "pane")?.ok_or_else(missing)?;
    let query = Query {
        since: asked.get("since").cloned(),
        before: number(asked, "before")?,
        entry: number(asked, "entry")?,
        limit: number(asked, "limit")?,
    };
    let host = asked.get("host").filter(|host| !host.is_empty());
    let place = match host {
        Some(host) => known_machine(host, session).map(|()| Place::There {
            machine: host.clone(),
            session: session.clone(),
            who: format!("{pane}"),
        }),
        None => session_path(session)
            .map(|path| Place::Here(path, pane))
            .context("no such session"),
    };
    match place {
        Ok(place) => Ok((place, query)),
        Err(e) => Err(Response::error("409 Conflict", &format!("{e:#}"))),
    }
}

/// The number a request gives as `name`, if it does.
fn number<T: std::str::FromStr>(
    asked: &HashMap<String, String>,
    name: &str,
) -> Result<Option<T>, Response> {
    let number = asked.get(name).map(|given| given.parse()).transpose();
    number.map_err(|_| Response::error("400 Bad Request", &format!("{name} is no such number")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{Page, Source};

    fn told(told: &mut Told, answer: Result<Shown>, query: &mut Query) -> String {
        let mut out = Vec::new();
        told.tell(answer, query, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_stream_sends_only_news_and_goes_on_from_its_cursor() {
        let shown = |fresh: bool, cursor: &str, state: &str| Shown {
            state: Some(state.into()),
            source: Source::Transcript,
            page: Page {
                fresh,
                cursor: Some(cursor.into()),
                ..Page::default()
            },
            ..Shown::default()
        };
        let (mut stream, mut query) = (Told::default(), Query::default());
        let first = told(&mut stream, Ok(shown(true, "a:1", "working")), &mut query);
        assert!(first.starts_with("event: conversation\ndata: {"), "{first}");
        assert_eq!(query.since.as_deref(), Some("a:1"));
        // Bytes that told nothing move the cursor alone.
        assert_eq!(
            told(&mut stream, Ok(shown(false, "a:2", "working")), &mut query),
            ""
        );
        assert_eq!(query.since.as_deref(), Some("a:2"));
        let done = told(&mut stream, Ok(shown(false, "a:2", "done")), &mut query);
        assert!(done.contains("\"done\""), "{done}");

        let gone = || Err(anyhow::anyhow!("no pane 3"));
        let problem = told(&mut stream, gone(), &mut query);
        assert_eq!(
            problem,
            "event: problem\ndata: {\"error\":\"no pane 3\"}\n\n"
        );
        assert_eq!(told(&mut stream, gone(), &mut query), "", "said once");

        // Off the screen the same words are told once as well.
        let screen = || Shown {
            source: Source::Screen,
            page: Page {
                fresh: true,
                ..Page::default()
            },
            ..Shown::default()
        };
        let first = told(&mut stream, Ok(screen()), &mut query);
        assert!(first.contains("\"screen\""), "{first}");
        assert_eq!(told(&mut stream, Ok(screen()), &mut query), "");
    }

    #[test]
    fn a_problem_that_is_over_is_told() {
        let shown = || Shown {
            source: Source::Transcript,
            page: Page {
                cursor: Some("a:1".into()),
                ..Page::default()
            },
            ..Shown::default()
        };
        let (mut stream, mut query) = (Told::default(), Query::default());
        told(&mut stream, Ok(shown()), &mut query);
        assert!(
            told(&mut stream, Err(anyhow::anyhow!("no answer")), &mut query).contains("problem")
        );
        assert_ne!(
            told(&mut stream, Ok(shown()), &mut query),
            "",
            "the device still shows the problem"
        );
    }

    #[test]
    fn a_part_that_is_no_number_is_refused() {
        let asked = |name: &str, value: &str| {
            let asked = [("session", "work"), ("pane", "1"), (name, value)];
            part(&asked.map(|(k, v)| (k.to_owned(), v.to_owned())).into()).status
        };
        assert_eq!(asked("pane", "x"), "400 Bad Request");
        assert_eq!(asked("entry", "x"), "400 Bad Request");
        assert_eq!(asked("before", "-1"), "400 Bad Request");
    }

    #[test]
    fn a_request_that_names_no_pane_or_session_is_refused() {
        let asked = |fields: &[(&str, &str)]| {
            let fields = fields
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
            part(&fields.collect()).status
        };
        assert_eq!(asked(&[]), "400 Bad Request");
        assert_eq!(asked(&[("session", "work")]), "400 Bad Request");
        assert_eq!(
            asked(&[("session", "work"), ("pane", "-1")]),
            "400 Bad Request"
        );
        for session in ["../work", "/tmp/x", ""] {
            let status = asked(&[("session", session), ("pane", "1")]);
            assert_eq!(status, "409 Conflict", "{session:?}");
        }
    }
}

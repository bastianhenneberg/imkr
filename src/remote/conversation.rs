//! The conversation of an agent for the apps: a part of it, and live.

use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::{
    EVENT_STREAM, Here, HttpRequest, Response, WATCH_HEARTBEAT, known_machine, load_devices, log,
    same_secret, session_path,
};
use crate::conversation::{Entry, Place, Query, Shown, Source, What};
use crate::layout::PaneId;

/// `GET /api/conversation?session=S&pane=N[&host=H][&brief=1]` and of
/// `conversation::Query` what is asked for: a `conversation::Shown`.
pub(super) fn part(asked: &HashMap<String, String>) -> Response {
    let (wanted, query) = match wanted(asked) {
        Ok(wanted) => wanted,
        Err(refused) => return refused,
    };
    let shown = wanted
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
    let (wanted, mut query) = match wanted(&request.query) {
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
        let more = told.tell(wanted.ask(&query), &mut query, out)?;
        out.flush()?;
        if !more {
            std::thread::sleep(wanted.place.pause());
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

/// Whose conversation a request names, and how much of it.
struct Wanted {
    place: Place,
    /// Only what a list shows, for a device that may be on a slow line.
    brief: bool,
}

impl Wanted {
    fn ask(&self, query: &Query) -> Result<Shown> {
        let mut shown = self.place.ask(query)?;
        if self.brief {
            shorten(&mut shown, query.entry.is_some());
        }
        Ok(shown)
    }
}

/// How many entries a brief part has at most, and how much of the words of
/// each, in bytes. Together with `WHOLE` what a device has to hold.
const BRIEF: usize = 60;
const BRIEF_WORDS: usize = 16 * 1024;
/// How much of what a call was given a brief part has, in bytes: a command
/// to know it by.
const BRIEF_INPUT: usize = 300;
/// How much of each text of a single entry a device gets, in bytes.
const WHOLE: usize = 256 * 1024;

/// Leaves out of `shown` what a list does not show, which is most of it:
/// what the tools gave back and the changes of the files. What is missing
/// is counted in `Entry::cut`, and had by asking for the entry (`whole`).
fn shorten(shown: &mut Shown, whole: bool) {
    // Off a transcript it is among the entries already.
    if shown.source == Source::Transcript {
        shown.page.answer = None;
    }
    for entry in &mut shown.page.entries {
        let (words, input, more) = if whole {
            (WHOLE, WHOLE, WHOLE)
        } else {
            (BRIEF_WORDS, BRIEF_INPUT, 0)
        };
        shorten_entry(entry, words, input, more);
    }
}

/// Cuts the words of `entry` to `words` bytes, what a call was given to
/// `input`, and its result and the changes of its files to `more` each.
fn shorten_entry(entry: &mut Entry, words: usize, input: usize, more: usize) {
    let mut cut = 0;
    let mut short = |text: &mut String, most: usize| {
        let was = text.len();
        text.truncate(text.floor_char_boundary(most));
        cut += was - text.len();
    };
    match &mut entry.what {
        What::Prompt { text, .. }
        | What::Said { text, .. }
        | What::Thought { text, .. }
        | What::Note { text, .. } => short(text, words),
        What::Call(call) => {
            short(&mut call.input, input);
            short(&mut call.result, more);
            let mut left = more;
            for file in &mut call.files {
                short(&mut file.patch, left);
                left -= file.patch.len();
            }
        }
        What::Unknown => {}
    }
    entry.cut += cut;
}

/// The pane and the part of its conversation a request names, or what it is
/// refused with.
fn wanted(asked: &HashMap<String, String>) -> Result<(Wanted, Query), Response> {
    let missing = || Response::error("400 Bad Request", "expected session, pane");
    let session = asked.get("session").ok_or_else(missing)?;
    let pane: PaneId = number(asked, "pane")?.ok_or_else(missing)?;
    let (brief, query) = asked_part(asked)?;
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
        Ok(place) => Ok((Wanted { place, brief }, query)),
        Err(e) => Err(Response::error("409 Conflict", &format!("{e:#}"))),
    }
}

/// Which part of a conversation a request asks for, and whether in brief.
fn asked_part(asked: &HashMap<String, String>) -> Result<(bool, Query), Response> {
    let brief = asked.get("brief").is_some_and(|brief| brief == "1");
    let limit: Option<usize> = number(asked, "limit")?;
    let query = Query {
        since: asked.get("since").cloned(),
        before: number(asked, "before")?,
        entry: number(asked, "entry")?,
        limit: if brief {
            Some(limit.unwrap_or(BRIEF).min(BRIEF))
        } else {
            limit
        },
    };
    Ok((brief, query))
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
    use crate::conversation::{Answer, Call, Page};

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

    fn shown_with(what: What) -> Shown {
        Shown {
            source: Source::Transcript,
            page: Page {
                answer: Some(Answer {
                    entry: "a".into(),
                    turn: String::new(),
                    at: 0,
                    text: "twice".into(),
                    cut: 0,
                    done: true,
                }),
                entries: vec![Entry {
                    id: "a".into(),
                    order: 1,
                    rev: 1,
                    turn: String::new(),
                    at: 0,
                    gone: false,
                    cut: 7,
                    what,
                }],
                ..Page::default()
            },
            ..Shown::default()
        }
    }

    fn a_call() -> What {
        let change = serde_json::json!({
            "path": "src/a.rs",
            "added": 3,
            "removed": 1,
            "patch": "+".repeat(200 * 1024),
        });
        let call: Call = serde_json::from_value(serde_json::json!({
            "tool": "Edit",
            "state": "done",
            "input": "ü".repeat(1000),
            "result": "r".repeat(5000),
            "files": [change, change],
        }))
        .unwrap();
        What::Call(Box::new(call))
    }

    fn call_of(shown: &Shown) -> &Call {
        match &shown.page.entries[0].what {
            What::Call(call) => call,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_brief_part_has_no_more_than_a_list_shows() {
        let mut shown = shown_with(a_call());
        shorten(&mut shown, false);
        assert_eq!(shown.page.answer, None, "it is an entry too");
        let call = call_of(&shown);
        assert_eq!(call.input, "ü".repeat(150));
        assert_eq!(call.result, "");
        let file = &call.files[0];
        assert_eq!((file.patch.as_str(), file.added, file.removed), ("", 3, 1));
        let cut = 7 + (2000 - 300) + 5000 + 2 * 200 * 1024;
        assert_eq!(shown.page.entries[0].cut, cut);

        let said = What::Said {
            text: "w".repeat(20_000),
            last: true,
        };
        let mut shown = shown_with(said);
        shorten(&mut shown, false);
        assert_eq!(shown.page.entries[0].cut, 7 + 20_000 - BRIEF_WORDS);
    }

    /// The patches share the room: a call may have changed any number of files.
    #[test]
    fn a_single_entry_for_a_device_has_an_end() {
        let mut shown = shown_with(a_call());
        shorten(&mut shown, true);
        let call = call_of(&shown);
        assert_eq!((call.input.len(), call.result.len()), (2000, 5000));
        let patches: usize = call.files.iter().map(|f| f.patch.len()).sum();
        assert_eq!(patches, WHOLE);
        assert_eq!(shown.page.entries[0].cut, 7 + 400 * 1024 - WHOLE);
    }

    /// Without a transcript these are the only words there are.
    #[test]
    fn the_words_off_a_screen_stay_in_a_brief_part() {
        let mut shown = shown_with(a_call());
        shown.source = Source::Screen;
        shorten(&mut shown, false);
        assert_eq!(shown.page.answer.unwrap().text, "twice");
    }

    #[test]
    fn only_a_brief_part_has_fewer_entries() {
        let limit = |fields: &[(&str, &str)]| {
            let asked = fields
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()));
            let asked = asked_part(&asked.collect());
            asked.map(|(brief, query)| (brief, query.limit)).ok()
        };
        assert_eq!(limit(&[]), Some((false, None)));
        assert_eq!(limit(&[("limit", "400")]), Some((false, Some(400))));
        assert_eq!(limit(&[("brief", "1")]), Some((true, Some(60))));
        assert_eq!(
            limit(&[("brief", "1"), ("limit", "400")]),
            Some((true, Some(60)))
        );
        assert_eq!(
            limit(&[("brief", "1"), ("limit", "5")]),
            Some((true, Some(5)))
        );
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

//! The conversation of an agent followed on `imkr remote`
//! (`/api/conversation/live`): the network around [`TalkLog`]. The app keeps
//! a [`TalkWatch`] open only while the conversation is on screen; the same
//! for Android and the Apple app.

use std::fmt::Write as _;
use std::io::{BufReader, Read};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;

use crate::client::{ClientError, ImkrClient, Paired};
use crate::live::next_frame;
use crate::talk::{Talk, TalkLog, TalkWhole, prose};
use crate::watch::{Watching, encode, lock, lost_stream, not_understood, open_stream, stop_stream};

/// The machine sends a comment at least every 15 s, as for a watched pane:
/// longer without a word, the connection is gone.
const SILENCE: Duration = Duration::from_secs(40);
/// The longest line of the stream: 60 entries of 16 KiB, each character
/// of them six bytes in JSON at worst.
const MAX_LINE: u64 = 8 * 1024 * 1024;
/// How many entries are asked for at once: the machine gives a device no more.
const PAGE: usize = 60;

/// What came for a watched conversation.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TalkUpdate {
    /// The conversation as it is now.
    Now { talk: Talk },
    /// It cannot be read now: the machine's words. It follows when it can
    /// again.
    Problem { detail: String },
}

/// The conversation of one agent of a paired machine, watched live.
#[derive(uniffi::Object)]
pub struct TalkWatch {
    paired: Paired,
    client: ImkrClient,
    /// Which pane, for a query.
    place: String,
    state: Mutex<Watching>,
    /// The open stream: only [`TalkWatch::next`] takes it.
    open: Mutex<Option<BufReader<Box<dyn Read + Send>>>>,
    /// Never held while waiting for the network. Shared with the watches
    /// that go on from here.
    log: Arc<Mutex<TalkLog>>,
}

impl std::fmt::Debug for TalkWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TalkWatch")
            .field("host", &self.paired.host)
            .field("place", &self.place)
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl TalkWatch {
    /// Watches the conversation in pane `pane` of `session` on the machine
    /// of `paired` (on the machine `host` behind it, if given). Connects at
    /// the first [`TalkWatch::next`].
    #[uniffi::constructor]
    pub fn new(paired: Paired, host: Option<String>, session: &str, pane: u64) -> Self {
        Self {
            client: ImkrClient::new(paired.clone()),
            paired,
            place: place(host, session, pane),
            state: Mutex::new(Watching::default()),
            open: Mutex::new(None),
            log: Arc::default(),
        }
    }

    /// A watch that goes on where this one is, also once this one is
    /// stopped: what was read stays. For an app that was away.
    #[must_use]
    pub fn again(&self) -> Self {
        Self {
            client: ImkrClient::new(self.paired.clone()),
            paired: self.paired.clone(),
            place: self.place.clone(),
            state: Mutex::new(Watching::default()),
            open: Mutex::new(None),
            log: Arc::clone(&self.log),
        }
    }

    /// Waits for the conversation to change, connecting first if it has to;
    /// then it goes on where the last connection ended. `None` after
    /// [`TalkWatch::stop`]. An error ends the connection; the next call
    /// connects again. A machine too old to tell it answers `Server` with
    /// status 404: show the terminal instead.
    pub fn next(&self) -> Result<Option<TalkUpdate>, ClientError> {
        let mut open = lock(&self.open);
        if lock(&self.state).stopped {
            return Ok(None);
        }
        if open.is_none() {
            let Some(reader) = open_stream(
                &self.paired,
                &self.target(),
                SILENCE,
                "the machine's imkr is too old to tell a conversation",
                &self.state,
            )?
            else {
                return Ok(None);
            };
            *open = Some(reader);
        }
        let Some(reader) = open.as_mut() else {
            return Ok(None);
        };
        let update = self.read(reader);
        if update.is_err() {
            *open = None;
            if lost_stream(&self.state) {
                return Ok(None);
            }
        }
        update.map(Some)
    }

    /// Gets what was said before the first row, and gives the whole with it.
    /// From another thread than the one waiting in [`TalkWatch::next`].
    pub fn older(&self) -> Result<Talk, ClientError> {
        let before = {
            let log = lock(&self.log);
            match log.before() {
                Some(before) => before,
                None => return Ok(log.talk()),
            }
        };
        let path = format!(
            "api/conversation?{}&brief=1&limit={PAGE}&before={}",
            self.place, before.order
        );
        let page = self.client.get(&path)?;
        let mut log = lock(&self.log);
        log.take_older_json(&before, &page)?;
        Ok(log.talk())
    }

    /// Ends watching; a waiting or later [`TalkWatch::next`] gives `None`.
    pub fn stop(&self) {
        stop_stream(&self.state);
    }
}

impl TalkWatch {
    fn target(&self) -> String {
        let mut target = format!("/api/conversation/live?{}&brief=1&limit={PAGE}", self.place);
        if let Some(cursor) = lock(&self.log).cursor() {
            let _ = write!(target, "&since={}", encode(cursor));
        }
        target
    }

    fn read(
        &self,
        reader: &mut BufReader<Box<dyn Read + Send>>,
    ) -> Result<TalkUpdate, ClientError> {
        #[derive(Deserialize)]
        struct Said {
            error: String,
        }
        loop {
            let frame = next_frame(reader, MAX_LINE).map_err(|reason| ClientError::Server {
                status: 200,
                detail: format!("watching ended: {reason}"),
            })?;
            match frame.event.as_str() {
                "conversation" => {
                    let mut log = lock(&self.log);
                    log.take_json(&frame.data)?;
                    return Ok(TalkUpdate::Now { talk: log.talk() });
                }
                "problem" => {
                    let said: Said =
                        serde_json::from_str(&frame.data).map_err(|_| not_understood(200))?;
                    return Ok(TalkUpdate::Problem {
                        detail: prose(&said.error),
                    });
                }
                // What a newer imkr sends besides: not for this app.
                _ => {}
            }
        }
    }
}

/// The row or step at `order` with all its texts.
pub(crate) fn whole(
    client: &ImkrClient,
    host: Option<String>,
    session: &str,
    pane: u64,
    order: u64,
) -> Result<TalkWhole, ClientError> {
    let path = format!(
        "api/conversation?{}&brief=1&entry={order}",
        place(host, session, pane)
    );
    TalkWhole::from_json(&client.get(&path)?)
}

fn place(host: Option<String>, session: &str, pane: u64) -> String {
    let mut place = format!("session={}&pane={pane}", encode(session));
    if let Some(host) = host {
        let _ = write!(place, "&host={}", encode(&host));
    }
    place
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::talk::tests::{call, ids, prompt};
    use serde_json::{Value, json};
    use std::io::{BufRead, Write};
    use std::net::{TcpListener, TcpStream};

    fn paired(port: u16) -> Paired {
        Paired {
            token: "0123456789abcdef".repeat(4),
            name: "phone".into(),
            machine: "proofbox".into(),
            host: "127.0.0.1".into(),
            port,
            fingerprint: None,
        }
    }

    /// The request line, its head read to the end.
    fn asked(stream: &TcpStream) -> String {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut first = String::new();
        reader.read_line(&mut first).unwrap();
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            reader.read_line(&mut line).unwrap();
        }
        first
    }

    /// Answers one connection after the other, and gives what was asked.
    fn machine(answers: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            answers
                .into_iter()
                .map(|answer| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let first = asked(&stream);
                    stream.write_all(answer.as_bytes()).unwrap();
                    first
                })
                .collect()
        });
        (port, served)
    }

    fn stream_of(page: &Value) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
             event: conversation\ndata: {page}\n\n"
        )
    }

    #[test]
    fn a_lost_connection_goes_on_where_it_ended() {
        let first = json!({"source": "transcript", "id": "a", "cursor": "a:1/2", "fresh": true,
                           "older": false, "entries": [prompt(1, "one")]});
        let second = json!({"source": "transcript", "id": "a", "cursor": "a:2", "fresh": false,
                            "older": false, "entries": [prompt(2, "two")]});
        let (port, served) = machine(vec![stream_of(&first), stream_of(&second)]);
        let watch = TalkWatch::new(paired(port), Some("lap top".into()), "w", 3);
        assert!(matches!(watch.next(), Ok(Some(TalkUpdate::Now { .. }))));
        assert!(watch.next().is_err(), "the machine hung up");
        let Ok(Some(TalkUpdate::Now { talk })) = watch.next() else {
            panic!("connects again");
        };
        assert_eq!(ids(&talk), ["row-e1", "row-e2"]);
        watch.stop();
        assert_eq!(watch.next(), Ok(None));
        let asked = served.join().unwrap();
        let place = "/api/conversation/live?session=w&pane=3&host=lap%20top&brief=1&limit=60";
        assert_eq!(asked[0], format!("GET {place} HTTP/1.1\r\n"));
        assert_eq!(
            asked[1],
            format!("GET {place}&since=a%3A1%2F2 HTTP/1.1\r\n")
        );
    }

    #[test]
    fn a_stopped_watch_is_gone_on_from() {
        let page = |n: u64, cursor: &str, fresh: bool| {
            stream_of(
                &json!({"source": "transcript", "id": "a", "cursor": cursor, "fresh": fresh,
                         "older": false, "entries": [prompt(n, "x")]}),
            )
        };
        let (port, served) = machine(vec![page(1, "a1", true), page(2, "a2", false)]);
        let watch = TalkWatch::new(paired(port), None, "w", 3);
        assert!(watch.next().unwrap().is_some());
        watch.stop();
        let later = watch.again();
        let Ok(Some(TalkUpdate::Now { talk })) = later.next() else {
            panic!("goes on");
        };
        assert_eq!(ids(&talk), ["row-e1", "row-e2"]);
        assert_eq!(watch.next(), Ok(None), "this one stays stopped");
        assert!(served.join().unwrap()[1].contains("&since=a1 "));
    }

    #[test]
    fn a_machine_too_old_is_told_apart() {
        let none = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
        let (port, served) = machine(vec![none.to_owned()]);
        let watch = TalkWatch::new(paired(port), None, "w", 3);
        let said = watch.next();
        assert!(
            matches!(said, Err(ClientError::Server { status: 404, .. })),
            "{said:?}"
        );
        served.join().unwrap();
    }

    #[test]
    fn a_step_is_asked_for_whole() {
        let files = json!([{"path": "a.rs", "added": 1, "removed": 0, "patch": "+new\n"}]);
        let page = json!({"source": "transcript", "id": "a", "older": false,
                          "entries": [call(7, "done", &files)]})
        .to_string();
        let answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{page}",
            page.len()
        );
        let (port, served) = machine(vec![answer]);
        let client = ImkrClient::new(paired(port));
        let whole = client.talk_entry(None, "w", 3, 7).unwrap();
        assert!(
            matches!(&whole, TalkWhole::Step { input, files, cut: false, .. }
                     if input == "make" && files[0].lines.len() == 1),
            "{whole:?}"
        );
        let asked = served.join().unwrap();
        assert!(asked[0].contains("brief=1&entry=7 "), "{asked:?}");
    }
}

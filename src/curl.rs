//! Talking to addresses outside imkr goes through curl: it does HTTPS with
//! the system's certificates, redirects, proxies and chunked answers right,
//! and is there on Linux, macOS and Windows 10 on. What is secret, an
//! address or a key, goes into curl's config, never on its command line,
//! where every account on the machine reads it (`ps`).

use std::io::{Read, Write};
use std::net::IpAddr;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

/// Why nothing of the user's may go to `address`, if so: plain http only
/// reaches this machine or one in the user's VPN. Anywhere else everyone on
/// the way could read it. A name other than `localhost` does not say where
/// it leads, so it takes https. The address is not in the message: it may
/// be the secret itself.
pub fn refuse_readable(address: &str) -> Result<(), &'static str> {
    let Some((scheme, rest)) = address.split_once("://") else {
        return Err("the address has to begin with https:// or http://");
    };
    if scheme.eq_ignore_ascii_case("https") {
        return Ok(());
    }
    if !scheme.eq_ignore_ascii_case("http") {
        return Err("the address is neither https:// nor http://");
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[').and_then(|h| h.split_once(']')) {
        Some(parts) => parts,
        None => authority.split_at(authority.find(':').unwrap_or(authority.len())),
    };
    // Only a port may follow the host, a user in front of it hides which
    // one it is.
    let alone = port.strip_prefix(':').map_or(port.is_empty(), |port| {
        port.bytes().all(|b| b.is_ascii_digit())
    });
    let inside = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| {
            let ip = ip.to_canonical();
            ip.is_loopback() || crate::machines::in_vpn(&ip.to_string())
        });
    if inside && alone {
        return Ok(());
    }
    Err(
        "plain http goes only to this machine or into your VPN (100.64.0.0/10), elsewhere \
         everyone on the way can read it: use https://, or that machine's 100.x address",
    )
}

/// The lines of curl's config for `address`: as the one address it is, past
/// any proxy if it is plain http. That stays on this machine or in the VPN
/// (`refuse_readable`), and a proxy on the way would read it.
pub fn to(address: &str) -> String {
    let plain = address
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http:"));
    let direct = if plain { "noproxy = \"*\"\n" } else { "" };
    format!("globoff\n{direct}url = {}\n", quote(address))
}

/// curl's exit code when `max-time` ran out.
pub const TIMED_OUT: i32 = 28;

/// `value` quoted the way curl's config reads it.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What curl gave back: its exit code, what it wrote and what it said.
pub struct Ran {
    /// `None` when a signal ended it.
    pub exit: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Ran {
    /// Whether the exchange took place, whatever the status of the answer.
    pub fn ran(&self) -> bool {
        self.exit == Some(0)
    }

    /// Why it did not, in curl's words.
    pub fn complaint(&self) -> String {
        let said = self.stderr.trim().trim_start_matches("curl: ");
        match (said.is_empty(), self.exit) {
            (false, _) => said.to_owned(),
            (true, Some(code)) => format!("curl ended with {code}"),
            (true, None) => "curl was stopped".to_owned(),
        }
    }

    /// The body and the status, for a config whose `write-out` puts a line
    /// break and `%{http_code}` after the body.
    pub fn body_and_status(&self) -> Result<(String, u16), String> {
        let text = String::from_utf8_lossy(&self.stdout);
        let (body, status) = text.rsplit_once('\n').ok_or("no HTTP answer")?;
        let status = status
            .trim()
            .parse()
            .ok()
            .filter(|s| *s != 0)
            .ok_or("no HTTP answer")?;
        Ok((body.to_owned(), status))
    }
}

/// Runs curl with `config` (its config file's lines) and `body` on its
/// stdin, both from memory, and waits for it.
pub fn run(config: &str, body: &[u8]) -> Result<Ran> {
    let (config_end, mut command) = with_config()?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("curl is needed for this")?;
    // The parent's copy of the reading end goes, so curl sees the end of it.
    drop(command);
    let mut config_end = config_end;
    config_end.write_all(config.as_bytes())?;
    drop(config_end);
    // Written while curl's answers are read: neither side waits on the other.
    let mut stdin = child.stdin.take().context("curl's stdin")?;
    let mut stdout = child.stdout.take().context("curl's stdout")?;
    let mut stderr = child.stderr.take().context("curl's stderr")?;
    let (out, err) = std::thread::scope(|scope| {
        let feeding = scope.spawn(move || {
            let _ = stdin.write_all(body);
        });
        let erring = scope.spawn(move || {
            let mut said = Vec::new();
            let _ = stderr.read_to_end(&mut said);
            said
        });
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let _ = feeding.join();
        (out, erring.join().unwrap_or_default())
    });
    let status = child.wait()?;
    Ok(Ran {
        exit: status.code(),
        stdout: out,
        stderr: String::from_utf8_lossy(&err).into_owned(),
    })
}

/// curl, told to read its config from a pipe of its own, and the end to
/// write it into: stdin stays free for a body. The one place that depends
/// on the system: a Unix child inherits the pipe as `/dev/fd/3`. On Windows
/// the config would go some other way (a file only this user reads), the
/// body still on stdin.
fn with_config() -> Result<(std::io::PipeWriter, Command)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (reading, writing) = std::io::pipe()?;
    let fd = reading.as_raw_fd();
    let mut command = Command::new("curl");
    command.args(["--config", "/dev/fd/3"]);
    // SAFETY: dup2 and fcntl are async-signal-safe; they put the reading
    // end at fd 3 without close-on-exec, in the child only. Already at 3,
    // dup2 would change nothing and leave the flag on. `reading` lives in
    // the closure until `command` is dropped, after the spawn.
    unsafe {
        command.pre_exec(move || {
            let _keep = &reading;
            let done = if fd == 3 {
                libc::fcntl(3, libc::F_SETFD, 0)
            } else {
                libc::dup2(fd, 3)
            };
            if done == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok((writing, command))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_goes_to_one_host_near_by() {
        for near in [
            "http://127.0.0.1:80/x",
            "HTTP://LocalHost",
            "http://[::1]:9000?x",
            "http://100.64.1.2/",
        ] {
            assert_eq!(refuse_readable(near), Ok(()), "{near}");
            assert!(to(near).contains("noproxy"), "{near}");
        }
        for far in [
            "http://[::1]{:1/x,@192.168.1.5:80/y}",
            "http://[::1]x/",
            "http://127.0.0.1:80@192.168.1.5/",
            "http://127.0.0.1:{1,2}/",
            "http://u@127.0.0.1/",
            "http://100.64.1.2.example/",
        ] {
            assert!(refuse_readable(far).is_err(), "{far}");
        }
        // The user's proxy may be the only way out for these.
        assert!(!to("https://ntfy.sh/x").contains("noproxy"));
    }

    #[test]
    fn a_value_is_quoted_for_curls_config() {
        assert_eq!(quote("a \"b\"\\c\nd\te"), "\"a \\\"b\\\"\\\\c\\nd\\te\"");
    }

    /// The config arrives through the pipe and the body through stdin, both
    /// whole: curl reads a `file://` address from the config and posts
    /// nothing, and echoes stdin back through `--data-binary`'s twin, `-T`.
    #[test]
    fn config_through_the_pipe_and_body_through_stdin() {
        let dir = crate::testdir::root().join(format!("imkr-curl-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("got");
        // Four mebibytes: more than a pipe holds, so both ends must flow.
        let body: Vec<u8> = (0..4 * 1024 * 1024u32)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        let config = format!(
            "silent\nshow-error\nupload-file = \"-\"\nurl = {}\n",
            quote(&format!("file://{}", out.display()))
        );
        let ran = run(&config, &body).unwrap();
        assert!(ran.ran(), "{}", ran.complaint());
        assert_eq!(std::fs::read(&out).unwrap(), body);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn body_and_status_are_split_at_the_last_line() {
        let ran = |out: &str| Ran {
            exit: Some(0),
            stdout: out.as_bytes().to_vec(),
            stderr: String::new(),
        };
        assert_eq!(
            ran("{\"text\":\"a\nb\"}\n200").body_and_status(),
            Ok(("{\"text\":\"a\nb\"}".to_owned(), 200))
        );
        assert!(ran("\n000").body_and_status().is_err());
        assert!(ran("nothing").body_and_status().is_err());
    }
}

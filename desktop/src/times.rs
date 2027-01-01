//! How fast the window is, written to the file `IMKR_DESKTOP_TIMES` names:
//! times, memory and load, never anything of a session.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How often a line is added.
pub const EVERY: Duration = Duration::from_secs(10);

pub struct Times {
    file: PathBuf,
    /// What does not change: the graphics card, the scaling.
    about: String,
    lines: String,
    started: Instant,
    since: Instant,
    /// Of this process, when the current line began.
    worked: Option<Duration>,
    paints: Vec<Duration>,
    echoes: Vec<Duration>,
    /// A key went out, its echo is not on the screen yet.
    typed: Option<Instant>,
}

impl Times {
    /// `None` unless the user asked for it.
    pub fn from_env() -> Option<Self> {
        let file = std::env::var_os("IMKR_DESKTOP_TIMES").filter(|file| !file.is_empty())?;
        Some(Self::new(file.into()))
    }

    fn new(file: PathBuf) -> Self {
        let now = Instant::now();
        Self {
            file,
            about: String::new(),
            lines: String::new(),
            started: now,
            since: now,
            worked: process::worked(),
            paints: Vec::new(),
            echoes: Vec::new(),
            typed: None,
        }
    }

    pub fn about(&mut self, about: String) {
        self.about = about;
    }

    pub fn key(&mut self) {
        self.typed.get_or_insert_with(Instant::now);
    }

    /// A picture that was complete at `drawn` was painted since `began`.
    pub fn painted(&mut self, began: Instant, drawn: Instant) {
        self.paints.push(began.elapsed());
        // The first picture after the key. It can be another program's.
        if self.typed.is_some_and(|typed| typed < drawn)
            && let Some(typed) = self.typed.take()
        {
            self.echoes.push(typed.elapsed());
        }
    }

    /// Ends the line and writes the file anew.
    pub fn write(&mut self) {
        let over = self.since.elapsed();
        let worked = process::worked();
        let load = match (self.worked, worked) {
            (Some(before), Some(now)) => {
                let share = now.saturating_sub(before).as_secs_f64() / over.as_secs_f64();
                format!("{:.1}", share * 100.)
            }
            _ => "?".to_owned(),
        };
        let memory = process::memory().map_or_else(|| "?".to_owned(), |mb| mb.to_string());
        let _ = writeln!(
            self.lines,
            "{:>6} {load:>6} {memory:>7} {} {}",
            self.started.elapsed().as_secs(),
            summary(&mut self.paints),
            summary(&mut self.echoes)
        );
        self.since = Instant::now();
        self.worked = worked;
        self.paints.clear();
        self.echoes.clear();
        let text = format!(
            "imkr-desktop {}\n{}\n\n\
             One line every {} s. Times in ms: how many, half of them under, 95 % under, longest.\n\
             second  cpu %      MB | pictures painted              | key pressed to painted\n{}",
            env!("CARGO_PKG_VERSION"),
            self.about,
            EVERY.as_secs(),
            self.lines
        );
        if let Err(e) = std::fs::write(&self.file, text) {
            eprintln!("imkr-desktop: {}: {e}", self.file.display());
        }
    }
}

fn summary(times: &mut [Duration]) -> String {
    times.sort_unstable();
    let share = |percent: usize| {
        let at = times.len().saturating_sub(1) * percent / 100;
        times.get(at).map_or(0., |time| time.as_secs_f64() * 1000.)
    };
    format!(
        "| {:>5} {:>7.2} {:>7.2} {:>7.2}",
        times.len(),
        share(50),
        share(95),
        share(100)
    )
}

/// What the system knows of this process. Only Linux is asked so far.
mod process {
    use std::time::Duration;

    /// The processor time used so far, by all threads.
    pub fn worked() -> Option<Duration> {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        worked_in(&stat)
    }

    /// Ticks are 100 to a second on every Linux there is today.
    fn worked_in(stat: &str) -> Option<Duration> {
        // The name in brackets may hold blanks; utime and stime are the
        // 14th and 15th field, the 12th and 13th behind it.
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace().skip(11);
        let mut ticks = || fields.next()?.parse::<u64>().ok();
        Some(Duration::from_millis((ticks()? + ticks()?) * 10))
    }

    /// The memory in use, in MB.
    pub fn memory() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
        let kb: u64 = line.split_whitespace().next()?.parse().ok()?;
        Some(kb / 1024)
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn the_time_worked_is_read_past_a_name_with_blanks() {
            let stat = "7 (a ) b) S 1 2 3 4 5 6 7 8 9 10 250 50 0 0 20 0";
            let worked = super::worked_in(stat).unwrap();
            assert_eq!(worked.as_secs(), 3);
            assert_eq!(super::worked_in("7 (a) S"), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Times;
    use std::time::Instant;

    #[test]
    fn a_line_holds_what_was_painted_and_how_long_a_key_took() {
        let dir = crate::testdir("times");
        let file = dir.join("times.txt");
        let mut times = Times::new(file.clone());
        times.about("a card, scale 2".to_owned());
        let before = Instant::now();
        times.key();
        // A picture from before the key is not its echo.
        times.painted(before, before);
        times.write();
        times.painted(before, Instant::now());
        times.painted(before, Instant::now());
        times.write();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("a card, scale 2"), "{text}");
        let counts: Vec<Vec<&str>> = text
            .lines()
            .filter(|line| line.matches('|').count() == 2)
            .skip(1)
            .map(|line| {
                line.split('|')
                    .skip(1)
                    .map(|part| part.split_whitespace().next().unwrap())
                    .collect()
            })
            .collect();
        assert_eq!(counts, [["1", "0"], ["2", "1"]], "{text}");
    }
}

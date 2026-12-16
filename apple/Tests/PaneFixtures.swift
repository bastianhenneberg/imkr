import ImkrCore

@testable import Imkr

// The Android app's pane screens of its screenshot tests
// (app/src/test/.../ScreenshotTest.kt), the same text.

/// A line of code in the screen of a pane.
private let arrange =
    "fn arrange(machine: &str, listed: Vec<Listed>) -> Vec<Machine> { /* keepers first, bees under them, closed apart */ }"

private func padded(_ text: String, _ width: Int) -> String {
    text.count >= width ? text : text + String(repeating: " ", count: width - text.count)
}

private func padStart(_ text: String, _ width: Int) -> String {
    text.count >= width ? text : String(repeating: " ", count: width - text.count) + text
}

/// `text` broken into lines of at most `cols`, the ones after the first indented by `indent`.
private func wrapped(_ text: String, _ cols: Int, _ indent: String) -> [String] {
    text.split(separator: " ").reduce(into: [""]) { lines, word in
        let last = lines[lines.count - 1]
        let joined = last.isEmpty || last == indent ? last + word : last + " " + word
        if joined.count <= cols {
            lines[lines.count - 1] = joined
        } else {
            lines.append(indent + word)
        }
    }
}

/// A Claude Code screen as it draws itself in a pane of `fit`'s columns and rows (Android `claudeAt`).
func claudeAt(_ fit: PaneFit) -> String {
    let cols = Int(fit.cols)
    let inner = cols - 2
    let said =
        "● I read the briefing: the pane takes the phone's size while the phone shows it, "
        + "and gets the computer's back when the phone leaves or its lease runs out."
    let top =
        [
            "╭" + String(repeating: "─", count: inner) + "╮",
            padded("│ ✻ Welcome to Claude Code!", inner + 1) + "│",
            padded("│   cwd: ~/Development/imkr", inner + 1) + "│",
            "╰" + String(repeating: "─", count: inner) + "╯",
            "",
            "> Read your briefing and work through it",
            "",
        ] + wrapped(said, cols, "  ")
        + ["", "● Bash(cargo test --workspace --locked)", "  ⎿  test result: ok. 661 passed; 0 failed", ""]
    let bottom = [
        "✶ Compiling… (2m 14s · esc to interrupt)",
        "",
        String(repeating: "─", count: cols),
        "> ",
        String(repeating: "─", count: cols),
        "  ⏵⏵ bypass permissions on",
    ]
    let blank = Array(repeating: "", count: max(Int(fit.rows) - top.count - bottom.count, 0))
    return (top + blank + bottom).map { String($0.prefix(cols)) }.joined(separator: "\n")
}

/// Bastian's oh-my-posh prompt in a repository on main: 51 columns, ending in a blank.
let shellPrompt = "\u{F303} codingmachine@codingmachine ~/..\u{E5FE}../ai-brain \u{E725} main \u{F105} "

/// A zsh session as a terminal of `cols` columns shows it, its cursor after
/// what was typed at the last prompt (Android `shellAt`).
func shellAt(_ cols: Int) -> PaneScreen {
    let typed = "echo das-ist-ein-langer-befehl-der-ueber-die-zeile-hinaus-geht"
    let lines = [
        shellPrompt + "ls -la",
        "total 3171440",
        "drwxr-xr-x 1 root root    197696 Dec 10 19:04 .",
        "-rwxr-xr-x 1 root root     30912 Nov 10 22:00 appstreamcli-compose",
        "-rwxr-xr-x 1 root root     84624 Nov 22 23:34 at-spi2-registryd",
        shellPrompt + "git status",
        "On branch main",
        "nothing to commit (create/copy files and use \"git add\" to track)",
        shellPrompt + typed,
        String(typed.dropFirst("echo ".count)),
        shellPrompt + "printf '%s ' {1..40}; echo",
        (1...40).map(String.init).joined(separator: " "),
        shellPrompt + typed,
    ]
    let rows = lines.flatMap { line -> [String] in
        let chars = Array(line)
        guard !chars.isEmpty else { return [""] }
        return stride(from: 0, to: chars.count, by: cols).map { String(chars[$0..<min($0 + cols, chars.count)]) }
    }.map { String($0.reversed().drop(while: { $0 == " " }).reversed()) }
    let text = rows.joined(separator: "\n")
    let last = (shellPrompt + typed).count % cols
    let past = max(last - (rows.last?.count ?? 0), 0)
    return PaneScreen(
        text: text, spans: [], cursor: PaneCursor(offset: UInt32(text.utf16.count), past: UInt32(past)),
        screenTop: nil, cells: [])
}

/// A Claude Code screen in a pane 220 columns wide, with a prompt's Nerd Font icons (Android `WIDE_PANE`).
let widePane: String = {
    let inner = 218
    var lines = [
        "╭" + String(repeating: "─", count: inner) + "╮",
        padded("│ ✻ Welcome to Claude Code!", inner + 1) + "│",
        padded("│   cwd: /home/codingmachine/Development/.worktrees/imkr/android4-design", inner + 1) + "│",
        "╰" + String(repeating: "─", count: inner) + "╯",
        "",
        "> Read your briefing and work through it (task #11247): ~/.local/state/imkr/keeper/imkr/briefings/android4-design.md",
        "",
        "● I read the briefing: the session list like imkr's sidebar, the glyphs with a bundled symbols font, "
            + "and the pane view fitted to the phone's width.",
        "  ⎿  Read android/app/src/main/java/dev/imkr/app/sessions/SessionsScreen.kt (251 lines)",
        "  ⎿  Read src/sidebar.rs (1288 lines)",
        "",
    ]
    for n in 1...18 {
        lines.append(
            "  \(padStart(String(n * 7), 3))  \(padded(arrange, 150))// line \(n) of the diff, wide enough for the pane"
        )
    }
    lines += [
        "",
        "● Bash(cargo test -p imkr-mobile --locked)",
        "  ⎿  test result: ok. 27 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.41s",
        "",
        "✶ Compiling… (2m 14s · ↓ 3.1k tokens · esc to interrupt)",
        "",
        String(repeating: "─", count: 220),
        "> ",
        String(repeating: "─", count: 220),
        "  \u{F07B} imkr on \u{E0A0} android4-design [!] via \u{E7A8} v1.100  ⏵⏵ bypass permissions on (shift+tab to cycle)",
    ]
    return lines.map { String($0.prefix(220)) }.joined(separator: "\n")
}()

/// Claude Code's looks as the core resolves them: its orange, dim hints, a highlighted choice (Android `pane_colours`).
let colouredPane: PaneScreen = {
    let lines = [
        "╭─── Claude Code ───╮",
        "│ ✻ Welcome back!   │",
        "╰───────────────────╯",
        "",
        "● Bash(cargo test)",
        "  ⎿  test result: ok. 661 passed",
        "",
        "✶ Compiling… (esc to interrupt)",
        "❯ Yes, and don't ask again",
        "  ⏵⏵ accept edits on (shift+tab to cycle)",
    ]
    let text = lines.joined(separator: "\n")
    /// Chars `from` to `to` of `line` (to its end without `to`), as UTF-16 offsets into the text.
    func at(_ line: Int, _ from: Int, _ to: Int? = nil) -> (UInt32, UInt32) {
        let start = lines.prefix(line).reduce(0) { $0 + $1.utf16.count + 1 } + from
        let end = to ?? lines[line].utf16.count
        return (UInt32(start), UInt32(start + end - from))
    }
    let orange: UInt32 = 0xFFD7_7757
    let dim: UInt32 = 0xFF8F_939A
    func span(_ range: (UInt32, UInt32), _ color: UInt32? = nil, _ background: UInt32? = nil, bold: Bool = false)
        -> PaneSpan
    {
        PaneSpan(
            start: range.0, end: range.1, color: color, background: background, bold: bold, italic: false,
            underline: false)
    }
    let spans = [
        span(at(0, 0), orange),
        span(at(1, 0, 2), orange),
        span(at(1, 2, 4), orange, bold: true),
        span(at(1, 19), orange),
        span(at(2, 0), orange),
        span(at(4, 0, 1), 0xFF98_C379),
        span(at(4, 2, 6), bold: true),
        span(at(5, 2), dim),
        span(at(7, 0, 12), orange),
        span(at(7, 12), dim),
        span(at(8, 0), 0xFF1E_2127, 0xFF61_AFEF),
        span(at(9, 2), 0xFFC6_78DD),
    ]
    return PaneScreen(text: text, spans: spans, cursor: nil, screenTop: nil, cells: [])
}()

/// A session of two windows, the first split in three panes where the machine lays them out (Android `SPLIT`).
let split = session(
    "android-fenster",
    [
        pane(0, "claude", 1, "fenster").doing(.working, 40).at(0, 0, 100, 50),
        pane(1, "zsh", 1, "fenster").at(101, 0, 99, 24),
        pane(2, "cargo", 1, "fenster").at(101, 25, 99, 25),
        pane(3, "codex", 2, "docs").doing(.blocked, 12).at(0, 0, 200, 50),
    ])

extension Pane {
    /// This pane where the machine lays it out, in cells.
    func at(_ x: UInt16, _ y: UInt16, _ w: UInt16, _ h: UInt16) -> Pane {
        Pane(
            id: id, program: program, window: window, dir: dir, agent: agent, since: since, title: title,
            rect: PaneRect(x: x, y: y, w: w, h: h), notes: notes)
    }
}

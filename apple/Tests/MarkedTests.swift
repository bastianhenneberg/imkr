import Testing

@testable import Imkr

/// The cases of the Android app's MarkedTest.kt, the same texts and words.
struct MarkedTests {
    /// A pane's columns at the phone's size, wider than these texts.
    static let pane = 80
    /// The pane Claude's link was measured in.
    static let claudePane = 60
    /// The columns of the rule under a text: as wide as its full line.
    static let rule = 21

    /// The word at `at` in `text`, in a pane `width` columns wide.
    private func word(_ text: String, _ at: String, width: Int = pane) -> String {
        let marked = Marked.wordAt(text, offset(text, at), width: width)
        return slice(text, marked)
    }

    @Test func aLongPressTakesTheRunWithoutBlanksAPathOrAnAddressWhole() {
        let text = "cat /home/me/notes.txt https://imkr.dev/a?b=c\nnext"
        #expect(word(text, "me/") == "/home/me/notes.txt")
        #expect(word(text, "dev") == "https://imkr.dev/a?b=c")
        #expect(word(text, "cat") == "cat")
    }

    @Test func aWordEndsAtItsLineBlanksToo() {
        let text = "end\nstart  \nnext"
        #expect(word(text, "nd") == "end")
        #expect(word(text, "start") == "start")
        // Between words: the blanks, not the line break or the next line.
        let blanks = Marked.wordAt(text, offset(text, "  ") + 1, width: Self.pane)
        #expect(slice(text, blanks) == "  ")
    }

    @Test func eitherEndMayComeFirst() {
        let marked = Marked(anchor: 7, focus: 2)
        #expect(marked.start == 2)
        #expect(marked.end == 7)
    }

    @Test func copiedLinesLoseTheBlanksAtTheirEndTheLinesStay() {
        let text = ["first   ", "  second  ", "", "third"].joined(separator: "\n")
        #expect(copied(text, .all(text)) == ["first", "  second", "", "third"].joined(separator: "\n"))
        #expect(
            copied(text, Marked(anchor: 2, focus: offset(text, "ond"))) == ["rst", "  sec"].joined(separator: "\n"))
    }

    @Test func offsetsPastTheTextTheBlankLinesUnderItOnScreenAreItsEnd() {
        let text = "only line  "
        #expect(copied(text, Marked(anchor: 0, focus: text.utf16.count + 5)) == "only line")
        #expect(copied(text, Marked(anchor: text.utf16.count + 3, focus: text.utf16.count + 5)) == "")
    }

    /// As Claude Code broke a long link in a pane 60 columns wide (measured): itself, the lines after indented.
    static let claude = [
        "\u{23FA} Here it is (see https://github.com/peppermint-digital/imkr",
        "  /blob/main/android/app/src/main/java/dev/imkr/app/pane/Pan",
        "  eText.kt?probe=wrapped-link-0123456789abcdefghij-end).",
        "",
        String(repeating: "\u{2500}", count: 60),
    ].joined(separator: "\n")

    static let link =
        "https://github.com/peppermint-digital/imkr/blob/main/android/app/src/main/java/dev/imkr/app/pane/"
        + "PaneText.kt?probe=wrapped-link-0123456789abcdefghij-end"

    @Test(arguments: ["github", "android/app", "wrapped-link"])
    func aLinkBrokenOverFullLinesIsMarkedWholeFromAnyOfItsLinesCopiedAsOne(on: String) {
        let marked = Marked.wordAt(Self.claude, offset(Self.claude, on), width: Self.claudePane)
        #expect(copied(Self.claude, marked) == Self.link, "\(on)")
    }

    @Test func aWordDoesNotGoOnPastALineThatIsNotFull() {
        // The line before the link is not full: "(see" stays a word of its own.
        let text = "a short line ending in see\nhttps://imkr.dev/x\n" + String(repeating: "-", count: 40)
        #expect(word(text, "see") == "see")
        #expect(word(text, "https") == "https://imkr.dev/x")
    }

    @Test func theFullLineIsCountedInColumnsWideCharsTwo() {
        // Two CJK chars make the first line as wide as the rule below it: full.
        let text = "\u{4E2D}\u{6587}https://imkr.dev/\n  more\n" + String(repeating: "-", count: Self.rule)
        let units = Array(text.utf16)
        let columns = { (from: Int, to: Int) in to - from + units[from..<to].count(where: { $0 > 0x2E80 }) }
        let marked = Marked.wordAt(text, offset(text, "more"), width: Self.rule, columns: columns)
        #expect(copied(text, marked) == "\u{4E2D}\u{6587}https://imkr.dev/more")
        let inChars = Marked.wordAt(text, offset(text, "more"), width: Self.rule)
        #expect(copied(text, inChars) == "more", "not full counted in chars")
    }

    @Test func bracketsQuotesAndAFullStopAroundALinkAreNotOfItBracketsWithinItAre() {
        #expect(word("see (https://imkr.dev/a).", "https") == "https://imkr.dev/a")
        #expect(word("open \"https://imkr.dev/a\", then", "https") == "https://imkr.dev/a")
        #expect(word("<https://imkr.dev/a>", "https") == "https://imkr.dev/a")
        let wiki = "https://en.wikipedia.org/wiki/Rust_(language)"
        #expect(word("\(wiki),", "https") == wiki)
        #expect(word("[https://imkr.dev/?q=a]", "https") == "https://imkr.dev/?q=a")
    }

    @Test func aHandleMovedTheMarkingIsItsLinesAsTheyAre() {
        let marked = Marked.wordAt(Self.claude, offset(Self.claude, "github"), width: Self.claudePane)
        let moved = MarkEnd.focus.moved(marked, to: marked.end)
        let lines = copied(Self.claude, moved)
        #expect(lines.hasPrefix(String(Self.link.prefix(42)) + "\n  /blob"), "\(lines)")
    }

    /// In a few short lines the longest is the widest, yet not full: the pane
    /// is wider. A word at its end stays a word of its own.
    @Test func aLineIsFullAtThePanesWidthNotJustTheWidest() {
        let text = ["/home/me/notes.txt", "next"].joined(separator: "\n")
        #expect(word(text, "/home") == "/home/me/notes.txt")
        let full = Marked.wordAt(text, 0, width: 18)
        #expect(copied(text, full) == "/home/me/notes.txtnext", "exactly the pane's width")
    }
}

/// Where `part` begins in `text`, in UTF-16 units as the core counts.
func offset(_ text: String, _ part: String) -> Int {
    guard let range = text.range(of: part) else { return -1 }
    return text.utf16.distance(from: text.startIndex, to: range.lowerBound)
}

/// What `marked` spans of `text`, as it is.
func slice(_ text: String, _ marked: Marked) -> String {
    let units = Array(text.utf16)
    return String(decoding: units[marked.start..<marked.end], as: UTF16.self)
}

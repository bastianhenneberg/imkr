import CoreGraphics
import ImkrCore
import Testing

@testable import Imkr

/// What the pane's text does with fingers and new lines: the cases of the
/// Android app's ScrollbackTest.kt, PaneShownTest.kt, TypedTest.kt, and where
/// marks and links are (PaneMarkingTest.kt, PaneLinkTest.kt).
struct PaneTextTests {
    private func lines(_ range: ClosedRange<Int>) -> [Substring] {
        range.map { Substring("line \($0)") }
    }

    @Test func linesReadStayFoundWhenNewOnesComeInBelowAndOldOnesLeaveAtTheTop() {
        // 200 lines held, read 10 above the bottom; three more came, three left.
        #expect(linesAdded(lines(1...200), lines(4...203), fromBottom: 10, window: 5) == 3)
    }

    @Test func nothingNewNothingMoved() {
        #expect(linesAdded(lines(1...50), lines(1...50), fromBottom: 7, window: 5) == 0)
    }

    @Test func linesThatAreGoneAreNotLookedForForever() {
        #expect(linesAdded(lines(1...50), lines(300...349), fromBottom: 7, window: 5) == nil)
        #expect(linesAdded(lines(1...5), lines(1...5), fromBottom: 9, window: 5) == nil)
    }

    @Test func aLineThatRepeatsIsToldApartByTheLinesAroundIt() {
        let before: [Substring] = ["a", "$ ls", "b", "$ ls", "c"]
        let after = before + ["$ ls", "d"]
        // Read at "b" (2 above the bottom): it moved 2 down, not to the next "$ ls".
        #expect(linesAdded(before, after, fromBottom: 2, window: 2) == 2)
    }

    @Test func aDragPastTheEdgeTurnsANotchPerStepTheRestWaits() {
        var notches = Notches()
        #expect(notches.take(6, step: 10) == 0)
        #expect(notches.take(6, step: 10) == 1)
        #expect(notches.take(23, step: 10) == 2)
        // The other way starts afresh: what was left upwards does not count.
        #expect(notches.take(-9, step: 10) == 0)
        #expect(notches.take(-2, step: 10) == -1)
        #expect(notches.take(0, step: 10) == 0)
    }

    private func shown(_ lines: Int, screenTop: UInt32?) -> PaneShown {
        let text = (0..<lines).map { "line \($0)" }.joined(separator: "\n")
        return PaneShown(PaneScreen(text: text, spans: [], screenTop: screenTop))
    }

    @Test func theScreenFromItsTopLineOnFillsThePhonesRows() {
        // Ctrl-L: ten lines of history, the prompt the screen's only row.
        let padded = shown(11, screenTop: 10).onScreen(rows: 5).split(
            separator: "\n", omittingEmptySubsequences: false)
        #expect(padded.count == 15)
        #expect(padded[10] == "line 10")
        #expect(Array(padded.dropFirst(11)) == ["", "", "", ""])
    }

    @Test func aFullScreenOrNoneSaidStaysAsItIs() {
        let full = shown(15, screenTop: 10)
        #expect(full.onScreen(rows: 5) == full.text)
        let older = shown(11, screenTop: nil)
        #expect(older.onScreen(rows: 5) == older.text)
    }

    @Test func theEmptyRowsBelowTheTextGoButNotThoseDownToTheCursor() {
        #expect(withoutBlankEnd("$ ls\nfile\n\n  \n", cursor: nil) == "$ ls\nfile")
        #expect(withoutBlankEnd("\n \n", cursor: nil) == "")
        // The cursor two rows below the text: where typing shows stays.
        let text = "READY\n\n\n\n"
        #expect(withoutBlankEnd(text, cursor: PaneCursor(offset: 7, past: 0)) == "READY\n\n")
        // The cells and links past what is cut are left out.
        let screen = PaneScreen(
            text: "a\n\n", spans: [], cells: [PaneCells(start: 2, end: 3, columns: 2)],
            links: [PaneLink(start: 0, end: 1, url: "https://imkr.dev")])
        #expect(PaneShown(screen).cells.isEmpty)
        #expect(PaneShown(screen).links.count == 1)
    }

    @Test func aKeyTypedIsItsTextALineBreakAnEnterInItsPlace() {
        #expect(Typed.inserted("l") == [.text("l")])
        #expect(Typed.inserted("\n") == [.keys([.enter])])
        #expect(Typed.inserted("ls\npwd\n") == [.text("ls"), .keys([.enter]), .text("pwd"), .keys([.enter])])
    }

    @Test func runsJoinNeighboursOfAKindAndKeepTheOrder() {
        let typed: [Typed] = [
            .text("l"), .text("s"), .keys([.backspace]), .keys([.backspace]), .text("pwd"), .keys([.enter]),
        ]
        #expect(inRuns(typed) == [.text("ls"), .keys([.backspace, .backspace]), .text("pwd"), .keys([.enter])])
    }

    // MARK: - Where things are

    private let cell = CGSize(width: 10, height: 20)
    private let viewport = CGSize(width: 400, height: 200)

    /// Where things are in `text`: points counted from the text's box, or on a screen whose margin is `margin`.
    private func places(_ text: String, cells: [PaneCells] = [], margin: CGFloat = 0) -> PanePlaces {
        PanePlaces(
            layout: PaneLayout(text: text, spans: [], cursor: nil, cells: cells), cell: cell, zoom: PaneZoom(),
            viewport: viewport, margin: margin)
    }

    @Test func aFingerIsCountedInColumnsFromTheMarginNotFromTheScreensEdge() {
        let text = "see https://imkr.dev/x\nab cd"
        let url = "https://imkr.dev/x"
        let links = [PaneLink(start: 4, end: 22, url: url)]
        let places = places(text, margin: 8)
        // The blank before the link is column 3 (x 38 to 48 on screen), the link begins at column 4.
        #expect(places.link(at: CGPoint(x: 8 + 35, y: 10), in: links) == nil)
        #expect(places.link(at: CGPoint(x: 8 + 45, y: 10), in: links)?.url == url)
        #expect(
            places.link(at: CGPoint(x: 8 + 45, y: 10), in: links)?.at == CGRect(x: 48, y: 0, width: 180, height: 20))
        // A long press 2.4 cells into the line's text: between "b" and " ".
        #expect(places.offset(at: CGPoint(x: 8 + 24, y: 30)) == 25)
        // And back: the place after "ab" on screen, the margin in.
        #expect(places.onScreen(offset: 25) == CGPoint(x: 28, y: 40))
        // A finger on the margin: left of the text, its line's start.
        #expect(places.offset(at: CGPoint(x: 2, y: 30)) == 23)
    }

    @Test func aFingerFindsThePlaceBetweenTwoCharsNearestToIt() {
        let places = places("ab cd\nefgh")
        // Text that fits starts at the top: line 0 from y 0 to 20.
        #expect(places.offset(at: CGPoint(x: 31, y: 5)) == 3)
        #expect(places.offset(at: CGPoint(x: 36, y: 5)) == 4)
        // Past a line's end: its end; below the text: the text's end.
        #expect(places.offset(at: CGPoint(x: 300, y: 5)) == 5)
        #expect(places.offset(at: CGPoint(x: 5, y: 190)) == 10)
        #expect(places.onScreen(offset: 8) == CGPoint(x: 20, y: 40))
    }

    @Test func aWideCharTakesItsColumnsAndTheTextAfterStaysInColumn() {
        // 中 is two columns: "x" after it in column 3.
        let places = places("a中x", cells: [PaneCells(start: 1, end: 2, columns: 2)])
        #expect(places.layout.column(of: 2) == 3)
        #expect(places.offset(at: CGPoint(x: 31, y: 5)) == 2)
        #expect(places.layout.columns(from: 0, to: 3) == 4)
    }

    @Test func marksCoverTheirLinesFromStartToEnd() {
        let places = places("first line\nsecond\nthird")
        let marks = places.marks(Marked(anchor: 6, focus: 14))
        #expect(
            marks == [
                CGRect(x: 60, y: 0, width: 40, height: 20),
                CGRect(x: 0, y: 20, width: 30, height: 20),
            ])
    }

    @Test func aTapOnEachLineOfAWrappedLinkFindsTheSameURLBesideItNothing() {
        let url = "https://imkr.dev/a/very/long/way"
        let text = "see https://imkr.dev/a/\n  very/long/way done"
        let links = [
            PaneLink(start: 4, end: 23, url: url),
            PaneLink(start: 26, end: 39, url: url),
        ]
        let places = places(text)
        #expect(places.link(at: CGPoint(x: 55, y: 10), in: links)?.url == url)
        #expect(places.link(at: CGPoint(x: 35, y: 30), in: links)?.url == url)
        let second = places.link(at: CGPoint(x: 35, y: 30), in: links)
        #expect(second?.at == CGRect(x: 20, y: 20, width: 130, height: 20))
        // Beside it: on "see", on "done", past the line's text.
        #expect(places.link(at: CGPoint(x: 15, y: 10), in: links) == nil)
        #expect(places.link(at: CGPoint(x: 175, y: 30), in: links) == nil)
        #expect(places.link(at: CGPoint(x: 350, y: 10), in: links) == nil)
    }
}

/// The session's windows over the pane, the sessions that wait, and what closing closes.
struct WindowsTests {
    private let two = session(
        "work",
        [
            pane(1, "claude", 1, "imkr").doing(.working, 0),
            pane(2, "zsh", 1, "imkr"),
            pane(3, "zsh", 2, "docs"),
        ])

    @Test func aWindowOfMoreThanOnePaneHasALayoutOneOfOneHasNone() {
        #expect(splitAt(two, 2))
        #expect(!splitAt(two, 3))
    }

    @Test func aWindowOpensWithItsFirstAgentElseItsFirstPane() {
        let windows = windowsOf(two)
        #expect(windows.map(\.number) == [1, 2])
        #expect(windows[0].opening?.id == 1)
        #expect(windows[1].opening?.id == 3)
        // The agent after a shell: the agent.
        let later = windowsOf(session("later", [pane(1, "zsh", 1, "x"), pane(2, "codex", 1, "x").doing(.idle, 0)]))
        #expect(later[0].opening?.id == 2)
    }

    @Test func aMachineThatDoesNotSayWherePanesSitGetsThemSideBySide() {
        let places = placesOf(two.panes)
        #expect(places.map(\.x) == [0, 1, 2])
        let said = PaneRect(x: 0, y: 0, w: 80, h: 24)
        let placed = Pane(
            id: 9, program: "zsh", window: 1, dir: "", agent: nil, since: 0, title: "", rect: said, notes: 0)
        #expect(placesOf([placed]) == [said])
    }

    @Test func theOtherSessionsThatWaitComeNextFirstRoundPastTheEnd() {
        let waits = { (name: String) in session(name, [pane(1, "claude", 1, "x").doing(.blocked, 0)]) }
        let state = machineState([waits("a"), session("here", [pane(1, "zsh", 1, "x")]), waits("b"), waits("c")])
        #expect(waitingAfter(state, host: nil, name: "here").map(\.name) == ["b", "c", "a"])
        #expect(waitingAfter(state, host: nil, name: "b").map(\.name) == ["c", "a"])
        // Not in the list: from the top.
        #expect(waitingAfter(state, host: "laptop", name: "here").map(\.name) == ["a", "b", "c"])
    }

    @Test func theLastPaneOrWindowIsOfferedAsClosingTheSessionByItsName() {
        #expect(closing(two, .pane(pane: 2)) == .pane(pane: 2))
        #expect(closing(two, .window(window: 2)) == .window(window: 2))
        let alone = session("solo", [pane(1, "zsh", 1, "x")])
        #expect(closing(alone, .pane(pane: 1)) == .session)
        let words = CloseWords(alone, .session)
        #expect(words.title == "Close session solo?")
        #expect(words.message == "It is the session's last: closing it closes the session. Every program in it ends.")
        #expect(words.confirm == "Close session")
    }

    @Test func closingAWindowNamesTheAgentsThatEndWithIt() {
        let words = CloseWords(two, .window(window: 1))
        #expect(words.title == "Close window 1?")
        #expect(words.message == "What runs there ends, agents included: claude.")
        #expect(words.confirm == "Close")
        #expect(CloseWords(two, .pane(pane: 3)).title == "Close the pane of zsh?")
        #expect(CloseWords(two, .pane(pane: 3)).message == "What runs there ends.")
    }
}

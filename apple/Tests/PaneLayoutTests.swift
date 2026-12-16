import ImkrCore
import Testing

@testable import Imkr

/// A pane's text in the terminal's columns.
struct PaneLayoutTests {
    /// mobile/look/look.txt's screen of wide chars (Android draws it too): every
    /// line's | stands in column 19, whatever the chars before it.
    @Test func wideCharsKeepTheRestOfTheirLineInItsColumns() {
        let layout = PaneLayout(LookFixture.shared.screen("wide-chars"))
        #expect(layout.lines.count == 7)
        for (number, line) in layout.lines.enumerated() {
            let ruler = line.last { $0.text.hasSuffix("|") }
            #expect(ruler.map { $0.column + $0.columns - 1 } == 19, "line \(number)")
        }
    }

    @Test func aGlyphWiderThanItsColumnsIsDrawnSmaller() {
        #expect(PaneFont.fit(10, into: 14) == 1)
        #expect(PaneFont.fit(28, into: 14) == 0.5)
        #expect(PaneFont.fit(0, into: 14) == 1)
    }

    private typealias Piece = PaneLayout.Piece

    @Test func asciiOfOneLookIsOnePieceInItsColumns() {
        let layout = PaneLayout(paneScreen("ls -la\n\nok"))
        #expect(layout.lines.count == 3)
        #expect(layout.lines[0] == [Piece(column: 0, columns: 6, text: "ls -la", look: .plain)])
        #expect(layout.lines[1].isEmpty)
        #expect(layout.columns == 6)
    }

    /// The core counts spans in UTF-16 (an emoji is two units): "red" starts at 2, not at 1.
    @Test func spansAreUTF16RangesAsTheCoreCountsThem() {
        let screen = paneScreen(
            "😀red\nplain",
            spans: [
                PaneSpan(
                    start: 2, end: 5, color: 0xFFFF_0000, background: 0xFF00_00FF, bold: true, italic: false,
                    underline: true)
            ])
        let layout = PaneLayout(screen)
        let red = PaneLayout.PieceLook(color: 0xFFFF_0000, background: 0xFF00_00FF, bold: true, underline: true)
        #expect(layout.lines[0].last == Piece(column: 1, columns: 3, text: "red", look: red))
        #expect(layout.lines[1] == [Piece(column: 0, columns: 5, text: "plain", look: .plain)])
    }

    @Test func aSpanPastTheTextIsCutAtItsEnd() {
        let screen = paneScreen(
            "ab",
            spans: [
                PaneSpan(
                    start: 1, end: 9, color: 0xFF00_00FF, background: nil, bold: false, italic: false, underline: false)
            ])
        let blue = PaneLayout.PieceLook(color: 0xFF00_00FF)
        #expect(
            PaneLayout(screen).lines[0] == [
                Piece(column: 0, columns: 1, text: "a", look: .plain),
                Piece(column: 1, columns: 1, text: "b", look: blue),
            ])
    }

    /// A char two columns wide, as the core marks it: what follows stays in its column.
    @Test func aWideCellKeepsTheRestOfItsLineInItsColumns() {
        let screen = paneScreen("a字b\n👍🏽x").with(cells: [
            PaneCells(start: 1, end: 2, columns: 2),
            // The thumb and its skin tone: four UTF-16 units, one cell of two columns.
            PaneCells(start: 4, end: 8, columns: 2),
        ])
        let layout = PaneLayout(screen)
        #expect(
            layout.lines[0] == [
                Piece(column: 0, columns: 1, text: "a", look: .plain),
                Piece(column: 1, columns: 2, text: "字", look: .plain),
                Piece(column: 3, columns: 1, text: "b", look: .plain),
            ])
        #expect(layout.lines[1].map(\.column) == [0, 2])
        #expect(layout.lines[1].last?.text == "x")
        #expect(layout.columns == 4)
    }

    /// A char outside ASCII is a piece of its own, in one column: a fallback font may draw it wider.
    @Test func otherCharsStandInOneColumnEach() {
        let layout = PaneLayout(paneScreen("╭──╮ ok"))
        #expect(layout.lines[0].map(\.column) == [0, 1, 2, 3, 4])
        #expect(layout.lines[0].last == Piece(column: 4, columns: 3, text: " ok", look: .plain))
    }

    @Test func theCursorIsABlockOverItsCharOrPastTheLine() {
        let screen = paneScreen("$ ls\n$ ")
        #expect(
            PaneLayout(screen.with(cursor: PaneCursor(offset: 2, past: 0))).block
                == PaneLayout.Block(line: 0, column: 2, text: "l"))
        // At the end of the last line, one blank past it (a prompt's trailing blank).
        #expect(
            PaneLayout(screen.with(cursor: PaneCursor(offset: 7, past: 1))).block
                == PaneLayout.Block(line: 1, column: 3, text: nil))
        #expect(PaneLayout(screen.with(cursor: .some(nil))).block == nil)
    }
}

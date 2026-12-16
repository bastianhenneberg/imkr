import Foundation
import ImkrCore

/// A pane's screen in the terminal's columns, as the Android app draws it
/// (pane/PaneColumns.kt): every char in the column the terminal gives it, so
/// that an emoji, a CJK char or a glyph from a fallback font does not push the
/// rest of its line out of its columns.
struct PaneLayout: Equatable, Sendable {
    /// One stretch of a line drawn as one: ASCII of one look, or one cell.
    struct Piece: Equatable, Sendable {
        let column: Int
        let columns: Int
        let text: String
        let look: PieceLook
    }

    /// How a piece looks; nil colours are the pane's own.
    struct PieceLook: Equatable, Sendable {
        var color: UInt32?
        var background: UInt32?
        var bold = false
        var italic = false
        var underline = false

        static let plain = PieceLook()
    }

    /// Where the cursor's block is: its line and column.
    struct Block: Equatable, Sendable {
        let line: Int
        let column: Int
        /// The char under it, drawn in the background's colour; nil over a blank.
        let text: String?
    }

    let lines: [[Piece]]
    /// The widest line, in columns.
    let columns: Int
    let block: Block?

    init(_ screen: PaneScreen) {
        var lines: [[Piece]] = []
        var widest = 0
        var block: Block?
        var offset = 0
        var spanIndex = 0
        var cellIndex = 0
        let spans = screen.spans.filter { $0.end > $0.start }
        let cells = screen.cells
        let cursorAt = screen.cursor.map { Int($0.offset) }
        let past = Int(screen.cursor?.past ?? 0)
        for (number, line) in screen.text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
            var pieces: [Piece] = []
            var column = 0
            var ascii = ""
            var asciiStart = 0
            var asciiLook = PieceLook.plain
            func flush() {
                if !ascii.isEmpty {
                    pieces.append(Piece(column: asciiStart, columns: ascii.count, text: ascii, look: asciiLook))
                    ascii = ""
                }
            }
            var chars = line.makeIterator()
            var pending: [Character] = []
            func nextChar() -> Character? { pending.isEmpty ? chars.next() : pending.removeFirst() }
            while let char = nextChar() {
                let length = char.utf16.count
                while spanIndex < spans.count, Int(spans[spanIndex].end) <= offset { spanIndex += 1 }
                while cellIndex < cells.count, Int(cells[cellIndex].end) <= offset { cellIndex += 1 }
                let look = Self.look(at: offset, spans: spans, from: spanIndex)
                if cursorAt == offset, block == nil {
                    block = Block(line: number, column: column + past, text: past == 0 ? String(char) : nil)
                }
                if cellIndex < cells.count, Int(cells[cellIndex].start) == offset {
                    // One cell of the terminal, perhaps of more chars (a joined emoji).
                    let cell = cells[cellIndex]
                    var text = String(char)
                    var end = offset + length
                    while end < Int(cell.end), let more = nextChar() {
                        text.append(more)
                        end += more.utf16.count
                    }
                    flush()
                    let width = max(Int(cell.columns), 1)
                    pieces.append(Piece(column: column, columns: width, text: text, look: look))
                    column += width
                    offset = end
                    continue
                }
                if char.isASCII, char != "\t" {
                    if ascii.isEmpty || look != asciiLook {
                        flush()
                        asciiStart = column
                        asciiLook = look
                    }
                    ascii.append(char)
                } else {
                    // Its own piece in its own column: a fallback font draws it at a width of its own.
                    flush()
                    pieces.append(Piece(column: column, columns: 1, text: String(char), look: look))
                }
                column += 1
                offset += length
            }
            flush()
            if cursorAt == offset, block == nil {
                block = Block(line: number, column: column + past, text: nil)
            }
            widest = max(widest, column)
            lines.append(pieces)
            // The line's "\n".
            offset += 1
        }
        self.lines = lines
        self.columns = widest
        self.block = block
    }

    private static func look(at offset: Int, spans: [PaneSpan], from index: Int) -> PieceLook {
        guard index < spans.count, Int(spans[index].start) <= offset, offset < Int(spans[index].end) else {
            return .plain
        }
        let span = spans[index]
        return PieceLook(
            color: span.color, background: span.background, bold: span.bold, italic: span.italic,
            underline: span.underline)
    }
}

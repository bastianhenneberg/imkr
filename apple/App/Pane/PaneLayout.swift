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

    /// Where a char begins in the text (UTF-16) and the column it is drawn at.
    struct Stop: Equatable, Sendable {
        let offset: Int
        let column: Int
    }

    let lines: [[Piece]]
    /// The widest line, in columns.
    let columns: Int
    let block: Block?
    /// Each line's chars where they begin, and its end: offsets to columns and back.
    let stops: [[Stop]]

    init(_ screen: PaneScreen) {
        self.init(text: screen.text, spans: screen.spans, cursor: screen.cursor, cells: screen.cells)
    }

    init(text: String, spans allSpans: [PaneSpan], cursor: PaneCursor?, cells: [PaneCells]) {
        var lines: [[Piece]] = []
        var stops: [[Stop]] = []
        var widest = 0
        var block: Block?
        var offset = 0
        var spanIndex = 0
        var cellIndex = 0
        let spans = allSpans.filter { $0.end > $0.start }
        let cursorAt = cursor.map { Int($0.offset) }
        let past = Int(cursor?.past ?? 0)
        for (number, line) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
            var pieces: [Piece] = []
            var lineStops: [Stop] = []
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
                lineStops.append(Stop(offset: offset, column: column))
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
            lineStops.append(Stop(offset: offset, column: column))
            stops.append(lineStops)
            // The line's "\n".
            offset += 1
        }
        self.lines = lines
        self.columns = widest
        self.block = block
        self.stops = stops
    }

    /// The line `offset` is on; past the text, the last.
    func line(of offset: Int) -> Int {
        var low = 0
        var high = stops.count - 1
        while low < high {
            let middle = (low + high + 1) / 2
            if (stops[middle].first?.offset ?? 0) <= offset { low = middle } else { high = middle - 1 }
        }
        return max(low, 0)
    }

    /// The column `offset` is drawn at, on its line: within a char of more units, the char's.
    func column(of offset: Int) -> Int {
        guard !stops.isEmpty else { return 0 }
        let line = stops[line(of: offset)]
        return line.last { $0.offset <= offset }?.column ?? 0
    }

    /// The columns from one offset to another: on one line, how far apart they are drawn.
    func columns(from: Int, to: Int) -> Int {
        column(of: to) - column(of: from)
    }

    /// How wide `line` is drawn, in columns; 0 below the text.
    func width(of line: Int) -> Int {
        stops.indices.contains(line) ? stops[line].last?.column ?? 0 : 0
    }

    /// The place between two chars nearest to `column` (a fraction of a cell) on `line`:
    /// left of the text its start, right of it its end, above and below the text its first and last line.
    func offset(line: Int, column: Double) -> Int {
        guard !stops.isEmpty else { return 0 }
        let line = stops[min(max(line, 0), stops.count - 1)]
        var best = line[0]
        for stop in line where abs(Double(stop.column) - column) < abs(Double(best.column) - column) {
            best = stop
        }
        return best.offset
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

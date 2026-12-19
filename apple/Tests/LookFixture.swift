import Foundation
import ImkrCore

@testable import Imkr

/// mobile/look/look.txt, bundled with the tests: the values the Android
/// app's tests check too (android/app/src/test/.../LookFixture.kt reads the
/// same file): glyphs, colours, the spinner, the bee's count, ages, and
/// drawings of a session tree.
struct LookFixture {
    /// A drawing case: the folds it is drawn with and its lines.
    struct Case {
        let folds: [String: Bool]
        let lines: [String]
    }

    private(set) var colours: [String: RGB] = [:]
    private(set) var windows: [Int: RGB] = [:]
    private(set) var states: [AgentState: Look] = [:]
    private(set) var tones: [AgentState: RGB] = [:]
    private(set) var dots: [(state: AgentState, window: Int, look: Look)] = []
    private(set) var symbols: [String: String] = [:]
    /// Room left and right of what, in points.
    private(set) var margins: [String: Double] = [:]
    private(set) var sizes: [String: Double] = [:]
    private(set) var spinnerMs: Int64 = 0
    private(set) var spinner: [String] = []
    private(set) var hives: [(sessions: [[AgentState]], hive: Hive)] = []
    private(set) var ages: [(seconds: UInt64, text: String)] = []
    private(set) var tree = Machine(host: nil, name: "", problem: nil, sessions: [], closed: [])
    private(set) var drawn: [Case] = []
    private(set) var tinted: [Case] = []
    /// Panes' screens by name, and what in each is two columns.
    private(set) var screens: [String: String] = [:]
    private(set) var wide: [String: Set<String>] = [:]

    /// The file, read once.
    static let shared: LookFixture = {
        final class Token {}
        guard let url = Bundle(for: Token.self).url(forResource: "look", withExtension: "txt"),
            let text = try? String(contentsOf: url, encoding: .utf8)
        else { fatalError("look.txt is not in the test bundle (apple/project.yml)") }
        return LookFixture(text)
    }()

    init(_ text: String) {
        var lines = text.components(separatedBy: "\n").makeIterator()
        var name = ""
        var sessions: [Session] = []
        var closed: [Session] = []
        var ids = 0
        while let line = lines.next() {
            if line.trimmingCharacters(in: .whitespaces).isEmpty || line.hasPrefix("#") { continue }
            let f = line.split(separator: " ").map(String.init)
            switch f[0] {
            case "colour": colours[f[1]] = colour(f[2])
            case "window": windows[number(f[1])] = colour(f[2])
            case "state": states[state(f[1])] = Look(glyph: glyph(f[2]), color: colour(f[3]), bold: f[4] == "bold")
            case "tone": tones[state(f[1])] = colour(f[2])
            case "dot":
                dots.append(
                    (state(f[1]), number(f[2]), Look(glyph: glyph(f[3]), color: colour(f[4]), bold: f[5] == "bold")))
            case "symbol": symbols[f[1]] = glyph(f[2])
            case "spinner":
                spinnerMs = Int64(number(f[1]))
                spinner = Array(f.dropFirst(2))
            case "hive":
                let at = f.firstIndex(of: "=") ?? f.count
                let bees = f[1..<at].map { $0 == "-" ? [] : $0.split(separator: ",").map { state(String($0)) } }
                hives.append((bees, Hive(state: state(f[at + 1]), count: number(f[at + 2]))))
            case "age": ages.append((UInt64(number(f[1])), f[2]))
            case "tree": name = f[1]
            case "session":
                let panes = f.dropFirst(5).map { spec -> Pane in
                    let p = spec.split(separator: ":").map(String.init)
                    defer { ids += 1 }
                    let one = pane(ids, p[0], number(p[1]), p[2])
                    return p.count > 3 ? one.doing(state(p[3]), 5) : one
                }
                sessions.append(
                    session(f[1], Array(panes)).with(
                        keeper: f[3] == "keeper", depth: UInt8(number(f[2])), by: f[4] == "-" ? nil : "by " + f[4]))
            case "closed": closed.append(session(f[1]).with(dormant: f[2]))
            case "drawn", "tinted":
                let folds = Dictionary(
                    uniqueKeysWithValues: f.dropFirst().filter { $0 != "-" }.map { fold in
                        let parts = fold.split(separator: "=").map(String.init)
                        return (parts[0], parts[1] == "open")
                    })
                var body: [String] = []
                while let next = lines.next(), next != "end" { body.append(next) }
                if f[0] == "drawn" {
                    drawn.append(Case(folds: folds, lines: body))
                } else {
                    tinted.append(Case(folds: folds, lines: body))
                }
            case "screen":
                var body: [String] = []
                while let next = lines.next(), next != "end" { body.append(next) }
                screens[f[1]] = body.joined(separator: "\n")
            case "wide": wide[f[1]] = Set(f.dropFirst(2))
            case "margin": margins[f[1]] = Double(f[2]) ?? .nan
            case "size": sizes[f[1]] = Double(f[2]) ?? .nan
            default: fatalError("look.txt: what is \(f[0])?")
            }
        }
        tree = Machine(host: nil, name: name, problem: nil, sessions: sessions, closed: closed)
    }

    /// Screen `name` as the core sends it: its two-column chars as cells, counted in UTF-16.
    func screen(_ name: String) -> PaneScreen {
        let text = screens[name] ?? ""
        let twos = wide[name] ?? []
        var cells: [PaneCells] = []
        var at = 0
        for char in text {
            let length = String(char).utf16.count
            if twos.contains(String(char)) {
                cells.append(PaneCells(start: UInt32(at), end: UInt32(at + length), columns: 2))
            }
            at += length
        }
        return PaneScreen(text: text, spans: [], cursor: nil, screenTop: nil, cells: cells)
    }

    private func number(_ text: String) -> Int {
        guard let number = Int(text) else { fatalError("look.txt: no number \(text)") }
        return number
    }

    private func state(_ name: String) -> AgentState {
        switch name {
        case "working": .working
        case "background": .background
        case "blocked": .blocked
        case "idle": .idle
        case "done": .done
        case "failed": .failed
        default: fatalError("look.txt: no state \(name)")
        }
    }

    private func glyph(_ text: String) -> String {
        guard text.hasPrefix("U+"), let code = UInt32(text.dropFirst(2), radix: 16), let scalar = Unicode.Scalar(code)
        else { return text }
        return String(Character(scalar))
    }

    private func colour(_ text: String) -> RGB {
        if let named = colours[text] { return named }
        let parts = text.split(separator: "/")
        guard let hex = UInt32(parts[0], radix: 16) else { fatalError("look.txt: no colour \(text)") }
        return RGB(hex, alpha: parts.count > 1 ? Double(parts[1]) ?? .nan : 1)
    }
}

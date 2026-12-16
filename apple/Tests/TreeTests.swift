import ImkrCore
import Testing

@testable import Imkr

/// The session list's tree with the values of the Android app's TreeTest
/// (android/app/src/test/.../sessions/TreeTest.kt): both apps draw the same
/// rows and lines in the same colours.
struct TreeTests {
    /// mobile/look/look.txt's machine, Android's TreeTest's too: a keeper with two
    /// panes, its bee, that bee's bee and its bee (depth 0 to 3), another
    /// session, two closed ones.
    let machine = LookFixture.shared.tree

    /// The drawing mobile/look/look.txt has for `folds`, which Android's TreeTest checks as well.
    func expected(_ folds: [String: Bool]) -> String {
        LookFixture.shared.drawn.first { $0.folds == folds }?.lines.joined(separator: "\n") ?? "no case"
    }

    /// The rows as a file tree in text: what the lines draw, and a `┬` where a line starts down.
    func drawn(_ folds: [String: Bool] = [:], machines: [Machine]? = nil) -> String {
        treeRows(machines ?? [machine], folds: folds).map { row in
            let label =
                switch row {
                case .machine(let machine, _, _, _, _): machine.name
                case .session(let session, _, _, _, _, _): session.name
                case .window(_, let window, _): "window \(window.number) \(window.name)"
                case .pane(_, let pane, _): pane.program
                case .closed: "closed"
                case .dormant(let session, _): session.name
                }
            var text = draw(row.lines) + label
            if case .session(_, _, _, let byLines?, _, _) = row {
                text += "\n" + draw(byLines) + "by"
            }
            return text
        }.joined(separator: "\n")
    }

    func draw(_ lines: Lines) -> String {
        let rails = lines.rails.map { $0 != nil ? "│ " : "  " }.joined()
        let joint =
            switch lines.joint {
            case nil: ""
            case .some(let joint): joint.next != nil ? "├─" : "└─"
            }
        return rails + joint + (lines.down != nil ? "┬ " : "  ")
    }

    /// The rows' lines by colour, a letter for what each comes from.
    func tinted(_ folds: [String: Bool] = [:]) -> [String] {
        treeRows([machine], folds: folds).map { row in
            let lines = row.lines
            let joint = lines.joint.map { letter($0.to) + letter($0.next) } ?? ""
            return lines.rails.map(letter).joined() + " " + joint + " " + letter(lines.down)
        }
    }

    func letter(_ tint: Tint?) -> String {
        switch tint {
        case nil: "."
        case .machine(let off): off ? "m" : "M"
        case .keeper: "K"
        case .session: "S"
        case .window(let number): "\(number)"
        case .closed: "C"
        }
    }

    @Test func sessionsTheirWindowsPanesAndBeesHangFromTheirParents() {
        #expect(drawn() == expected([:]))
    }

    @Test func eachLineHasTheColourOfWhatItComesFrom() {
        #expect(
            tinted() == LookFixture.shared.tinted.first { $0.folds.isEmpty }?.lines)
        let closed = tinted([Folds.closed(machine).key: true])
        #expect(Array(closed.suffix(3)) == [" M. C", ". CC .", ". C. ."])
        let off = machine.with(problem: "offline")
        let rows = treeRows([off], folds: [Folds.machine(off).key: true])
        #expect(rows.first?.lines.down == .machine(off: true))
    }

    @Test func aMachinesSessionAfterAnOpenOneIsSetApart() {
        let three = machine.with(sessions: machine.sessions + [session("third", pane(6, "zsh", 1, "t"))])
        let keeper = Folds.session(three.sessions[0]).key
        let other = Folds.session(three.sessions[4]).key
        func gaps(_ folds: [String: Bool], top: Bool = true) -> [Lines?] {
            treeRows([three], folds: folds).compactMap { row in
                guard case .session(let session, _, _, _, _, let gap) = row, (session.depth == 0) == top else {
                    return nil
                }
                return .some(gap)
            }
        }
        let machineLine = Lines([.machine(off: false)])
        #expect(gaps([:]) == [nil, machineLine, machineLine])
        #expect(gaps([:], top: false) == [nil, nil, nil])
        #expect(gaps([keeper: false]) == [nil, nil, machineLine])
        #expect(gaps([other: false]) == [nil, machineLine, nil])
        #expect(gaps([keeper: false, other: false]) == [nil, nil, nil])
    }

    @Test func aWindowsPanesHangOnLinesInItsColour() {
        let split = session("split", pane(0, "claude", 1, "web").doing(.blocked, 5), pane(1, "zsh", 1, "web"))
        let alone = machine.with(sessions: [split], closed: [])
        let rows = treeRows([alone], folds: [:])
        let joints = rows.map { row in row.lines.joint.map { letter($0.to) + letter($0.next) } }
        #expect(joints == [nil, "M.", "S.", "11", "1."])
        #expect(letter(rows[2].lines.down) == "1")
    }

    @Test func aSessionsKindGivesItsSymbol() {
        let other = machine.sessions[4]
        #expect(kindOf(other) == .session)
        #expect(kindOf(other.with(keeper: true, depth: 1)) == .keeper)
        #expect(kindOf(other.with(depth: 1)) == .bee)
    }

    @Test func aShutSessionHidesItsPanesAndBees() {
        let folds = [Folds.session(machine.sessions[1]).key: false, Folds.closed(machine).key: true]
        #expect(drawn(folds) == expected(folds))
    }

    @Test func aShutMachineShowsOnlyItselfAShutKeeperOnlyTheOtherSessions() {
        let shut = [Folds.machine(machine).key: false]
        #expect(drawn(shut) == expected(shut))
        let keeper = [Folds.session(machine.sessions[0]).key: false]
        #expect(drawn(keeper) == expected(keeper))
    }

    @Test func aKeeperStartedByAKeeperIsDrawnAtTheRootWithItsBees() {
        let keepers = Machine(
            host: nil, name: "codingmachine", problem: nil,
            sessions: [
                session("laravel-rust", pane(0, "claude", 1, "lr")).with(keeper: true),
                session("site", pane(1, "claude", 1, "s")).with(depth: 1),
                session("laravel-rust-starter", pane(2, "claude", 1, "st")).with(keeper: true, by: "by laravel-rust/0"),
                session("starter-docs", pane(3, "claude", 1, "sd")).with(depth: 1),
            ],
            closed: [])
        let text = drawn(machines: [keepers])
            .replacing(/window \d+ \w+/, with: "window")
        #expect(
            text == """
                ┬ codingmachine
                ├─┬ laravel-rust
                │ ├─┬ window
                │ │ └─  claude
                │ └─┬ site
                │   └─┬ window
                │     └─  claude
                └─┬ laravel-rust-starter
                  │   by
                  ├─┬ window
                  │ └─  claude
                  └─┬ starter-docs
                    └─┬ window
                      └─  claude
                """)
    }

    @Test func panesOfOneWindowHangTogetherWindowsInTheirNumbersOrder() {
        let split = session(
            "split", pane(7, "zsh", 2, "docs"), pane(3, "claude", 1, "web"), pane(4, "cargo", 1, "web"),
            pane(9, "claude", 2, "docs"))
        let windows = windowsOf(split)
        #expect(windows.map(\.number) == [1, 2])
        #expect(windows.map(\.name) == ["web", "docs"])
        #expect(windows.map { $0.panes.map(\.id) } == [[3, 4], [7, 9]])
    }

    @Test func foldsAreKeptByTheAndroidAppsKeys() {
        #expect(Folds.session(machine.sessions[1]) == ("session::bee", true))
        #expect(Folds.session(session("site").with(host: "laptop")) == ("session:laptop:site", true))
        #expect(Folds.machine(machine) == ("machine:box", true))
        #expect(Folds.machine(emptyMachine("desktop", problem: "offline")) == ("off:desktop", false))
        #expect(Folds.closed(machine) == ("closed:box", false))
    }

    @Test func theMachinePairedWithIsHomeByItsAddress() {
        let homes = treeRows(fixtureState.machines, folds: [:]).compactMap { row -> Bool? in
            guard case .machine(_, let home, _, _, _) = row else { return nil }
            return home
        }
        #expect(homes == [true, false, false, false])
        let laptop = treeRows(fixtureState.machines.filter { $0.name == "laptop" }, folds: [:])
        guard case .machine(_, let home, _, _, _) = laptop.first else {
            Issue.record("no machine row")
            return
        }
        #expect(!home)
    }

    @Test func aKeeperAndABeesBeeInTheKeepersHoney() {
        #expect(Honey.keeper == Honey.accent)
        #expect(kindTone(.keeper) == Honey.keeper)
        #expect(kindTone(.bee) == Honey.keeper)
        #expect(kindTone(.session) == Honey.text)
    }

    /// Every piece of every line has the colour of the row it comes from: the
    /// nearest row above whose content starts in its column.
    @Test func everyPieceOfALineHasTheColourOfWhatItComesFrom() {
        let off = machine.with(host: "laptop", name: "laptop", problem: "offline")
        let rows =
            treeRows([machine], folds: [Folds.closed(machine).key: true])
            + treeRows([off], folds: [Folds.machine(off).key: true])
        func content(_ lines: Lines) -> Int { lines.joint != nil ? lines.column + 1 : lines.column }
        var pieces = 0
        var colours = Set<Tint>()
        for (y, row) in rows.enumerated() {
            let lines = row.lines
            func check(_ x: Int, _ tint: Tint, from: Int) {
                guard let origin = (0...max(from, 0)).reversed().first(where: { content(rows[$0].lines) == x }) else {
                    Issue.record("row \(y), column \(x): no origin")
                    return
                }
                #expect(ownTint(rows[origin]) == tint, "row \(y), column \(x), from row \(origin)")
                colours.insert(tint)
                pieces += 1
            }
            for (x, rail) in lines.rails.enumerated() {
                if let rail { check(x, rail, from: y - 1) }
            }
            if let joint = lines.joint {
                check(lines.column, joint.to, from: y - 1)
                if let next = joint.next { check(lines.column, next, from: y - 1) }
            }
            if let down = lines.down { check(content(lines), down, from: y) }
        }
        #expect(pieces > 40)
        #expect(
            colours == [.machine(off: false), .machine(off: true), .keeper, .session, .window(1), .window(2), .closed])
    }

    private func ownTint(_ row: Row) -> Tint? {
        switch row {
        case .machine(let machine, _, _, _, _): .machine(off: machine.problem != nil)
        case .session(let session, _, _, _, _, _): session.keeper || session.depth > 0 ? .keeper : .session
        case .window(_, let window, _): .window(window.number)
        case .closed: .closed
        case .pane, .dormant: nil
        }
    }
}

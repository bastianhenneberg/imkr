import ImkrCore

// The session list as a tree, as the Android app builds it
// (android/.../sessions/Tree.kt): the same rows, the same lines, the same
// colours. Its tests check the values Android's TreeTest checks.

/// What a tree line comes from, which gives it its colour: a line has the
/// colour of what it comes from, all along (src/sidebar.rs `origin`).
enum Tint: Hashable, Sendable {
    /// A machine, in its heading's colour: cyan, grey when it does not answer.
    case machine(off: Bool)
    /// A keeper or a bee, in the keeper's honey.
    case keeper
    /// A session of its own, in the text's colour.
    case session
    /// A window, in the window's colour.
    case window(Int)
    /// The closed group, in its heading's grey.
    case closed

    /// The line's colour: that of what it comes from, dimmed (Android `LINE_ALPHA`).
    var rgb: RGB {
        let full: RGB =
            switch self {
            case .machine(let off): off ? Honey.muted : Honey.cyan
            case .keeper: Honey.keeper
            case .session: Honey.text
            case .window(let number): Honey.window(number)
            case .closed: Honey.muted
            }
        return full.opacity(min(full.alpha, lineAlpha))
    }
}

/// How opaque a line is over the background: dimmer than the text it comes from.
let lineAlpha = 0.7

/// What a session is, which gives it its symbol.
enum Kind: Sendable {
    case session, keeper, bee
}

func kindOf(_ session: Session) -> Kind {
    if session.keeper { return .keeper }
    return session.depth > 0 ? .bee : .session
}

/// The colour of a session's symbol: the keeper's honey for a keeper's hive and a bee's bee, else the text's.
func kindTone(_ kind: Kind) -> RGB {
    switch kind {
    case .keeper, .bee: Honey.keeper
    case .session: Honey.text
    }
}

/// The order states count in, most urgent first (src/protocol.rs `SESSION_ORDER`).
let stateOrder: [AgentState] = [.blocked, .failed, .working, .background, .done, .idle]

func rank(_ state: AgentState) -> Int {
    stateOrder.firstIndex(of: state) ?? stateOrder.count
}

/// The most urgent of `states`, idle without one.
func urgent(_ states: [AgentState]) -> AgentState {
    states.min { rank($0) < rank($1) } ?? .idle
}

/// A session's state: the most urgent of its agents' (src/sidebar.rs `session_state`).
func stateOf(_ session: Session) -> AgentState {
    urgent(session.dots.map(\.state) + session.panes.compactMap(\.agent))
}

/// How a row joins the line of its parent: in from above, `to`, and on to its
/// next sibling, `next`; a row without `next` is the last, a corner.
struct Joint: Hashable, Sendable {
    let to: Tint
    let next: Tint?
}

/// The tree lines a row draws, column by column as a file tree does: rails
/// through the row where not nil, the joint to its parent in the next column,
/// and the line down to its first child.
struct Lines: Hashable, Sendable {
    var rails: [Tint?]
    var joint: Joint?
    var down: Tint?

    init(_ rails: [Tint?], joint: Joint? = nil, down: Tint? = nil) {
        self.rails = rails
        self.joint = joint
        self.down = down
    }

    /// The column of the joint: the row's own content starts one further in.
    var column: Int { rails.count }
}

/// A window of a session: its number, its name (its first pane's directory) and its panes.
struct Window: Hashable, Sendable {
    let number: Int
    let name: String
    let panes: [Pane]
}

/// `session`'s windows, by number, each with its panes in the machine's order.
func windowsOf(_ session: Session) -> [Window] {
    var order: [Int] = []
    var panes: [Int: [Pane]] = [:]
    for pane in session.panes {
        let number = Int(pane.window)
        if panes[number] == nil { order.append(number) }
        panes[number, default: []].append(pane)
    }
    return order.sorted().map { number in
        let mine = panes[number] ?? []
        return Window(number: number, name: mine.first?.dir ?? "", panes: mine)
    }
}

/// A row of the session list, and its tree lines.
enum Row: Hashable, Sendable {
    /// A machine; shut, `hidden` says what goes on in its sessions.
    case machine(Machine, home: Bool, open: Bool, lines: Lines, hidden: Summary)
    /// A session; `byLines` for the line that says who started it, `gapLines`
    /// for the space above it after an open session of its machine.
    case session(Session, open: Bool, lines: Lines, byLines: Lines?, hidden: Summary, gapLines: Lines?)
    case window(Session, Window, lines: Lines)
    case pane(Session, Pane, lines: Lines)
    /// A machine's group of stopped and closed sessions.
    case closed(Machine, open: Bool, lines: Lines)
    case dormant(Session, lines: Lines)

    var lines: Lines {
        switch self {
        case .machine(_, _, _, let lines, _): lines
        case .session(_, _, let lines, _, _, _): lines
        case .window(_, _, let lines): lines
        case .pane(_, _, let lines): lines
        case .closed(_, _, let lines): lines
        case .dormant(_, let lines): lines
        }
    }

    /// The row's key in the list: unique, and the same while it stays.
    var id: String {
        switch self {
        case .machine(let machine, _, _, _, _): Folds.machine(machine).key
        case .session(let session, _, _, _, _, _): Folds.session(session).key
        case .window(let session, let window, _): "window:\(session.host ?? ""):\(session.name):\(window.number)"
        case .pane(let session, let pane, _): "pane:\(session.host ?? ""):\(session.name):\(pane.id)"
        case .closed(let machine, _, _): Folds.closed(machine).key
        case .dormant(let session, _): "dormant:\(session.host ?? ""):\(session.name)"
        }
    }
}

/// The groups that open and shut, each with the key it is kept by and how it starts.
enum Folds {
    /// A machine's group; one that is off starts shut, under a key of its own.
    static func machine(_ machine: Machine) -> (key: String, starts: Bool) {
        machine.problem == nil ? ("machine:\(machine.name)", true) : ("off:\(machine.name)", false)
    }

    /// A session's panes and the sessions it started: open until shut.
    static func session(_ session: Session) -> (key: String, starts: Bool) {
        ("session:\(session.host ?? ""):\(session.name)", true)
    }

    /// A machine's stopped and closed sessions: shut until opened.
    static func closed(_ machine: Machine) -> (key: String, starts: Bool) {
        ("closed:\(machine.name)", false)
    }
}

/// The session list as a tree, as far as `folds` open it: a machine, its
/// sessions, under each its windows with their panes and then its bees, and
/// the machine's closed group last. `windows` gives the windows a session
/// shows: all of them, or with "Needs me" only those where something waits.
func treeRows(
    _ machines: [Machine], folds: [String: Bool], windows: @escaping (Session) -> [Window] = windowsOf
) -> [Row] {
    let shape = TreeShape(folds: folds, windows: windows)
    var rows: [Row] = []
    for machine in machines {
        let (key, starts) = Folds.machine(machine)
        let open = folds[key] ?? starts
        let roots = open ? forest(machine.sessions) : []
        let closed = open && !machine.closed.isEmpty
        let own = Tint.machine(off: machine.problem != nil)
        let count = roots.count + (closed ? 1 : 0)
        // Home by its address, not its place: the list may show another machine alone.
        let home = machine.host == nil
        let hidden = open ? Summary.none : shutSummary(machine.sessions)
        rows.append(
            .machine(machine, home: home, open: open, lines: Lines([], down: count > 0 ? own : nil), hidden: hidden))
        // A gap ends a session above that is open and shows what is under it.
        var openAbove = false
        for (j, node) in roots.enumerated() {
            let start = rows.count
            addSession(node, rails: [], joint: joint(own, j, count), shape: shape, gap: openAbove, to: &rows)
            openAbove = rows.count - start > 1
        }
        if closed {
            addClosed(machine, from: own, folds: folds, to: &rows)
        }
    }
    return rows
}

/// A session and the sessions it started.
private final class Node {
    let session: Session
    var kids: [Node] = []

    init(_ session: Session) {
        self.session = session
    }

    /// Every session under it, down to the deepest.
    var below: [Session] { kids.flatMap { [$0.session] + $0.below } }

    var tint: Tint { kindOf(session) == .session ? .session : .keeper }
}

/// The sessions under their starters: each under the nearest session above it that is less deep.
private func forest(_ sessions: [Session]) -> [Node] {
    var roots: [Node] = []
    var above: [Node] = []
    for session in sessions {
        let node = Node(session)
        while let last = above.last, last.session.depth >= session.depth {
            above.removeLast()
        }
        if let parent = above.last {
            parent.kids.append(node)
        } else {
            roots.append(node)
        }
        above.append(node)
    }
    return roots
}

/// The joint of child `i` of `count` to a parent whose lines are `from`: the last one's a corner.
private func joint(_ from: Tint, _ i: Int, _ count: Int) -> Joint {
    Joint(to: from, next: i < count - 1 ? from : nil)
}

/// What the tree shows of a session: as far as `folds` open it, its `windows`.
private struct TreeShape {
    let folds: [String: Bool]
    let windows: (Session) -> [Window]
}

private func addSession(
    _ node: Node, rails: [Tint?], joint parentJoint: Joint, shape: TreeShape, gap: Bool = false, to rows: inout [Row]
) {
    let session = node.session
    let (key, starts) = Folds.session(session)
    let open = shape.folds[key] ?? starts
    let windows = open ? shape.windows(session) : []
    let kids = open ? node.kids : []
    let own = node.tint
    let count = windows.count + kids.count
    let down: Tint? = count > 0 ? own : nil
    let under = rails + [parentJoint.next]
    rows.append(
        .session(
            session, open: open, lines: Lines(rails, joint: parentJoint, down: down),
            byLines: session.by.map { _ in Lines(under + [down]) },
            hidden: open ? openSummary(node.below) : shutSummary(node.below),
            gapLines: gap ? Lines(rails + [parentJoint.to]) : nil))
    for (i, window) in windows.enumerated() {
        let toWindow = joint(own, i, count)
        let tint = Tint.window(window.number)
        rows.append(.window(session, window, lines: Lines(under, joint: toWindow, down: tint)))
        let inWindow = under + [toWindow.next]
        for (j, pane) in window.panes.enumerated() {
            rows.append(.pane(session, pane, lines: Lines(inWindow, joint: joint(tint, j, window.panes.count))))
        }
    }
    for (i, kid) in kids.enumerated() {
        addSession(kid, rails: under, joint: joint(own, windows.count + i, count), shape: shape, to: &rows)
    }
}

/// The closed group: always the machine's last row, its sessions under it.
private func addClosed(_ machine: Machine, from: Tint, folds: [String: Bool], to rows: inout [Row]) {
    let (key, starts) = Folds.closed(machine)
    let open = folds[key] ?? starts
    rows.append(
        .closed(machine, open: open, lines: Lines([], joint: Joint(to: from, next: nil), down: open ? .closed : nil)))
    guard open else { return }
    for (i, session) in machine.closed.enumerated() {
        rows.append(.dormant(session, lines: Lines([nil], joint: joint(.closed, i, machine.closed.count))))
    }
}

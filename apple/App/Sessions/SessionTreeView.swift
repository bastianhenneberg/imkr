import ImkrCore
import SwiftUI
import UIKit

/// The session list as imkr's sidebar draws it, as the Android app does
/// (sessions/SessionTree.kt, SessionRow.kt, TreeLines.kt): machines, their
/// sessions with their windows and panes, bees under their keeper, the lines
/// of the tree in the colour of what they come from, and the closed group.
struct SessionTreeView: View {
    /// The rows to draw (`treeRows`), as the filter and the folds leave them.
    let rows: [Row]
    /// Keepers have the button for their answers behind their name.
    let answersButton: Bool
    let actions: SessionsActions
    /// A long press asked to close a session: the list asks first.
    let onAskClose: (Session) -> Void
    @ScaledMetric(relativeTo: .body) private var textSize = TreeLook.textSize

    var body: some View {
        let look = TreeLook(textSize: textSize)
        LazyVStack(spacing: 0) {
            ForEach(rows, id: \.id) { row in
                TreeRow(row: row, look: look, answersButton: answersButton, actions: actions, onAskClose: onAskClose)
            }
        }
        .padding(.vertical, 8)
    }
}

/// The tree's measures, from the list's monospace character so the lines fit
/// at any text size: a column is one and a half characters.
struct TreeLook: Sendable {
    /// The list's text size, as Android's 14 sp.
    static let textSize = 14.0
    /// The list's edge: a machine's heading starts there.
    static let edge: CGFloat = 12

    let textSize: Double
    let char: CGFloat

    init(textSize: Double) {
        self.textSize = textSize
        let font = UIFont.monospacedSystemFont(ofSize: textSize, weight: .regular)
        char = ("0" as NSString).size(withAttributes: [.font: font]).width
    }

    var font: Font { .system(size: textSize, design: .monospaced) }
    /// A line of text, as Android's 20 sp over 14.
    var line: CGFloat { textSize * 20 / 14 }
    /// A session's row; windows and panes lower, so they read as one block under it.
    var row: CGFloat { textSize * 40 / 14 }
    var nestedRow: CGFloat { textSize * 32 / 14 }
    /// A row's symbol: a line of text high.
    var icon: CGFloat { textSize * 18 / 14 }
    /// The space above a machine's session after an open one.
    var gap: CGFloat { 16 }

    func centre(_ i: Int) -> CGFloat {
        Self.edge + char / 2 + char * 1.5 * CGFloat(i)
    }

    /// Where a text row with `lines` starts: its first character over the column after its joint.
    func textStart(_ lines: Lines) -> CGFloat {
        centre(lines.joint == nil ? lines.column : lines.column + 1) - char / 2
    }
}

/// Draws `lines` behind a row: rails through it, its joint to its parent at
/// `anchor` (the row's middle without one), stopping `reach` short of its first
/// character, and the start of its line down to its children, `drop` under the anchor.
struct TreeLines: View {
    let lines: Lines
    let look: TreeLook
    var anchor: ((CGFloat) -> CGFloat)?
    var reach: CGFloat?
    var drop: CGFloat?

    var body: some View {
        let lines = lines
        let look = look
        let anchor = anchor
        let reach = reach ?? look.char / 2 + 2
        let drop = drop ?? look.char
        Canvas { context, size in
            let y = anchor?(size.height) ?? size.height / 2
            func rail(_ tint: Tint, _ i: Int, _ from: CGFloat, _ to: CGFloat) {
                guard to > from else { return }
                let x = look.centre(i)
                var path = Path()
                path.move(to: CGPoint(x: x, y: from))
                path.addLine(to: CGPoint(x: x, y: to))
                context.stroke(path, with: .color(tint.rgb.color), lineWidth: 1)
            }
            for (i, tint) in lines.rails.enumerated() {
                if let tint { rail(tint, i, 0, size.height) }
            }
            let column = lines.column
            if let joint = lines.joint {
                rail(joint.to, column, 0, y)
                if let next = joint.next { rail(next, column, y, size.height) }
                var branch = Path()
                branch.move(to: CGPoint(x: look.centre(column), y: y))
                branch.addLine(to: CGPoint(x: look.centre(column + 1) - reach, y: y))
                context.stroke(branch, with: .color(joint.to.rgb.color), lineWidth: 1)
            }
            if let down = lines.down {
                rail(down, lines.joint == nil ? column : column + 1, y + drop, size.height)
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

private struct TreeRow: View {
    let row: Row
    let look: TreeLook
    let answersButton: Bool
    let actions: SessionsActions
    let onAskClose: (Session) -> Void

    private var onFold: (String, Bool) -> Void { actions.fold }
    private var onOpen: (WindowRoute) -> Void { actions.open }

    var body: some View {
        switch row {
        case .machine(let machine, let home, let open, let lines, let hidden):
            MachineHeading(machine: machine, home: home, open: open, lines: lines, hidden: hidden, look: look) {
                onFold(Folds.machine(machine).key, !open)
            }
        case .session(let session, let open, let lines, let byLines, let hidden, let gapLines):
            SessionRowView(
                session: session, open: open, lines: lines, byLines: byLines, hidden: hidden, gapLines: gapLines,
                look: look, answersButton: answersButton, onFold: { onFold(Folds.session(session).key, $0) },
                onOpen: { onOpen(WindowRoute(session: session, selected: firstPane(of: session.panes)?.id ?? 0)) },
                onQuestions: { actions.questions(session) }, onAnswers: { actions.answers(session) },
                onLater: { actions.later(session, session.later == nil) },
                onClose: { onAskClose(session) })
        case .window(let session, let window, let lines):
            WindowRowView(window: window, lines: lines, look: look) {
                onOpen(WindowRoute(session: session, selected: firstPane(of: window.panes)?.id ?? 0))
            }
            .accessibilityIdentifier("window.\(session.name).\(window.number)")
        case .pane(let session, let pane, let lines):
            PaneRowView(pane: pane, lines: lines, look: look) {
                onOpen(WindowRoute(session: session, selected: pane.id))
            }
            .accessibilityIdentifier("pane.\(session.name).\(pane.program).\(pane.id)")
        case .closed(let machine, let open, let lines):
            Fold(
                text: String(localized: "Closed (\(String(machine.closed.count)))"), open: open, color: Honey.muted,
                bold: false, lines: lines, look: look
            ) {
                onFold(Folds.closed(machine).key, !open)
            }
        case .dormant(let session, let lines):
            HStack {
                Text(Glyphs.dormant + " " + session.name)
                    .lineLimit(1)
                Spacer(minLength: 8)
                if let dormant = session.dormant { Text(dormant) }
            }
            .font(look.font)
            .foregroundStyle(Honey.muted.color)
            .padding(.leading, look.textStart(lines))
            .padding(.trailing, TreeLook.edge)
            .padding(.vertical, 4)
            .frame(minHeight: look.line + 8)
            .background(TreeLines(lines: lines, look: look))
        }
    }
}

/// The pane a session's or window's row opens: its first agent's, else its first.
func firstPane(of panes: [Pane]) -> Pane? {
    panes.first { $0.agent != nil } ?? panes.first
}

/// A heading that opens and shuts what is under it: its arrow, its text, a
/// note and what goes on under it at its right.
private struct Fold: View {
    let text: String
    let open: Bool
    let color: RGB
    let bold: Bool
    let lines: Lines
    let look: TreeLook
    var note: String?
    var hidden = Summary.none
    let onToggle: () -> Void

    var body: some View {
        Button(action: onToggle) {
            HStack(spacing: 0) {
                Text((open ? Glyphs.open : Glyphs.shut) + " " + text)
                    .font(look.font.weight(bold ? .bold : .regular))
                    .foregroundStyle(color.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 8)
                if let note {
                    Text(note).font(look.font).foregroundStyle(Honey.muted.color).lineLimit(1)
                }
                HiddenMarks(summary: hidden, look: look)
                    .padding(.leading, hidden.isEmpty ? 0 : 8)
            }
            .padding(.leading, look.textStart(lines))
            .padding(.trailing, TreeLook.edge)
            .padding(.vertical, 6)
            .frame(minHeight: look.line + 12)
            .background(TreeLines(lines: lines, look: look))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityValue(open ? Text("open") : Text("shut"))
    }
}

private struct MachineHeading: View {
    let machine: Machine
    let home: Bool
    let open: Bool
    let lines: Lines
    let hidden: Summary
    let look: TreeLook
    let onToggle: () -> Void

    var body: some View {
        let off = machine.problem != nil
        Fold(
            text: (home ? Glyphs.home : Glyphs.away) + " " + machine.name, open: open,
            color: off ? Honey.muted : Honey.cyan, bold: !off, lines: lines, look: look, note: note, hidden: hidden,
            onToggle: onToggle)
    }

    private var note: String? {
        if machine.problem == "offline" { return String(localized: "off") }
        if let problem = machine.problem { return problem }
        return machine.sessions.isEmpty ? String(localized: "no sessions") : nil
    }
}

/// What goes on under a row at its right: the questions under a shut row as
/// their chip, then the bee in the most urgent state's colour with how many.
struct HiddenMarks: View {
    let summary: Summary
    let look: TreeLook

    var body: some View {
        if !summary.isEmpty {
            HStack(spacing: 4) {
                if summary.questions > 0 {
                    QuestionsChip(count: summary.questions, look: look)
                }
                if let hive = summary.hive {
                    let state = Glyphs.look(hive.state)
                    let bee = Text(Glyphs.bee).font(.custom(Fonts.symbols, fixedSize: look.textSize))
                    let count = Text(String(hive.count)).font(look.font)
                    Text("\(bee)\(count)")
                        .fontWeight(state.bold ? .bold : .regular)
                        .foregroundStyle(Glyphs.stateColor(hive.state).color)
                        .lineLimit(1)
                }
            }
        }
    }
}

/// A keeper's open questions: the speech bubble with a question mark and how
/// many, outlined and filled in the accent.
struct QuestionsChip: View {
    let count: Int
    let look: TreeLook

    var body: some View {
        HStack(spacing: 4) {
            SymbolText(glyph: Glyphs.questions, color: Honey.accent, size: look.textSize)
            Text(String(count)).font(look.font.bold()).foregroundStyle(Honey.accent.color)
        }
        .padding(.leading, 8)
        .padding(.trailing, 10)
        .frame(height: 32 * look.textSize / 14)
        .background(Capsule().fill(Honey.accent.opacity(0.16).color))
        .overlay(Capsule().strokeBorder(Honey.accent.color, lineWidth: 1))
        .padding(.trailing, 4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("\(String(count)) open questions"))
    }
}

/// One of the sidebar's Nerd Font symbols, drawn from the bundled font.
struct SymbolText: View {
    let glyph: String
    let color: RGB
    let size: Double

    var body: some View {
        Text(glyph)
            .font(.custom(Fonts.symbols, fixedSize: size))
            .foregroundStyle(color.color)
            .lineLimit(1)
    }
}

/// A session as the sidebar draws it, behind an arrow that opens and shuts
/// its windows and bees: `?N` for a keeper's questions, its symbol and name,
/// the button for a keeper's answers right behind it, its agents' dots and
/// the mark of the sessions under it.
private struct SessionRowView: View {
    let session: Session
    let open: Bool
    let lines: Lines
    let byLines: Lines?
    let hidden: Summary
    let gapLines: Lines?
    let look: TreeLook
    let answersButton: Bool
    let onFold: (Bool) -> Void
    let onOpen: () -> Void
    let onQuestions: () -> Void
    let onAnswers: () -> Void
    let onLater: () -> Void
    let onClose: () -> Void

    /// How wide the fold button is drawn, and how far from its arrow's middle its line stops and starts.
    private let foldWidth: CGFloat = 32
    private let arrowReach: CGFloat = 7

    var body: some View {
        VStack(spacing: 0) {
            if let gapLines {
                TreeLines(lines: gapLines, look: look).frame(height: look.gap)
            }
            HStack(spacing: 0) {
                Button {
                    onFold(!open)
                } label: {
                    Image(systemName: open ? "chevron.down" : "chevron.right")
                        .font(.system(size: look.textSize, weight: .semibold))
                        .foregroundStyle(Honey.muted.color)
                        .frame(width: foldWidth, height: look.row)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Session \(session.name)"))
                .accessibilityValue(open ? Text("open") : Text("shut"))
                if session.questions > 0 {
                    Button(action: onQuestions) {
                        QuestionsChip(count: Int(session.questions), look: look)
                            .frame(minHeight: look.row)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text(questionsSaid))
                    .accessibilityAddTraits(.isButton)
                    .accessibilityIdentifier("questions.\(session.name)")
                }
                if session.keeper && answersButton {
                    keeper
                } else {
                    Button(action: onOpen) {
                        HStack(spacing: 0) {
                            SessionName(session: session, look: look)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            SessionMarks(session: session, look: look)
                            HiddenMarks(summary: hidden, look: look)
                        }
                        .frame(minHeight: look.row)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("session.open.\(session.name)")
                }
            }
            .padding(.leading, max(0, look.centre(lines.column + 1) - foldWidth / 2))
            .padding(.trailing, TreeLook.edge)
            .background(TreeLines(lines: lines, look: look, reach: arrowReach, drop: arrowReach))
            // A long press offers to mark it "later at the computer", or to take that mark off, and to
            // close it, asked first (Android: the row's long-press menu).
            .contentShape(Rectangle())
            .contextMenu {
                Button(action: onLater) {
                    Label {
                        Text(laterSaid(session))
                    } icon: {
                        Image(systemName: session.later == nil ? "clock" : "clock.badge.xmark")
                    }
                }
                .accessibilityIdentifier("session.later")
                Button("Close session…", systemImage: "xmark", role: .destructive, action: onClose)
                    .accessibilityIdentifier("session.close")
            }
            if let by = session.by, let byLines {
                Text(by)
                    .font(look.font)
                    .foregroundStyle(Honey.muted.color)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, look.textStart(byLines))
                    .padding(.trailing, TreeLook.edge)
                    .background(TreeLines(lines: byLines, look: look))
            }
        }
    }

    /// A keeper's name with the button for its answers right behind it: a long
    /// name is cut, not the button. The rest of the row opens the session as
    /// its name does.
    @ViewBuilder
    private var keeper: some View {
        Button(action: onOpen) {
            SessionName(session: session, look: look)
                .frame(minHeight: look.row)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .layoutPriority(1)
        .accessibilityValue(hidden.questions > 0 ? Text("\(String(hidden.questions)) open questions") : Text(""))
        .accessibilityIdentifier("session.open.\(session.name)")
        Button("Answers of \(session.name)", systemImage: "text.bubble", action: onAnswers)
            .labelStyle(.iconOnly)
            .font(.system(size: look.textSize))
            .foregroundStyle(Honey.keeper.color)
            .frame(width: 44, height: look.row)
            .contentShape(Rectangle())
            .buttonStyle(.plain)
            .accessibilityIdentifier("answers.\(session.name)")
        Button(action: onOpen) {
            HStack(spacing: 0) {
                SessionMarks(session: session, look: look)
                HiddenMarks(summary: hidden, look: look)
            }
            .fixedSize()
            .frame(maxWidth: .infinity, minHeight: look.row, alignment: .trailing)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // Said with the name, whose tap does the same.
        .accessibilityHidden(true)
    }

    private var questionsSaid: String {
        session.questions == 1
            ? String(localized: "1 open question of \(session.name)")
            : String(localized: "\(String(session.questions)) open questions of \(session.name)")
    }
}

/// What the session is — a hive for a keeper, a bee for a session another one
/// started, else a terminal — then its name in bold.
private struct SessionName: View {
    let session: Session
    let look: TreeLook

    var body: some View {
        let kind = kindOf(session)
        let symbol =
            switch kind {
            case .bee: Glyphs.bee
            case .keeper: Glyphs.keeper
            case .session: Glyphs.session
            }
        let name = Text(session.name).fontWeight(.bold)
            .foregroundStyle(session.keeper ? Honey.keeper.color : Honey.text.color)
        let elsewhere = Text(session.elsewhere.map { " · \($0)" } ?? "").foregroundStyle(Honey.muted.color)
        // One view: the row's frames are for the whole of it, not for each part.
        HStack(spacing: 0) {
            SymbolText(glyph: symbol, color: kindTone(kind), size: look.textSize)
                .frame(width: look.icon)
                .padding(.trailing, 6)
                .accessibilityLabel(kindSaid(kind))
            Text("\(name)\(elsewhere)")
                .font(look.font)
                .lineLimit(1)
                .truncationMode(.tail)
        }
    }

    private func kindSaid(_ kind: Kind) -> Text {
        switch kind {
        case .bee: Text("Bee")
        case .keeper: Text("Keeper")
        case .session: Text("Session")
        }
    }
}

/// The mark "later at the computer" and the session's agents' dots.
private struct SessionMarks: View {
    let session: Session
    let look: TreeLook

    var body: some View {
        if session.later != nil {
            SymbolText(glyph: Glyphs.later, color: Honey.cyan, size: look.textSize)
                .padding(.horizontal, 6)
                .accessibilityLabel(Text("Later at the computer"))
        }
        dots
            .font(look.font)
            .lineLimit(1)
    }

    private var dots: Text {
        session.dots.reduce(Text("")) { text, dot in
            let look = Glyphs.dot(dot.state, window: Int(dot.window))
            let glyph = Text(look.glyph)
                .font(.custom(Fonts.symbols, fixedSize: self.look.textSize))
                .fontWeight(look.bold ? .bold : .regular)
                .foregroundStyle(look.color.color)
            return Text("\(text)\(glyph) ")
        }
    }
}

/// A window of a session: its symbol, number and name in the window's colour, and how many panes it has.
private struct WindowRowView: View {
    let window: Window
    let lines: Lines
    let look: TreeLook
    let onOpen: () -> Void

    var body: some View {
        let color = Honey.window(window.number)
        Button(action: onOpen) {
            HStack(spacing: 0) {
                SymbolText(glyph: Glyphs.window, color: color, size: look.textSize)
                    .frame(width: look.icon, height: look.icon)
                    .padding(.trailing, 6)
                let number = Text(String(window.number)).fontWeight(.bold)
                Text("\(number)\(window.name.isEmpty ? "" : " " + window.name)")
                    .font(look.font)
                    .foregroundStyle(color.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 8)
                Text(window.panes.count == 1 ? "1 pane" : "\(String(window.panes.count)) panes")
                    .font(look.font)
                    .foregroundStyle(Honey.muted.color)
            }
            .padding(.leading, look.textStart(lines))
            .padding(.trailing, TreeLook.edge)
            .frame(minHeight: look.nestedRow)
            .background(TreeLines(lines: lines, look: look))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// A pane as the sidebar's agents section draws an agent: its state (a
/// shell's prompt without an agent), the program, how long; what it says it
/// does underneath.
private struct PaneRowView: View {
    let pane: Pane
    let lines: Lines
    let look: TreeLook
    let onOpen: () -> Void

    private let top: CGFloat = 2

    var body: some View {
        let count = pane.title.isEmpty ? 1 : 2
        let line = look.line
        let top = top
        Button(action: onOpen) {
            VStack(alignment: .leading, spacing: 0) {
                firstLine
                if !pane.title.isEmpty {
                    Text(AttributedString.withSymbols("   " + pane.title, size: look.textSize))
                        .font(look.font)
                        .foregroundStyle(Honey.muted.color)
                        .lineLimit(1)
                        .frame(height: line)
                }
            }
            .padding(.leading, look.textStart(lines))
            .padding(.trailing, TreeLook.edge)
            .padding(.vertical, top)
            .frame(minHeight: look.nestedRow)
            // A pane lower than its row is centred in it: its first line's middle moves down with it.
            .background(
                TreeLines(
                    lines: lines, look: look,
                    anchor: { height in (height - (top * 2 + line * CGFloat(count))) / 2 + top + line / 2 }
                )
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var firstLine: some View {
        let state = pane.agent.map(Glyphs.look)
        return HStack(spacing: 0) {
            Group {
                if let state, pane.agent == .working {
                    Spinner(look: state, font: look.font)
                } else if let state {
                    Text(state.glyph).font(look.font).fontWeight(state.bold ? .bold : .regular)
                        .foregroundStyle(state.color.color)
                } else {
                    SymbolText(glyph: Glyphs.shell, color: Honey.muted, size: look.textSize)
                }
            }
            .frame(width: look.icon, height: look.icon)
            .padding(.trailing, 6)
            Text(pane.program)
                .font(look.font)
                .fontWeight(state?.bold == true ? .bold : .regular)
                .foregroundStyle((state?.color ?? Honey.text).color)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            if pane.agent != nil {
                Text(age(pane.since)).font(look.font).foregroundStyle(Honey.muted.color)
            }
        }
        .frame(height: look.line)
    }
}

/// A working agent's mark, turning on its own clock (Android: sessions/Spinner.kt).
private struct Spinner: View {
    let look: Look
    let font: Font
    @State private var start = Date.now

    var body: some View {
        TimelineView(.periodic(from: start, by: Double(Glyphs.spinnerFrameMs) / 1000)) { context in
            let elapsed = Int64(context.date.timeIntervalSince(start) * 1000)
            Text(Glyphs.spinner[Glyphs.spinnerFrame(max(0, elapsed))])
                .font(font)
                .foregroundStyle(look.color.color)
        }
        .accessibilityLabel(Text("working"))
    }
}

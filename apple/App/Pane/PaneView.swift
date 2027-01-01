import ImkrCore
import SwiftUI

/// A pane's screen, live, with the key bar and the input line under it and
/// its session's windows over it.
struct PaneView: View {
    let heading: PaneHeading
    let moves: PaneMoves
    let onUnpaired: () -> Void
    @State private var model: PaneModel
    @State private var notes: NotesModel
    @State private var talk: TalkModel
    @State private var noting = false
    @State private var fit: PaneFit?
    @State private var zoom = PaneZoom()
    @Environment(\.scenePhase) private var scenePhase
    private let access: any MicrophoneAccess

    init(
        core: any Core, paired: Paired, address: PaneAddress, heading: PaneHeading, moves: PaneMoves,
        onUnpaired: @escaping () -> Void, access: any MicrophoneAccess = Microphones.access
    ) {
        self.heading = heading
        self.moves = moves
        self.onUnpaired = onUnpaired
        self.access = access
        _model = State(initialValue: PaneModel(core: core, paired: paired, address: address))
        _talk = State(initialValue: TalkModel(core: core, paired: paired, address: address))
        _notes = State(initialValue: NotesModel(client: core.client(paired), address: address))
    }

    /// What the watch depends on: a new size, or "Phone size" switched, watch again; the conversation, not at all.
    private struct Watching: Equatable {
        let fit: PaneFit?
        let phoneSize: Bool
        let talking: Bool
    }

    var body: some View {
        let model = model
        let notes = notes
        let talk = talk
        let counted = notesWaiting(read: nil, session: heading.session, pane: heading.pane)
        var shown = heading
        shown.notes = notesWaiting(read: notes.open, session: heading.session, pane: heading.pane)
        let access = access
        return PaneScreenView(
            heading: shown,
            state: PaneState(
                shown: model.shown, readProblem: model.readProblem, sendProblem: model.sendProblem,
                scrollProblem: model.wheel.problem, sending: model.sending, phoneSize: model.phoneSize,
                scrolledBack: model.wheel.back, dictation: model.dictation.state,
                talk: model.talking ? talk.state : nil),
            draft: $model.draft, zoom: $zoom, cursor: $model.cursor,
            actions: PaneActions(
                fit: { fit = $0 },
                key: { key in Task { await model.type(key) } },
                send: { enter in Task { await model.send(enter: enter) } },
                direct: { model.direct($0) },
                phoneSize: { on in Task { await model.setPhoneSize(on) } },
                wheel: { model.wheel.turn($0) },
                toEnd: { model.wheel.toEnd() },
                talk: { model.setTalking($0) },
                talked: TalkActions(
                    older: { Task { await talk.older() } },
                    open: { order in Task { await talk.open(order) } },
                    shut: { talk.shut() },
                    terminal: { model.setTalking(false) }),
                notes: {
                    noting = true
                    Task { await notes.refresh() }
                },
                microphone: MicrophoneActions(
                    allowed: { access.allowed },
                    ask: {
                        Task {
                            if !(await access.ask()) { model.dictation.take(.refused) }
                        }
                    },
                    step: { model.dictation.take($0) }),
                moves: moves)
        )
        .sheet(isPresented: $noting) {
            NotepadView(
                state: NotesState(
                    notes: notes.notes, busy: notes.busy, problem: notes.said, tooOld: notes.problem == .TooOld),
                draft: $notes.draft,
                actions: NotesActions(
                    add: { Task { await notes.add() } },
                    send: { index in Task { await notes.send(index) } },
                    remove: { index in Task { await notes.remove(index) } })
            )
            .privacyCover()
        }
        .task {
            await notes.refresh()
        }
        .task {
            await model.dictation.ask()
        }
        .onChange(of: counted) { _, waiting in
            Task { await notes.counted(waiting) }
        }
        .onChange(of: notes.unpaired) { _, gone in
            if gone { onUnpaired() }
        }
        .onChange(of: scenePhase) { _, phase in
            // No recording in the background: leaving the app ends the recording,
            // and what was said goes into the draft (never into the pane by itself).
            if phase != .active { model.dictation.take(.leave) }
        }
        .task(id: Watching(fit: fit, phoneSize: model.phoneSize, talking: model.talking)) {
            guard let fit else { return }
            // A keyboard opens and folds away in steps: watched again once the size rests.
            if model.screen != nil {
                try? await Task.sleep(for: .milliseconds(250))
                if Task.isCancelled { return }
            }
            await model.watch(fit: fit)
        }
        .task(id: model.talking) {
            if model.talking { await talk.follow() }
        }
        .onChange(of: model.unpaired || talk.unpaired) { _, gone in
            if gone { onUnpaired() }
        }
        .onDisappear {
            model.dictation.cancel()
            Task { await model.release() }
        }
    }
}

/// What a pane screen is about: its title `label`, and once known its
/// `session`, whose windows and layout show over the pane numbered `pane`; the
/// layout only while `layout` (folded away to begin with). `waiting`: the other
/// sessions that wait for the person, the next one to go to first. `changing`:
/// a split or close from here on its way; `changeProblem`: why the last one
/// failed (Android: pane/PaneHeading.kt).
struct PaneHeading {
    var label: String
    var session: Session?
    var pane: UInt64 = 0
    var layout = false
    var waiting: [Session] = []
    var changing = false
    var changeProblem: String?
    /// The notes on its notepad not handed to the agent yet.
    var notes = 0
}

/// What the pane shows, from its model.
struct PaneState {
    var shown: PaneShown?
    var readProblem: String?
    var sendProblem: String?
    var scrollProblem: String?
    var sending = false
    var phoneSize = true
    /// Wheel notches the pane's program scrolled back from its end for this phone.
    var scrolledBack = 0
    /// The microphone in the input: shown or not, recording, and what to say.
    var dictation = DictationState()
    /// The conversation in the terminal's place, if it is what shows.
    var talk: TalkState?
}

/// Where the pane screen goes from here, and what it changes in its session.
struct PaneMoves {
    /// Another pane of the session, from the window tabs or the layout.
    var switchTo: (Pane) -> Void = { _ in }
    /// Opens the next session that waits for the person (`PaneHeading.waiting`).
    var nextWaiting: () -> Void = {}
    /// The window's layout of panes shown or folded away.
    var showLayout: (Bool) -> Void = { _ in }
    /// A shell beside or below the pane, or in a new window.
    var split: (PaneSplit) -> Void = { _ in }
    /// Opens what the session's keeper answered the person.
    var answers: () -> Void = {}
    /// Closes the pane, its window or its session; the person was asked first.
    var shut: (CloseTarget) -> Void = { _ in }
}

/// What the pane screen asks for (Android: pane/PaneActions.kt).
struct PaneActions {
    var fit: (PaneFit) -> Void = { _ in }
    var key: (PaneKey) -> Void = { _ in }
    /// Types the draft, followed by Enter if asked.
    var send: (Bool) -> Void = { _ in }
    var direct: ([Typed]) -> Void = { _ in }
    var phoneSize: (Bool) -> Void = { _ in }
    /// A drag past the text: the wheel turned some notches over the pane, positive up.
    var wheel: (Int) -> Void = { _ in }
    /// Back to the end of what the pane's program scrolled back.
    var toEnd: () -> Void = {}
    /// The conversation in the terminal's place, or the terminal again.
    var talk: (Bool) -> Void = { _ in }
    /// What the conversation asks for.
    var talked = TalkActions()
    /// Opens the pane's notepad.
    var notes: () -> Void = {}
    var microphone = MicrophoneActions()
    var moves = PaneMoves()
}

/// What the pane screen shows, from plain values: over the pane, once its
/// session is known, the session's windows and the layout of its window
/// (`Switcher`), and where an agent runs the switch between the terminal and
/// the conversation (`TalkSwitch`); the text (a spinner until it comes), the machine's or the
/// connection's words, the key bar and the input line, in imkr's colours. In
/// the bar: the title and how many other sessions wait for the person, the
/// switch that shows the window's layout (when the window has more than one
/// pane), the phone size switch and the menu that splits and closes
/// (Android: pane/PaneScreen.kt).
struct PaneScreenView: View {
    let heading: PaneHeading
    let state: PaneState
    @Binding var draft: String
    @Binding var zoom: PaneZoom
    var cursor: Binding<Range<Int>?> = .constant(nil)
    var actions = PaneActions()
    @ScaledMetric(relativeTo: .body) private var fontSize = PaneFont.readable
    @State private var asked: CloseTarget?
    /// Kept while the terminal shows.
    @State private var place = TalkPlace()

    var body: some View {
        VStack(spacing: 0) {
            if let session = heading.session {
                HStack(alignment: .top, spacing: 0) {
                    Switcher(session: session, current: heading.pane, layout: heading.layout) { pane in
                        actions.moves.switchTo(pane)
                    }
                    // Once chosen it stays, or there would be no way back when the agent ends.
                    if state.talk != nil || session.hasAgent(heading.pane) {
                        TalkSwitch(talking: state.talk != nil, onTalk: actions.talk)
                    }
                }
            }
            Group {
                if let talk = state.talk {
                    TalkView(state: talk, place: $place, actions: actions.talked)
                } else if let shown = state.shown {
                    ZStack(alignment: .bottomTrailing) {
                        PaneCanvas(
                            shown: shown, zoom: $zoom, fontSize: fontSize, onFit: actions.fit,
                            onWheel: actions.wheel)
                        // Read above the end, here or in the program: one tap back.
                        if zoom.up > 0 || state.scrolledBack > 0 {
                            ToEnd {
                                zoom.toEnd()
                                actions.toEnd()
                            }
                            .padding(12)
                        }
                    }
                } else {
                    // Measured all the same: the pane is watched at this size.
                    Color.clear
                        .onGeometryChange(for: CGSize.self, of: \.size) { size in
                            actions.fit(PaneSize.fit(pane: size, cell: PaneFont.cell(fontSize)))
                        }
                        .overlay { ProgressView().tint(Honey.accent.color) }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .clipped()
            VStack(alignment: .leading, spacing: 8) {
                problems
                DictationLine(dictation: state.dictation)
                InputBar(
                    draft: $draft, cursor: cursor, sending: state.sending,
                    typing: state.talk?.typing ?? true, dictation: state.dictation,
                    onKey: actions.key, onSend: actions.send, onDirect: actions.direct,
                    microphone: actions.microphone)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
        .background(Honey.background.color)
        .toolbar { bar }
        .alert(
            closeWords?.title ?? "", isPresented: Binding(get: { asked != nil }, set: { if !$0 { asked = nil } }),
            presenting: asked
        ) { target in
            Button(closeWords?.confirm ?? "", role: .destructive) {
                asked = nil
                actions.moves.shut(target)
            }
            Button("Cancel", role: .cancel) { asked = nil }
        } message: { _ in
            Text(closeWords?.message ?? "")
        }
    }

    /// What closing what was asked closes, in words: the session itself for its last pane or window.
    private var closeWords: CloseWords? {
        guard let asked, let session = heading.session else { return nil }
        return CloseWords(session, closing(session, asked))
    }

    @ViewBuilder
    private var problems: some View {
        let said = [
            // Of the terminal, which is not read while the conversation shows.
            state.readProblem.flatMap { state.talk == nil ? $0 : nil }.map {
                String(localized: "Not up to date: \($0)")
            },
            state.sendProblem,
            state.scrollProblem.map { String(localized: "Not scrolled: \($0)") },
            heading.changeProblem.map { String(localized: "Not done: \($0)") },
        ].compactMap(\.self)
        ForEach(said, id: \.self) { problem in
            Text(problem)
                .font(.footnote)
                .foregroundStyle(Honey.danger.color)
                .accessibilityIdentifier("pane.problem")
        }
    }

    @ToolbarContentBuilder
    private var bar: some ToolbarContent {
        ToolbarItem(placement: .principal) {
            HStack(spacing: 6) {
                Text(heading.label)
                    .font(.headline)
                    .foregroundStyle(Honey.text.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                if let next = heading.waiting.first {
                    WaitingCount(count: heading.waiting.count, next: next.name, onTap: actions.moves.nextWaiting)
                }
            }
        }
        ToolbarItemGroup(placement: .primaryAction) {
            if let session = heading.session, splitAt(session, heading.pane) {
                Toggle(
                    isOn: Binding(get: { heading.layout }, set: { actions.moves.showLayout($0) })
                ) {
                    Label("Panes of the window", systemImage: "rectangle.split.2x1")
                }
                .toggleStyle(.button)
                .accessibilityIdentifier("pane.layout")
            }
            NotesButton(count: heading.notes, onTap: actions.notes)
            // The terminal's: nothing to choose while the conversation shows.
            if state.talk == nil {
                Toggle(
                    isOn: Binding(
                        get: { state.phoneSize },
                        set: { on in
                            // The place in the text means something else at the other size: start over.
                            zoom.reset()
                            actions.phoneSize(on)
                        })
                ) {
                    Label("Phone size", systemImage: "iphone")
                }
                .toggleStyle(.button)
                .accessibilityIdentifier("pane.phoneSize")
            }
            PaneMenu(heading: heading, onAnswers: actions.moves.answers, onSplit: actions.moves.split) { asked = $0 }
        }
    }
}

/// The pane's menu: a keeper's answers, a shell beside or below it or in a new window, and closing
/// the pane or its window, which `onAsk` asks about first. Only once its
/// session is known, and not while a change is on its way.
private struct PaneMenu: View {
    let heading: PaneHeading
    let onAnswers: () -> Void
    let onSplit: (PaneSplit) -> Void
    let onAsk: (CloseTarget) -> Void

    var body: some View {
        if let window = heading.session?.panes.first(where: { $0.id == heading.pane })?.window {
            Menu {
                if heading.session?.keeper == true {
                    Button("Answers", systemImage: "text.bubble", action: onAnswers)
                    Divider()
                }
                Button("New pane beside", systemImage: "rectangle.split.2x1") { onSplit(.beside) }
                Button("New pane below", systemImage: "rectangle.split.1x2") { onSplit(.below) }
                Button("New window", systemImage: "macwindow.badge.plus") { onSplit(.window) }
                Divider()
                Button("Close pane…", systemImage: "xmark", role: .destructive) {
                    onAsk(.pane(pane: heading.pane))
                }
                Button("Close window…", systemImage: "xmark", role: .destructive) {
                    onAsk(.window(window: window))
                }
            } label: {
                Label("Windows and panes", systemImage: "ellipsis.circle")
            }
            .disabled(heading.changing)
            .accessibilityIdentifier("pane.more")
        }
    }
}

/// The notepad's button: its notes waiting for the agent as a small number on it.
private struct NotesButton: View {
    let count: Int
    let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            Image(systemName: "note.text")
                .overlay(alignment: .topTrailing) {
                    if count > 0 {
                        Text(String(count))
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(Honey.onAccent.color)
                            .frame(minWidth: 16, minHeight: 16)
                            .background(Capsule().fill(Honey.danger.color))
                            .offset(x: 8, y: -8)
                    }
                }
        }
        .accessibilityLabel(
            count == 1 ? Text("Notepad, 1 note waiting") : Text("Notepad, \(String(count)) notes waiting")
        )
        .accessibilityIdentifier("pane.notes")
    }
}

/// How many other sessions wait for the person, red as a blocked agent, in the
/// bar's title: a tap goes to the next one, `next`.
private struct WaitingCount: View {
    let count: Int
    let next: String
    let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            HStack(spacing: 0) {
                Text(String(count)).font(.subheadline.bold())
                Image(systemName: "chevron.right").font(.system(size: 12, weight: .bold))
            }
            .padding(.leading, 8)
            .padding(.trailing, 4)
            .padding(.vertical, 1)
            .background(Capsule().fill(Honey.danger.color))
            .foregroundStyle(Honey.onAccent.color)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(
            count == 1
                ? Text("\(String(count)) other session waits for you: go to \(next)")
                : Text("\(String(count)) other sessions wait for you: go to \(next)")
        )
        .accessibilityIdentifier("pane.waiting")
    }
}

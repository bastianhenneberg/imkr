import ImkrCore
import SwiftUI

/// Where the session list leads: a window, a keeper's questions, the form
/// for a new session, the settings (Android: navigation/ImkrNavDisplay.kt).
enum ListRoute: Hashable, Sendable {
    case window(WindowRoute)
    /// A keeper's board, its question `open` open to answer (from a notification).
    case questions(host: String?, session: String, open: UInt32? = nil)
    /// What a keeper answered the person.
    case answers(host: String?, session: String)
    case newSession
    /// The machine lists this phone as `device`.
    case settings(device: String)
}

/// The sessions on the paired machine and on those it reaches, as imkr's
/// sidebar lists them (Android: sessions/SessionsScreen.kt).
struct SessionsView: View {
    let app: AppModel
    let paired: Paired
    @State private var model: SessionsModel
    @State private var path: [ListRoute] = []
    @AppStorage(AnswersButton.key) private var answersButton = true

    init(app: AppModel, paired: Paired) {
        self.app = app
        self.paired = paired
        _model = State(initialValue: SessionsModel(core: app.core, paired: paired))
    }

    var body: some View {
        NavigationStack(path: $path) {
            SessionsContent(
                state: model.state, problem: model.problem, folds: model.folds, filter: model.filter,
                launches: app.launches.background, update: model.update, markProblem: model.markProblem,
                closeProblem: model.closeProblem, answersButton: answersButton, actions: actions
            )
            .navigationDestination(for: ListRoute.self) { route in
                destination(route)
            }
        }
        .task { await model.watch() }
        .onChange(of: model.notPaired) { _, gone in
            if gone { Task { await app.forget(reason: .revoked) } }
        }
        // A tapped notification: its pane or question in place of whatever was open, back leads to the list.
        .onChange(of: app.tapped, initial: true) { _, open in
            guard let open else { return }
            app.didOpen()
            switch open {
            case .pane(let at):
                path = [.window(WindowRoute(at))]
            case .questions(let host, let session, let question):
                path = [.questions(host: host, session: session, open: question)]
            }
        }
    }

    private var actions: SessionsActions {
        let model = model
        return SessionsActions(
            fold: { model.fold($0, open: $1) },
            open: { path.append(.window($0)) },
            filter: { model.show($0) },
            later: { session, on in Task { await model.later(session, on: on) } },
            close: { session in Task { await model.close(session) } },
            questions: { path.append(.questions(host: $0.host, session: $0.name)) },
            answers: { path.append(.answers(host: $0.host, session: $0.name)) },
            openLaunch: { launch in
                app.launches.drop(launch.id)
                if let route = launch.route { path.append(.window(route)) }
            },
            dropLaunch: { app.launches.drop($0.id) },
            newSession: { path.append(.newSession) },
            // Renamed on the machine, the phone is listed under its new name: the one the settings name.
            settings: { path.append(.settings(device: model.state?.device ?? paired.name)) },
            refresh: { await model.refresh() })
    }

    @ViewBuilder
    private func destination(_ route: ListRoute) -> some View {
        switch route {
        case .window(let window):
            WindowView(app: app, route: window, seen: model.state) { at in
                path.append(.answers(host: at.host, session: at.session))
            }
        case .answers(let host, let session):
            AnswersView(app: app, paired: paired, host: host, session: session)
        case .questions(let host, let session, let open):
            QuestionsView(app: app, paired: paired, host: host, session: session, open: open)
        case .newSession:
            NewSessionScreen(app: app, paired: paired, seen: model.state) { started in
                // The started session's pane takes the form's place, back leads to the list; nothing
                // started yet: on in the background, from the list.
                if case .newSession = path.last { path.removeLast() }
                if let started { path.append(.window(started)) }
            }
        case .settings(let device):
            SettingsView(
                facts: SettingsFacts(machine: paired.machine, device: device, version: Bundle.main.appVersion),
                notices: app.notices
            ) {
                Task { await app.forget() }
            }
        }
    }
}

/// The form for a new session with its model, which lives as long as the form.
private struct NewSessionScreen: View {
    @State private var model: NewSessionModel
    let seen: MachineState?
    /// Done here: with the started session's pane, or without waiting for it.
    let onDone: (WindowRoute?) -> Void

    init(app: AppModel, paired: Paired, seen: MachineState?, onDone: @escaping (WindowRoute?) -> Void) {
        _model = State(initialValue: NewSessionModel(core: app.core, paired: paired, launches: app.launches))
        self.seen = seen
        self.onDone = onDone
    }

    var body: some View {
        NewSessionView(model: model) { onDone(nil) }
            .task { await model.load(seen: seen) }
            .onChange(of: model.started) { _, started in
                guard let started else { return }
                let program = model.starts == .agent ? String(localized: "Agent") : String(localized: "Shell")
                onDone(WindowRoute(started: started, program: program))
            }
            // By the button, the bar's back or a swipe: what was started goes on.
            .onDisappear { model.leave() }
    }
}

/// What the session list asks for (Android: sessions/SessionsActions.kt).
struct SessionsActions {
    /// Opens or shuts a group of the list, by its `Folds` key.
    var fold: (String, Bool) -> Void = { _, _ in }
    var open: (WindowRoute) -> Void = { _ in }
    /// Shows the sessions a filter leaves.
    var filter: (ListFilter) -> Void = { _ in }
    /// Marks a session "later at the computer" (on), or takes the mark off.
    var later: (Session, Bool) -> Void = { _, _ in }
    /// Closes a session, ending every program in it; the person was asked first.
    var close: (Session) -> Void = { _ in }
    /// Opens a keeper's question board.
    var questions: (Session) -> Void = { _ in }
    /// Opens what a keeper answered the person.
    var answers: (Session) -> Void = { _ in }
    /// Opens the session a launch started.
    var openLaunch: (Launch) -> Void = { _ in }
    /// Takes a launch off the list.
    var dropLaunch: (Launch) -> Void = { _ in }
    var newSession: () -> Void = {}
    var settings: () -> Void = {}
    /// Pull to refresh.
    var refresh: () async -> Void = {}
}

/// What the session list shows, from plain values, under its bar: over it
/// the filter that leaves only those that wait for the person, and one
/// machine's.
struct SessionsContent: View {
    let state: MachineState?
    let problem: String?
    let folds: [String: Bool]
    var filter = ListFilter()
    /// The sessions started in the background.
    var launches: [Launch] = []
    var update: Release?
    var markProblem: String?
    var closeProblem: String?
    /// Keepers have the button for their answers behind their name.
    var answersButton = true
    var actions = SessionsActions()
    /// The session the person is asked about before it is closed.
    @State private var closing: Session?
    @Environment(\.openURL) private var openURL

    var body: some View {
        VStack(spacing: 0) {
            if let state {
                FilterChips(state: state, filter: filter, onChange: actions.filter)
            }
            // Over the list, not in it: seen wherever the list is scrolled to.
            ForEach(launches) { launch in
                LaunchRow(
                    launch: launch, onOpen: { actions.openLaunch(launch) }, onDrop: { actions.dropLaunch(launch) })
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    lines
                    if let state {
                        tree(state)
                    } else if problem == nil {
                        ProgressView()
                            .tint(Honey.accent.color)
                            .frame(maxWidth: .infinity)
                            .padding(.top, 40)
                    }
                }
            }
            .refreshable { await actions.refresh() }
            .accessibilityIdentifier("sessions.list")
        }
        .background(Honey.background.color)
        .navigationTitle(state?.machine ?? String(localized: "Sessions"))
        // The machine's name at the bar's left, in a low bar, as Android's.
        .toolbarTitleDisplayMode(.inlineLarge)
        .imkrBar()
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button("New session", systemImage: "plus", action: actions.newSession)
                    .accessibilityIdentifier("sessions.new")
                Button("Settings", systemImage: "gearshape", action: actions.settings)
                    .accessibilityIdentifier("sessions.settings")
            }
        }
        .alert(
            closing.map { String(localized: "Close session \($0.name)?") } ?? "",
            isPresented: Binding(get: { closing != nil }, set: { if !$0 { closing = nil } }),
            presenting: closing
        ) { session in
            Button("Close session", role: .destructive) { actions.close(session) }
                .accessibilityIdentifier("close.confirm")
            Button("Cancel", role: .cancel) {}
        } message: { session in
            Text(closeSaid(session))
        }
    }

    /// Why the list may not be current, what did not work, and a newer imkr's release.
    @ViewBuilder
    private var lines: some View {
        if let problem {
            problemLine(state == nil ? problem : String(localized: "Not up to date: \(problem)"), "sessions.problem")
        }
        if let markProblem {
            problemLine(String(localized: "Not marked: \(markProblem)"), "sessions.markProblem")
        }
        if let closeProblem {
            problemLine(String(localized: "Not closed: \(closeProblem)"), "sessions.closeProblem")
        }
        if let update, let page = update.page {
            Button("The machine runs imkr \(update.description): get the app for it") { openURL(page) }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .accessibilityIdentifier("sessions.update")
        }
    }

    private func problemLine(_ text: String, _ id: String) -> some View {
        Text(text)
            .foregroundStyle(Honey.danger.color)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .accessibilityIdentifier(id)
    }

    @ViewBuilder
    private func tree(_ state: MachineState) -> some View {
        let rows = rows(of: state)
        if filter.needsMe && rows.isEmpty {
            NothingWaits(onShowAll: showAll)
        }
        SessionTreeView(rows: rows, answersButton: answersButton, actions: actions, onAskClose: askClose)
    }

    /// The rows the filter and the folds leave: with "Needs me" only the windows where something waits.
    private func rows(of state: MachineState) -> [Row] {
        let machines = filtered(state, filter).machines
        if filter.needsMe {
            return treeRows(machines, folds: folds, windows: waitingWindows)
        }
        return treeRows(machines, folds: folds)
    }

    /// Every session again, on the machine chosen.
    private func showAll() {
        var all = filter
        all.needsMe = false
        actions.filter(all)
    }

    private func askClose(_ session: Session) {
        closing = session
    }
}

/// The list's filters, in one row that scrolls sideways: "Needs me", which
/// shows only the sessions that wait for the person, with how many there are
/// in red as a blocked agent; and with more than one machine, All and each
/// machine by name, one chosen. Each works on its own and both together.
private struct FilterChips: View {
    let state: MachineState
    let filter: ListFilter
    let onChange: (ListFilter) -> Void

    var body: some View {
        let chosen = chosenMachine(state, filter)
        let count = waitingIn(onMachine(state, filter)).count
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                Chip(text: String(localized: "Needs me"), selected: filter.needsMe) {
                    if count > 0 {
                        Text(String(count))
                            .font(.caption2.bold())
                            .foregroundStyle(Honey.onAccent.color)
                            .padding(.horizontal, 5)
                            .frame(minWidth: 16, minHeight: 16)
                            .background(Capsule().fill(Honey.danger.color))
                    }
                } onTap: {
                    var next = filter
                    next.needsMe.toggle()
                    onChange(next)
                }
                .accessibilityLabel(Text(needsMeSaid(count)))
                .accessibilityIdentifier("sessions.needsMe")
                if state.machines.count > 1 {
                    Divider().frame(height: 20)
                    Chip(text: String(localized: "All"), selected: chosen == nil) {
                        var next = filter
                        next.machine = nil
                        onChange(next)
                    }
                    .accessibilityIdentifier("sessions.allMachines")
                    ForEach(state.machines, id: \.key) { machine in
                        Chip(text: machine.name, selected: chosen == machine.name) {
                            var next = filter
                            next.machine = machine.name
                            onChange(next)
                        }
                        .accessibilityIdentifier("sessions.machine.\(machine.name)")
                    }
                }
            }
            .padding(.horizontal, 12)
        }
    }
}

/// "Needs me" with nothing that waits: said so, and a way back to every session.
private struct NothingWaits: View {
    let onShowAll: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Text(Glyphs.look(.idle).glyph).font(.largeTitle).foregroundStyle(Honey.success.color)
            Text("Nothing waits for you")
                .font(.title3)
                .foregroundStyle(Honey.text.color)
                .padding(.top, 8)
                .accessibilityIdentifier("sessions.nothingWaits")
            Text("No agent is blocked and no keeper asks. A session that needs you shows here.")
                .foregroundStyle(Honey.muted.color)
                .multilineTextAlignment(.center)
                .padding(.top, 4)
            Button("Show all sessions", action: onShowAll)
                .padding(.top, 8)
                .accessibilityIdentifier("sessions.showAll")
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 32)
    }
}

extension View {
    /// A bar in imkr's background, as the Android app's.
    func imkrBar() -> some View {
        toolbarBackground(Honey.background.color, for: .navigationBar)
            .toolbarBackground(.visible, for: .navigationBar)
            .toolbarColorScheme(.dark, for: .navigationBar)
    }
}

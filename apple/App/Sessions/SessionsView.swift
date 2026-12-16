import ImkrCore
import SwiftUI

/// The sessions on the paired machine and on those it reaches, as imkr's
/// sidebar lists them (Android: sessions/SessionsScreen.kt). A session, window
/// or pane opens its window view.
struct SessionsView: View {
    let app: AppModel
    @State private var model: SessionsModel
    @State private var path: [WindowRoute] = []

    init(app: AppModel, paired: Paired) {
        self.app = app
        _model = State(initialValue: SessionsModel(core: app.core, paired: paired))
    }

    var body: some View {
        NavigationStack(path: $path) {
            SessionsContent(
                state: model.state, problem: model.problem, notPaired: model.notPaired, folds: model.folds,
                onFold: model.fold, onOpen: { path.append($0) }, onForget: { Task { await app.forget() } }
            )
            .navigationDestination(for: WindowRoute.self) { route in
                WindowView(app: app, route: route)
            }
        }
        .task { await model.watch() }
    }
}

/// What the session list shows, from plain values, under its bar.
struct SessionsContent: View {
    let state: MachineState?
    let problem: String?
    let notPaired: Bool
    let folds: [String: Bool]
    let onFold: (String, Bool) -> Void
    let onOpen: (WindowRoute) -> Void
    let onForget: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let problem {
                    Text(problem)
                        .foregroundStyle(Honey.danger.color)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                        .accessibilityIdentifier("sessions.problem")
                    if notPaired {
                        Button("Pair again", action: onForget)
                            .buttonStyle(FilledButton())
                            .padding(.horizontal, 16)
                    }
                }
                if let state {
                    SessionTreeView(state: state, folds: folds, onFold: onFold, onOpen: onOpen)
                } else if problem == nil {
                    ProgressView()
                        .tint(Honey.accent.color)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 40)
                }
            }
        }
        .accessibilityIdentifier("sessions.list")
        .background(Honey.background.color)
        .navigationTitle(state?.machine ?? String(localized: "Sessions"))
        // The machine's name at the bar's left, in a low bar, as Android's.
        .toolbarTitleDisplayMode(.inlineLarge)
        .imkrBar()
        .toolbar {
            ToolbarItem(placement: .secondaryAction) {
                Button("Forget this pairing", systemImage: "xmark.circle", role: .destructive, action: onForget)
                    .accessibilityIdentifier("sessions.forget")
            }
        }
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

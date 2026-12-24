import ImkrCore
import SwiftUI

/// The pairing screen until the device is paired, then the sessions; and
/// a cover over both while the app is not in front, so that the app
/// switcher's snapshot shows no pane and no pairing code.
struct RootView: View {
    let model: AppModel
    @Environment(\.scenePhase) private var scenePhase
    @State private var grace = BackgroundGrace()

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Honey.background.color)
            // imkr's colours, dark like the terminal they come from (Android: ui/Theme.kt).
            .preferredColorScheme(.dark)
            .tint(Honey.accent.color)
            .overlay {
                if scenePhase != .active {
                    PrivacyCover()
                }
            }
            // Notifications listen while the app runs: in front, and in the seconds after it left.
            .task(id: listening) {
                if let paired = listening?.paired {
                    await model.notices.listen(paired)
                }
            }
            // Asked for as the app goes inactive, on its way out: in the background it is late.
            .onChange(of: scenePhase, initial: true) { _, phase in
                if phase == .active {
                    grace.end()
                } else if model.notices.choice.on || model.launches.running {
                    grace.begin()
                }
            }
    }

    /// What the live connection for notifications listens with, nil while it does not.
    private var listening: Listening? {
        guard case .paired(let paired) = model.phase, model.notices.choice.on,
            scenePhase != .background || grace.running
        else { return nil }
        return Listening(paired: paired, choice: model.notices.choice)
    }

    @ViewBuilder
    private var content: some View {
        switch model.phase {
        case .loading:
            ProgressView()
                .task { await model.load() }
        case .unpaired:
            PairScreen(app: model)
        case .paired(let paired):
            SessionsView(app: model, paired: paired)
        case .failed(let words):
            ContentUnavailableView {
                Label("The pairing cannot be read", systemImage: "lock.trianglebadge.exclamationmark")
            } description: {
                Text(words)
            } actions: {
                Button("Pair again") {
                    Task { await model.forget() }
                }
            }
        }
    }
}

/// The live connection's reasons to start again: another pairing, or other kinds.
private struct Listening: Hashable {
    let paired: Paired
    let choice: NoticeChoice
}

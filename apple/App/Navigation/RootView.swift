import ImkrCore
import SwiftUI

/// The pairing screen until the device is paired, then the sessions; and
/// a cover over both while the app is not in front, so that the app
/// switcher's snapshot shows no pane and no pairing code.
struct RootView: View {
    let model: AppModel
    @Environment(\.scenePhase) private var scenePhase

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

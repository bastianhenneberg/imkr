import SwiftUI

extension View {
    /// Covers this while the app is not in front, so that the app switcher's
    /// snapshot shows nothing of it. A sheet lies above its screen's cover:
    /// each needs its own.
    func privacyCover() -> some View {
        modifier(CoveredWhileAway())
    }
}

private struct CoveredWhileAway: ViewModifier {
    @Environment(\.scenePhase) private var scenePhase

    func body(content: Content) -> some View {
        content.overlay {
            if scenePhase != .active {
                PrivacyCover()
            }
        }
    }
}

/// What the app switcher shows of the app: its name, nothing of a pane.
struct PrivacyCover: View {
    var body: some View {
        ZStack {
            Rectangle().fill(.background)
            Label("imkr", systemImage: "terminal")
                .font(.largeTitle)
                .foregroundStyle(.secondary)
        }
        .ignoresSafeArea()
        .accessibilityHidden(true)
    }
}

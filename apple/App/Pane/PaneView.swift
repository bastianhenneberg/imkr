import ImkrCore
import SwiftUI

/// A pane's screen, live, at this device's size, with the key bar and the
/// input line under it.
struct PaneView: View {
    @State private var model: PaneModel
    @State private var fit: PaneFit?
    @State private var zoom = PaneZoom()

    init(core: any Core, paired: Paired, address: PaneAddress) {
        _model = State(initialValue: PaneModel(core: core, paired: paired, address: address))
    }

    var body: some View {
        PaneScreenView(
            screen: model.screen, problem: model.problem, draft: $model.draft, sending: model.sending, zoom: $zoom,
            onFit: { fit = $0 },
            onKey: { key in Task { await model.type(key) } },
            onSend: { Task { await model.send() } }
        )
        .task(id: fit) {
            guard let fit else { return }
            await model.watch(fit: fit)
        }
        .onDisappear {
            Task { await model.release() }
        }
    }
}

/// What the pane screen shows, from plain values: the text (a spinner until
/// it comes), the machine's or the connection's words, the key bar and the
/// input line, in imkr's colours (Android: pane/PaneScreen.kt).
struct PaneScreenView: View {
    let screen: PaneScreen?
    let problem: String?
    @Binding var draft: String
    let sending: Bool
    @Binding var zoom: PaneZoom
    let onFit: (PaneFit) -> Void
    let onKey: (PaneKey) -> Void
    let onSend: () -> Void
    @ScaledMetric(relativeTo: .body) private var fontSize = PaneFont.readable

    var body: some View {
        VStack(spacing: 0) {
            Group {
                if let screen {
                    PaneCanvas(screen: screen, zoom: $zoom, fontSize: fontSize, onFit: onFit)
                } else {
                    // Measured all the same: the pane is watched at this size.
                    Color.clear
                        .onGeometryChange(for: CGSize.self, of: \.size) { size in
                            onFit(PaneSize.fit(area: size, cell: PaneFont.cell(fontSize)))
                        }
                        .overlay { ProgressView().tint(Honey.accent.color) }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .clipped()
            VStack(alignment: .leading, spacing: 8) {
                if let problem {
                    Text(problem)
                        .font(.footnote)
                        .foregroundStyle(Honey.danger.color)
                        .accessibilityIdentifier("pane.problem")
                }
                InputBar(draft: $draft, sending: sending, onKey: onKey, onSend: onSend)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
        .background(Honey.background.color)
    }
}

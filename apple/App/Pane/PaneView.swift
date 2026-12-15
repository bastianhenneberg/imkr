import ImkrCore
import SwiftUI
import UIKit

/// A pane's screen, live, at this device's size, with the input line and
/// key bar under it.
struct PaneView: View {
    @State private var model: PaneModel
    @State private var fit: PaneFit?
    @ScaledMetric(relativeTo: .body) private var fontSize = 13.0

    init(core: any Core, paired: Paired, address: PaneAddress) {
        _model = State(initialValue: PaneModel(core: core, paired: paired, address: address))
    }

    var body: some View {
        GeometryReader { geometry in
            ScrollView([.vertical, .horizontal]) {
                screen
            }
            .defaultScrollAnchor(.bottomLeading)
            .onChange(of: geometry.size, initial: true) { _, size in
                fit = PaneSize.fit(area: size, cell: cell)
            }
        }
        .background(.black)
        .overlay(alignment: .top) {
            if let problem = model.problem {
                Text(problem)
                    .font(.footnote)
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(.red.opacity(0.85), in: .rect(cornerRadius: 8))
                    .foregroundStyle(.white)
                    .padding(8)
                    .accessibilityIdentifier("pane.problem")
            }
        }
        .safeAreaInset(edge: .bottom) {
            InputBar(model: model)
        }
        .task(id: fit) {
            guard let fit else { return }
            await model.watch(fit: fit)
        }
        .onDisappear {
            Task { await model.release() }
        }
    }

    @ViewBuilder
    private var screen: some View {
        if let screen = model.screen {
            Text(PaneText.attributed(screen, fontSize: fontSize))
                .font(.system(size: fontSize, design: .monospaced))
                .foregroundStyle(.white)
                .fixedSize()
                .padding(4)
                .textSelection(.enabled)
                .accessibilityIdentifier("pane.text")
        } else {
            ProgressView()
                .tint(.white)
                .padding()
        }
    }

    /// The size of one character of the terminal font, as the text draws it.
    private var cell: CGSize {
        let font = UIFont.monospacedSystemFont(ofSize: fontSize, weight: .regular)
        let width = ("M" as NSString).size(withAttributes: [.font: font]).width
        return CGSize(width: width, height: font.lineHeight)
    }
}

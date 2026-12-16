import ImkrCore
import SwiftUI
import UIKit

/// The pane's text as a terminal draws it: Adwaita Mono in imkr's colours,
/// every char in its column ([PaneLayout]), the cursor a block of honey; at
/// the zoom and place `zoom` says. A drag moves it, a pinch zooms, a double tap
/// goes to the whole width and back (Android: pane/PaneText.kt).
struct PaneCanvas: View {
    let screen: PaneScreen
    @Binding var zoom: PaneZoom
    /// The size the screen fits, in cells: what the pane is watched at.
    /// The readable size, in points: Dynamic Type's, from the screen.
    let fontSize: Double
    let onFit: (PaneFit) -> Void

    @State private var pinched: CGFloat = 1
    @State private var dragged: CGSize = .zero
    @State private var viewport: CGSize = .zero

    var body: some View {
        let layout = PaneLayout(screen)
        let cell = PaneFont.cell(fontSize)
        let content = CGSize(
            width: CGFloat(layout.columns) * cell.width, height: CGFloat(layout.lines.count) * cell.height)
        let shown = zoom
        let fontSize = fontSize
        Canvas { context, size in
            Self.draw(layout, zoom: shown, cell: cell, fontSize: fontSize, content: content, in: &context, size: size)
        }
        .onGeometryChange(for: CGSize.self, of: \.size) { size in
            viewport = size
            onFit(PaneSize.fit(area: size, cell: cell))
        }
        .contentShape(Rectangle())
        .gesture(
            SimultaneousGesture(
                MagnifyGesture()
                    .onChanged { value in
                        let by = value.magnification / pinched
                        pinched = value.magnification
                        zoom.transform(
                            centroid: value.startLocation, pan: .zero, zoomBy: by, content: content, viewport: viewport)
                    }
                    .onEnded { _ in pinched = 1 },
                DragGesture()
                    .onChanged { value in
                        let pan = CGSize(
                            width: value.translation.width - dragged.width,
                            height: value.translation.height - dragged.height)
                        dragged = value.translation
                        zoom.transform(centroid: .zero, pan: pan, zoomBy: 1, content: content, viewport: viewport)
                    }
                    .onEnded { _ in dragged = .zero }
            )
        )
        .onTapGesture(count: 2) {
            withAnimation(.easeOut(duration: 0.2)) { zoom.toggle(content: content, viewport: viewport) }
        }
        .onChange(of: layout.lines.count) { old, new in
            zoom.follow(added: new - old, line: cell.height, content: content, viewport: viewport)
        }
        .onChange(of: layout.block) { _, block in
            guard let block else { return }
            let left = CGFloat(block.column) * cell.width
            zoom.reveal(left: left, right: left + cell.width, content: content, viewport: viewport)
        }
        .accessibilityElement()
        .accessibilityLabel(screen.text)
        .accessibilityAddTraits(.isStaticText)
        .accessibilityIdentifier("pane.text")
    }

    private nonisolated static func draw(
        _ layout: PaneLayout, zoom: PaneZoom, cell: CGSize, fontSize: Double, content: CGSize,
        in context: inout GraphicsContext, size: CGSize
    ) {
        let top = zoom.textTop(height: content.height, viewport: size.height)
        context.translateBy(x: -zoom.x, y: top)
        context.scaleBy(x: zoom.zoom, y: zoom.zoom)
        // Only the lines on screen.
        let first = max(0, Int((-top / zoom.zoom) / cell.height))
        let last = min(layout.lines.count, Int(((size.height - top) / zoom.zoom) / cell.height) + 1)
        guard first < last else { return }
        for number in first..<last {
            let y = CGFloat(number) * cell.height
            for piece in layout.lines[number] {
                let x = CGFloat(piece.column) * cell.width
                let width = CGFloat(piece.columns) * cell.width
                if let background = piece.look.background {
                    context.fill(
                        Path(CGRect(x: x, y: y, width: width, height: cell.height)),
                        with: .color(Color(argb: background)))
                }
                let color = piece.look.color.map(Color.init(argb:)) ?? Honey.text.color
                draw(
                    piece.text, look: piece.look, color: color, at: CGPoint(x: x, y: y), width: width, cell: cell,
                    fontSize: fontSize, in: &context)
            }
        }
        if let block = layout.block, (first..<last).contains(block.line) {
            let rect = CGRect(
                x: CGFloat(block.column) * cell.width, y: CGFloat(block.line) * cell.height, width: cell.width,
                height: cell.height)
            context.fill(Path(rect), with: .color(Honey.accent.color))
            if let text = block.text {
                draw(
                    text, look: .plain, color: Honey.background.color, at: rect.origin, width: cell.width, cell: cell,
                    fontSize: fontSize, in: &context)
            }
        }
    }

    /// `text` from `point`, one line: a run of ASCII from its left edge, any other char centred in its columns.
    private nonisolated static func draw(
        _ text: String, look: PaneLayout.PieceLook, color: Color, at point: CGPoint, width: CGFloat, cell: CGSize,
        fontSize: Double, in context: inout GraphicsContext
    ) {
        var shown = Text(text).font(PaneFont.font(fontSize, bold: look.bold, symbols: isSymbol(text)))
            .foregroundStyle(color)
        if look.italic { shown = shown.italic() }
        if look.underline { shown = shown.underline() }
        let resolved = context.resolve(shown)
        let middle = CGPoint(x: point.x + width / 2, y: point.y + cell.height / 2)
        if text.count == 1 && !text.allSatisfy(\.isASCII) {
            // As Android's PaneColumns: a glyph wider than its columns drawn smaller, centred.
            let natural = resolved.measure(in: CGSize(width: CGFloat.infinity, height: .infinity)).width
            let scale = PaneFont.fit(natural, into: width)
            var inner = context
            inner.translateBy(x: middle.x, y: middle.y)
            inner.scaleBy(x: scale, y: scale)
            inner.draw(resolved, at: .zero, anchor: .center)
        } else {
            context.draw(resolved, at: CGPoint(x: point.x, y: middle.y), anchor: .leading)
        }
    }

    private nonisolated static func isSymbol(_ text: String) -> Bool {
        text.unicodeScalars.first.map(Fonts.privateUse) ?? false
    }
}

/// The pane's font: Adwaita Mono as the Android app bundles it, its cells
/// 600 of its 1000 units wide, its lines 1.2 font sizes high.
enum PaneFont {
    /// How much smaller a glyph `natural` wide is drawn in `width`: not at all if it fits.
    static func fit(_ natural: CGFloat, into width: CGFloat) -> CGFloat {
        natural > width && natural > 0 ? width / natural : 1
    }

    /// The size the text is laid out and read at, in points: readable on a phone (Android: 12 sp).
    static let readable = 12.0
    static let lineHeight = 1.2

    static func cell(_ size: Double) -> CGSize {
        let font =
            UIFont(name: Fonts.terminal, size: size) ?? UIFont.monospacedSystemFont(ofSize: size, weight: .regular)
        let width = ("M" as NSString).size(withAttributes: [.font: font]).width
        return CGSize(width: width, height: size * lineHeight)
    }

    static func font(_ size: Double, bold: Bool = false, symbols: Bool = false) -> Font {
        if symbols {
            return .custom(Fonts.symbols, fixedSize: size)
        }
        return .custom(bold ? Fonts.terminalBold : Fonts.terminal, fixedSize: size)
    }
}

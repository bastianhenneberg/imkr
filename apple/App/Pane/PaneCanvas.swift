import ImkrCore
import SwiftUI
import UIKit

/// The pane's text as a terminal draws it: Adwaita Mono in imkr's colours,
/// every char in its column (`PaneLayout`), the cursor a block of honey; at
/// the zoom and place `zoom` says. A drag moves it, a pinch zooms, a double tap
/// goes to the whole width and back (Android: pane/PaneText.kt).
///
/// From the pane's screen's top line on, the text fills the rows the phone
/// shows (`PaneShown.onScreen`), as a terminal does. A drag past the text's top
/// or bottom turns `onWheel` (notches, positive up), one notch per line: a full
/// screen agent scrolls its own transcript, which the text does not hold. New
/// text does not move the lines being read; at the bottom line the view
/// follows it. A long press marks the word there, a path or a link whole, with
/// handles and iOS's edit menu (Copy, Select All); while marked, the text it is
/// marked in stays. A tap on a link offers its address, Open and Copy.
struct PaneCanvas: View {
    let shown: PaneShown
    @Binding var zoom: PaneZoom
    /// The readable size, in points: Dynamic Type's, from the screen.
    let fontSize: Double
    /// The size the screen fits, in cells: what the pane is watched at.
    let onFit: (PaneFit) -> Void
    var onWheel: (Int) -> Void = { _ in }

    @State private var viewport: CGSize = .zero
    @State private var rows = 0
    @State private var marking: Marking?
    @State private var dragging = false
    @State private var grip: CGPoint?
    @State private var notches = Notches()
    @State private var tapped: TappedLink?
    @State private var linkProblem: String?
    @Environment(\.openURL) private var openURL

    /// The text marked (`marked`) and the text it is marked in (`shown`), held while it is.
    struct Marking: Equatable {
        let shown: PaneShown
        var marked: Marked
    }

    /// A link tapped: where it leads, and where its text is on the screen, the menu's place.
    struct TappedLink: Equatable {
        let url: String
        let at: CGRect
    }

    /// The lines looked for again when new text comes: enough to be sure, few to be quick.
    private static let readWindow = 5

    var body: some View {
        let drawn = marking?.shown ?? shown
        let text = drawn.onScreen(rows: rows)
        let layout = PaneLayout(text: text, spans: drawn.spans, cursor: drawn.cursor, cells: drawn.cells)
        let cell = PaneFont.cell(fontSize)
        let content = CGSize(
            width: CGFloat(layout.columns) * cell.width, height: CGFloat(layout.lines.count) * cell.height)
        let places = PanePlaces(layout: layout, cell: cell, zoom: zoom, viewport: viewport, margin: PaneSize.margin)
        let marks = marking.map { places.marks($0.marked) } ?? []
        let shownZoom = zoom
        let fontSize = fontSize
        ZStack(alignment: .topLeading) {
            Canvas { context, size in
                Self.draw(
                    layout, zoom: shownZoom, cell: cell, fontSize: fontSize, content: content, marks: marks,
                    in: &context, size: size)
            }
            // A line half above the top (the text stands on the bottom) is not drawn over the bar.
            .clipped()
            .accessibilityElement()
            .accessibilityLabel(drawn.text)
            .accessibilityAddTraits(.isStaticText)
            .accessibilityIdentifier("pane.text")
            PaneTouch(
                menu: menu(places),
                onPan: { pan in
                    let past = zoom.transform(
                        centroid: .zero, pan: pan, zoomBy: 1, content: content, viewport: viewport)
                    // Marked, the text stands still: the program's own scrolling would not show.
                    let turned = notches.take(past, step: cell.height * zoom.zoom)
                    if turned != 0 && marking == nil { onWheel(turned) }
                },
                onPinch: { by, at in
                    zoom.transform(
                        centroid: places.inBox(at), pan: .zero, zoomBy: by, content: content, viewport: viewport)
                },
                onDoubleTap: {
                    withAnimation(.easeOut(duration: 0.2)) { zoom.toggle(content: content, viewport: viewport) }
                },
                onTap: { point in
                    // Marked, a tap ends it; else one on a link offers it.
                    if marking != nil {
                        marking = nil
                    } else if let link = places.link(at: point, in: drawn.links) {
                        tapped = TappedLink(url: link.url, at: link.at)
                    }
                },
                onLongPress: { point in
                    let width = Int(PaneSize.fit(area: viewport, cell: cell).cols)
                    let marked = Marked.wordAt(
                        text, places.offset(at: point), width: width, columns: layout.columns(from:to:))
                    marking = Marking(shown: marking?.shown ?? shown, marked: marked)
                },
                onCopy: {
                    if let marking { UIPasteboard.general.string = copied(marking.shown.text, marking.marked) }
                    marking = nil
                },
                onSelectAll: {
                    if let held = marking { marking?.marked = Marked.all(held.shown.text) }
                }
            )
            if let marking {
                handles(marking, places: places, lineHeight: cell.height)
            }
            if let tapped {
                linkMenu(tapped)
            }
            if let linkProblem {
                Text(linkProblem)
                    .font(.footnote)
                    .padding(8)
                    .background(RoundedRectangle(cornerRadius: 8).fill(Honey.surface.color))
                    .foregroundStyle(Honey.danger.color)
                    .padding(12)
                    .task {
                        try? await Task.sleep(for: .seconds(4))
                        self.linkProblem = nil
                    }
            }
        }
        .coordinateSpace(.named("pane"))
        .onGeometryChange(for: CGSize.self, of: \.size) { size in
            // The text's box, between the margins: what fits, zooms and moves is counted in it.
            viewport = PaneSize.textBox(size)
            let fit = PaneSize.fit(pane: size, cell: cell)
            rows = Int(fit.rows)
            onFit(fit)
        }
        .onChange(of: text) { old, new in
            // The lines being read stay where they are.
            let fromBottom = Int(zoom.up / max(cell.height * zoom.zoom, 1))
            let before = old.split(separator: "\n", omittingEmptySubsequences: false)
            let after = new.split(separator: "\n", omittingEmptySubsequences: false)
            if let added = linesAdded(before, after, fromBottom: fromBottom, window: Self.readWindow) {
                zoom.follow(added: added, line: cell.height, content: content, viewport: viewport)
            }
        }
        .onChange(of: layout.block) { _, block in
            guard let block else { return }
            let left = CGFloat(block.column) * cell.width
            zoom.reveal(left: left, right: left + cell.width, content: content, viewport: viewport)
        }
    }

    /// The edit menu over the marking, while there is one and no handle is dragged.
    private func menu(_ places: PanePlaces) -> MarkMenu? {
        guard let marking, !dragging else { return nil }
        let marked = marking.marked
        let all = Marked.all(marking.shown.text)
        return MarkMenu(
            place: places.menuPlace(marked), canCopy: !marked.empty,
            canSelectAll: !(marked.start <= 0 && marked.end >= all.end))
    }

    /// The handles of the marking's ends: dragged, they move their end.
    private func handles(_ marking: Marking, places: PanePlaces, lineHeight: CGFloat) -> some View {
        ForEach(MarkEnd.allCases, id: \.self) { end in
            let point = places.onScreen(offset: end.of(marking.marked))
            let before = (end == .anchor) == (marking.marked.anchor <= marking.marked.focus)
            MarkHandle(before: before)
                .position(
                    x: before ? point.x - MarkHandle.touch / 2 : point.x + MarkHandle.touch / 2,
                    y: point.y + MarkHandle.touch / 2
                )
                .gesture(
                    DragGesture(minimumDistance: 1, coordinateSpace: .named("pane"))
                        .onChanged { drag in
                            dragging = true
                            // From the finger to the end it drags, as when it took the handle.
                            let held =
                                grip ?? CGPoint(x: drag.startLocation.x - point.x, y: drag.startLocation.y - point.y)
                            grip = held
                            let lifted = CGPoint(
                                x: drag.location.x - held.x,
                                y: drag.location.y - held.y - lineHeight * zoom.zoom / 2)
                            guard let now = self.marking else { return }
                            self.marking?.marked = end.moved(now.marked, to: places.offset(at: lifted))
                        }
                        .onEnded { _ in
                            dragging = false
                            grip = nil
                        }
                )
                .accessibilityIdentifier(before ? "pane.mark.start" : "pane.mark.end")
        }
    }

    /// What a tap on a link offers, at the link: its address, as it may lead
    /// elsewhere than the text shown says, then Open (in the app the phone
    /// opens web pages or mail with) and Copy.
    private func linkMenu(_ link: TappedLink) -> some View {
        Color.clear
            .frame(width: max(link.at.width, 1), height: max(link.at.height, 1))
            // Anchored to the link's own box: placed after `position`, the box would be the whole pane.
            .popover(
                isPresented: Binding(get: { tapped != nil }, set: { if !$0 { tapped = nil } }),
                attachmentAnchor: .rect(.bounds)
            ) {
                LinkMenu(
                    url: link.url,
                    onOpen: {
                        tapped = nil
                        guard let url = URL(string: link.url) else { return }
                        openURL(url) { opened in
                            if !opened { linkProblem = String(localized: "No app on this phone opens this link") }
                        }
                    },
                    onCopy: {
                        tapped = nil
                        UIPasteboard.general.string = link.url
                    }
                )
                .presentationCompactAdaptation(.popover)
            }
            .position(x: link.at.midX, y: link.at.midY)
            .allowsHitTesting(false)
    }

    private nonisolated static func draw(
        _ layout: PaneLayout, zoom: PaneZoom, cell: CGSize, fontSize: Double, content: CGSize, marks: [CGRect],
        in context: inout GraphicsContext, size: CGSize
    ) {
        // Only between the margins: the text does not run to the screen's edges.
        let margin = PaneSize.margin
        context.clip(to: Path(CGRect(x: margin, y: 0, width: max(size.width - 2 * margin, 0), height: size.height)))
        let top = zoom.textTop(height: content.height, viewport: size.height)
        context.translateBy(x: margin - zoom.x, y: top)
        context.scaleBy(x: zoom.zoom, y: zoom.zoom)
        // Behind marked text: the honey of the cursor, the text still readable through it.
        for mark in marks {
            context.fill(Path(mark), with: .color(Honey.accent.opacity(0.4).color))
        }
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

/// The handle of one end of marked text, a honey drop whose corner points at
/// the end: left of it for the end that comes `before`, right of it for the other.
struct MarkHandle: View {
    let before: Bool

    /// The room around the drop a finger takes it by, and the drop.
    static let touch: CGFloat = 44
    static let drop: CGFloat = 22

    var body: some View {
        Canvas { context, size in
            let radius = Self.drop / 2
            let x = before ? size.width - Self.drop : 0
            context.fill(
                Path(CGRect(x: before ? size.width - radius : 0, y: 0, width: radius, height: radius)),
                with: .color(Honey.accent.color))
            context.fill(
                Path(ellipseIn: CGRect(x: x, y: 0, width: Self.drop, height: Self.drop)),
                with: .color(Honey.accent.color))
        }
        .frame(width: Self.touch, height: Self.touch)
        .contentShape(Rectangle())
    }
}

/// The menu of a link: its address, a few lines at most, then Open and Copy.
struct LinkMenu: View {
    let url: String
    let onOpen: () -> Void
    let onCopy: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(url)
                .font(.footnote)
                .foregroundStyle(Honey.text.color)
                .lineLimit(6)
                .truncationMode(.tail)
                .frame(maxWidth: 280, alignment: .leading)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .accessibilityIdentifier("link.url")
            Divider()
            Button(action: onOpen) {
                Text("Open").frame(maxWidth: .infinity, alignment: .leading).padding(16).contentShape(Rectangle())
            }
            .accessibilityIdentifier("link.open")
            Button(action: onCopy) {
                Text("Copy").frame(maxWidth: .infinity, alignment: .leading).padding(16).contentShape(Rectangle())
            }
            .accessibilityIdentifier("link.copy")
        }
        .buttonStyle(.plain)
        .foregroundStyle(Honey.text.color)
        .frame(width: 300)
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

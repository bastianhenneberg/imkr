import CoreGraphics
import ImkrCore

/// Where things of a pane's text are on the screen, and what is under a
/// finger: the text laid out (`layout`) in cells of `cell` points, shown as
/// `zoom` says in a box of `viewport` that begins `margin` points in from the
/// screen's left edge (Android: offsetAt, onScreenAt, linkAt in
/// pane/PaneText.kt and PaneLinks.kt, the margin taken off by its gestures).
/// Points on screen are the screen's, margins included.
struct PanePlaces {
    let layout: PaneLayout
    let cell: CGSize
    let zoom: PaneZoom
    let viewport: CGSize
    let margin: CGFloat

    /// The text's height at the readable size.
    var height: CGFloat { CGFloat(layout.lines.count) * cell.height }

    private var top: CGFloat { zoom.textTop(height: height, viewport: viewport.height) }

    /// `point` on screen in the text's box: left of the margin, not on screen.
    func inBox(_ point: CGPoint) -> CGPoint {
        CGPoint(x: point.x - margin, y: point.y)
    }

    /// `point` on screen in the text at the readable size, from its top left corner.
    func inText(_ point: CGPoint) -> CGPoint {
        let point = inBox(point)
        return CGPoint(x: (point.x + zoom.x) / zoom.zoom, y: (point.y - top) / zoom.zoom)
    }

    /// `point` of the text at the readable size on screen.
    func onScreen(_ point: CGPoint) -> CGPoint {
        CGPoint(x: point.x * zoom.zoom - zoom.x + margin, y: point.y * zoom.zoom + top)
    }

    /// The offset in the text under `point` on screen: the place between two chars nearest to it.
    func offset(at point: CGPoint) -> Int {
        let at = inText(point)
        let line = Int((at.y / cell.height).rounded(.down))
        if line >= layout.lines.count, let last = layout.stops.last?.last {
            return last.offset
        }
        return layout.offset(line: line, column: Double(at.x / cell.width))
    }

    /// Where `offset` is on screen: at its line's bottom.
    func onScreen(offset: Int) -> CGPoint {
        let line = layout.line(of: offset)
        let column = layout.column(of: offset)
        return onScreen(CGPoint(x: CGFloat(column) * cell.width, y: CGFloat(line + 1) * cell.height))
    }

    /// What `marked` covers, line by line, in the text at the readable size:
    /// from its start to the end of its first line, whole lines, to its end.
    func marks(_ marked: Marked) -> [CGRect] {
        let first = layout.line(of: marked.start)
        let last = layout.line(of: marked.end)
        guard first <= last else { return [] }
        return (first...last).compactMap { line in
            let left = line == first ? layout.column(of: marked.start) : 0
            let right = line == last ? layout.column(of: marked.end) : layout.width(of: line)
            guard right > left else { return nil }
            return CGRect(
                x: CGFloat(left) * cell.width, y: CGFloat(line) * cell.height,
                width: CGFloat(right - left) * cell.width, height: cell.height)
        }
    }

    /// Where the menu of `marked` points, on screen: around its lines, the
    /// whole width once it takes more than one, within the screen.
    func menuPlace(_ marked: Marked) -> CGRect {
        let start = onScreen(offset: marked.start)
        let end = onScreen(offset: marked.end)
        let oneLine = start.y == end.y
        let rect = CGRect(
            x: oneLine ? start.x : margin, y: start.y - cell.height * zoom.zoom,
            width: oneLine ? max(end.x - start.x, 1) : viewport.width,
            height: end.y - start.y + cell.height * zoom.zoom)
        return rect.intersection(CGRect(origin: CGPoint(x: margin, y: 0), size: viewport))
    }

    /// The link of `links` whose text is under `point` on screen, and where
    /// that text is on screen; nil beside every link, also on the blanks
    /// after a line's text. A link the program wrapped over lines is one per
    /// line: each leads to the whole URL.
    func link(at point: CGPoint, in links: [PaneLink]) -> (url: String, at: CGRect)? {
        let at = inText(point)
        for link in links {
            let start = Int(link.start)
            let end = Int(link.end)
            guard start < end else { continue }
            let line = layout.line(of: start)
            let box = CGRect(
                x: CGFloat(layout.column(of: start)) * cell.width, y: CGFloat(line) * cell.height,
                width: CGFloat(layout.columns(from: start, to: end)) * cell.width, height: cell.height)
            if box.contains(at) {
                let size = CGSize(width: box.width * zoom.zoom, height: box.height * zoom.zoom)
                return (link.url, CGRect(origin: onScreen(box.origin), size: size))
            }
        }
        return nil
    }
}

import CoreGraphics

/// How a pane's text is shown: `zoom` times the readable size it is laid out
/// at, moved `x` from its left edge and `up` from its bottom line, in points on
/// screen. The bottom line stays in view as lines come in. Below zoom 1 only as
/// far as the whole width: the overview (Android: pane/PaneView.kt, the same
/// maths and the same tests).
struct PaneZoom: Equatable, Sendable {
    static let maxZoom: CGFloat = 8
    /// Revealed, the cursor keeps this many cells to the screen's edge...
    private static let revealMarginCells: CGFloat = 4
    /// ...but never more than this part of the screen.
    private static let revealMarginPart: CGFloat = 4

    private(set) var zoom: CGFloat = 1
    private(set) var x: CGFloat = 0
    private(set) var up: CGFloat = 0

    /// A pinch by `zoomBy` around `centroid` and a drag by `pan`, over text of
    /// `content` points at the readable size in a `viewport`: the point under
    /// the fingers stays under them, and the text does not leave the screen.
    /// Returns how far a drag went past the text's top (positive) or bottom
    /// (negative); none while pinching.
    @discardableResult
    mutating func transform(
        centroid: CGPoint, pan: CGSize, zoomBy: CGFloat, content: CGSize, viewport: CGSize
    ) -> CGFloat {
        let now = zoom
        let next = min(max(now * zoomBy, Self.overview(content, viewport)), Self.maxZoom)
        // The text's point under the fingers, at the readable size.
        let atX = (x + centroid.x) / now
        let fromTop = (content.height * now - up - (viewport.height - centroid.y)) / now
        zoom = next
        x = clamp(atX * next - centroid.x - pan.width, 0, max(0, content.width * next - viewport.width))
        let wanted = content.height * next - fromTop * next - (viewport.height - centroid.y) + pan.height
        up = clamp(wanted, 0, maxUp(content, viewport))
        return zoomBy == 1 ? wanted - up : 0
    }

    /// New text came while reading above the bottom line: `added` lines further
    /// down, each `line` points high at the readable size. The lines being read
    /// stay where they are; at the bottom line the view follows it.
    mutating func follow(added: Int, line: CGFloat, content: CGSize, viewport: CGSize) {
        guard up > 0, added != 0 else { return }
        up = clamp(up + CGFloat(added) * line * zoom, 0, maxUp(content, viewport))
    }

    /// The cursor is `left` to `right` points from the text's left edge at the
    /// readable size: moved sideways just enough to show it, at the bottom line only.
    mutating func reveal(left: CGFloat, right: CGFloat, content: CGSize, viewport: CGSize) {
        guard up <= 0, viewport.width > 0 else { return }
        let margin = min(viewport.width / Self.revealMarginPart, (right - left) * zoom * Self.revealMarginCells)
        let shown: CGFloat
        if left * zoom < x {
            shown = left * zoom - margin
        } else if right * zoom > x + viewport.width {
            shown = right * zoom + margin - viewport.width
        } else {
            return
        }
        x = clamp(shown, 0, max(0, max(content.width, right) * zoom - viewport.width + margin))
    }

    /// Back to the bottom line, at the same zoom and place sideways.
    mutating func toEnd() {
        up = 0
    }

    /// A double tap: to the overview, the whole width on screen; from there back
    /// to the readable size. Either way at the left edge and the bottom line.
    mutating func toggle(content: CGSize, viewport: CGSize) {
        let overview = Self.overview(content, viewport)
        zoom = zoom > overview ? overview : 1
        x = 0
        up = 0
    }

    /// Back to the readable size, the left edge and the bottom line.
    mutating func reset() {
        self = PaneZoom()
    }

    /// Where the top of text `height` points high at the readable size is on a
    /// screen `viewport` high: text that fits starts at the top, taller text
    /// ends at the bottom (Android `textTop`).
    func textTop(height: CGFloat, viewport: CGFloat) -> CGFloat {
        let shown = height * zoom
        return shown <= viewport ? 0 : viewport - shown + up
    }

    private func maxUp(_ content: CGSize, _ viewport: CGSize) -> CGFloat {
        max(0, content.height * zoom - viewport.height)
    }

    /// The zoom at which text of `content` fits the viewport's width; never above 1.
    static func overview(_ content: CGSize, _ viewport: CGSize) -> CGFloat {
        min(viewport.width / max(content.width, 1), 1)
    }

    private func clamp(_ value: CGFloat, _ low: CGFloat, _ high: CGFloat) -> CGFloat {
        min(max(value, low), high)
    }
}

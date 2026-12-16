import CoreGraphics
import Testing

@testable import Imkr

/// Zooming and moving a pane's text, with the values of the Android app's
/// PaneViewTest (android/app/src/test/.../pane/PaneViewTest.kt).
struct PaneZoomTests {
    /// Text 1000 wide and 3000 high at the readable size, on a screen 1000 × 1500.
    let content = CGSize(width: 1000, height: 3000)
    /// A pane three screens wide at the readable size: the computer's width.
    let wide = CGSize(width: 3000, height: 3000)
    let viewport = CGSize(width: 1000, height: 1500)

    private func reveal(_ zoom: inout PaneZoom, at: CGFloat) {
        zoom.reveal(left: at, right: at + 20, content: wide, viewport: viewport)
    }

    @Test func atTheBottomLineTheViewMovesSidewaysJustEnoughToShowTheCursor() {
        var zoom = PaneZoom()
        reveal(&zoom, at: 500)
        #expect(zoom.x == 0)
        reveal(&zoom, at: 2000)
        #expect(zoom.x == CGFloat(2000 + 20 + 80 - 1000))
        reveal(&zoom, at: 100)
        #expect(zoom.x == 20)
        reveal(&zoom, at: 0)
        #expect(zoom.x == 0)
        reveal(&zoom, at: 3100)
        #expect(zoom.x == CGFloat(3100 + 20 + 80 - 1000))
    }

    @Test func readingFurtherUpTheViewStaysWhereItIs() {
        var zoom = PaneZoom()
        zoom.transform(
            centroid: .zero, pan: CGSize(width: 0, height: 300), zoomBy: 1, content: wide, viewport: viewport)
        #expect(zoom.up == 300)
        reveal(&zoom, at: 2000)
        #expect(zoom.x == 0)
    }

    @Test func zoomedTheCursorIsShownWhereItIsDrawn() {
        var zoom = PaneZoom()
        zoom.transform(centroid: CGPoint(x: 0, y: 1500), pan: .zero, zoomBy: 2, content: wide, viewport: viewport)
        #expect([zoom.zoom, zoom.x, zoom.up] == [2, 0, 0])
        reveal(&zoom, at: 600)
        #expect(zoom.x == CGFloat(1240 + 160 - 1000))
    }

    @Test func aPinchKeepsThePointUnderTheFingers() {
        var zoom = PaneZoom()
        zoom.transform(centroid: CGPoint(x: 500, y: 750), pan: .zero, zoomBy: 2, content: content, viewport: viewport)
        #expect(zoom.zoom == 2)
        #expect(zoom.x == 500)
        #expect(zoom.up == 750)
    }

    @Test func theTextDoesNotLeaveTheScreen() {
        var zoom = PaneZoom()
        zoom.transform(
            centroid: .zero, pan: CGSize(width: 5000, height: -5000), zoomBy: 1, content: content, viewport: viewport)
        #expect(zoom.x == 0)
        #expect(zoom.up == 0)
        zoom.transform(centroid: .zero, pan: .zero, zoomBy: 100, content: content, viewport: viewport)
        #expect(zoom.zoom == PaneZoom.maxZoom)
        zoom.transform(
            centroid: .zero, pan: CGSize(width: -1e6, height: 1e6), zoomBy: 1, content: content, viewport: viewport)
        #expect(zoom.x == 1000 * PaneZoom.maxZoom - 1000)
        #expect(zoom.up == 3000 * PaneZoom.maxZoom - 1500)
        zoom.transform(centroid: .zero, pan: .zero, zoomBy: 0.01, content: content, viewport: viewport)
        #expect(zoom.zoom == 1)
    }

    @Test func aPaneWiderThanTheScreenIsReadAtItsSizeMovedSideways() {
        var zoom = PaneZoom()
        zoom.transform(
            centroid: .zero, pan: CGSize(width: -500, height: 0), zoomBy: 1, content: wide, viewport: viewport)
        #expect([zoom.zoom, zoom.x] == [1, 500])
        zoom.transform(
            centroid: .zero, pan: CGSize(width: -1e6, height: 0), zoomBy: 1, content: wide, viewport: viewport)
        #expect(zoom.x == 2000)
    }

    @Test func aPinchZoomsOutNoFurtherThanTheWholeWidth() {
        var zoom = PaneZoom()
        zoom.transform(centroid: .zero, pan: .zero, zoomBy: 0.01, content: wide, viewport: viewport)
        #expect(zoom.zoom == CGFloat(1) / 3)
    }

    @Test func aDoubleTapSwitchesBetweenTheOverviewAndReadable() {
        var zoom = PaneZoom()
        zoom.transform(
            centroid: CGPoint(x: 100, y: 100), pan: CGSize(width: -50, height: 30), zoomBy: 1, content: wide,
            viewport: viewport)
        zoom.toggle(content: wide, viewport: viewport)
        #expect([zoom.zoom, zoom.x, zoom.up] == [1.0 / 3.0, 0, 0])
        zoom.toggle(content: wide, viewport: viewport)
        #expect([zoom.zoom, zoom.x, zoom.up] == [1, 0, 0])
        zoom.transform(centroid: CGPoint(x: 100, y: 100), pan: .zero, zoomBy: 2, content: wide, viewport: viewport)
        zoom.toggle(content: wide, viewport: viewport)
        #expect(zoom.zoom == CGFloat(1) / 3)
    }

    @Test func aPaneThatFitsGoesBackToTheReadableSize() {
        var zoom = PaneZoom()
        zoom.toggle(content: content, viewport: viewport)
        #expect(zoom.zoom == 1)
        zoom.transform(
            centroid: CGPoint(x: 100, y: 100), pan: CGSize(width: -50, height: 30), zoomBy: 3, content: content,
            viewport: viewport)
        zoom.toggle(content: content, viewport: viewport)
        #expect([zoom.zoom, zoom.x, zoom.up] == [1, 0, 0])
    }

    @Test func aDragPastTheTopOrTheBottomIsSaidTheTextStaysInside() {
        var zoom = PaneZoom()
        let down = CGSize(width: 0, height: 1000)
        #expect(zoom.transform(centroid: .zero, pan: down, zoomBy: 1, content: content, viewport: viewport) == 0)
        #expect(zoom.transform(centroid: .zero, pan: down, zoomBy: 1, content: content, viewport: viewport) == 500)
        #expect(zoom.up == 1500)
        let back = CGSize(width: 0, height: -1800)
        #expect(zoom.transform(centroid: .zero, pan: back, zoomBy: 1, content: content, viewport: viewport) == -300)
        #expect(zoom.up == 0)
        let screen = CGSize(width: 1000, height: 900)
        let little = CGSize(width: 0, height: 40)
        #expect(zoom.transform(centroid: .zero, pan: little, zoomBy: 1, content: screen, viewport: viewport) == 40)
        let pinch = CGSize(width: 0, height: 400)
        #expect(zoom.transform(centroid: .zero, pan: pinch, zoomBy: 1.5, content: screen, viewport: viewport) == 0)
    }

    @Test func newLinesKeepThePlaceBeingReadAtTheBottomLineTheViewFollows() {
        var zoom = PaneZoom()
        zoom.follow(added: 3, line: 20, content: content, viewport: viewport)
        #expect(zoom.up == 0)
        zoom.transform(
            centroid: .zero, pan: CGSize(width: 0, height: 200), zoomBy: 1, content: content, viewport: viewport)
        zoom.follow(added: 3, line: 20, content: content, viewport: viewport)
        #expect(zoom.up == 260)
        zoom.follow(added: 1000, line: 20, content: content, viewport: viewport)
        #expect(zoom.up == 1500)
        zoom.toEnd()
        #expect([zoom.zoom, zoom.x, zoom.up] == [1, 0, 0])
    }

    /// Android `textTop`: text that fits starts at the top, taller text ends at the bottom.
    @Test func textThatFitsStartsAtTheTopTallerTextEndsAtTheBottom() {
        let zoom = PaneZoom()
        #expect(zoom.textTop(height: 900, viewport: 1500) == 0)
        #expect(zoom.textTop(height: 3000, viewport: 1500) == -1500)
    }
}

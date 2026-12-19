import CoreGraphics
import ImkrCore
import Testing

@testable import Imkr

struct PaneSizeTests {
    @Test func countsWholeCellsThatFit() {
        let fit = PaneSize.fit(area: CGSize(width: 393, height: 600), cell: CGSize(width: 7.8, height: 15.5))
        #expect(fit == PaneFit(cols: 50, rows: 38))
    }

    @Test func aPanesColumnsAreCountedBetweenItsMargins() {
        // 393 points less 8 left and right: 377 of 7.8 are 48 columns, the whole width's 50.
        let fit = PaneSize.fit(pane: CGSize(width: 393, height: 600), cell: CGSize(width: 7.8, height: 15.5))
        #expect(fit == PaneFit(cols: 48, rows: 38))
        #expect(PaneSize.textBox(CGSize(width: 393, height: 600)) == CGSize(width: 377, height: 600))
    }

    @Test func theMarginIsTheOneBothAppsKeep() {
        #expect(LookFixture.shared.margins["pane"] == Double(PaneSize.margin))
    }

    @Test func neverBelowWhatTheMachineTakesNorAboveTheMost() {
        #expect(
            PaneSize.fit(area: CGSize(width: 50, height: 20), cell: CGSize(width: 8, height: 16))
                == PaneFit(cols: 20, rows: 5))
        #expect(
            PaneSize.fit(area: CGSize(width: 9000, height: 9000), cell: CGSize(width: 1, height: 1))
                == PaneFit(cols: 500, rows: 500))
        #expect(PaneSize.fit(area: CGSize(width: 300, height: 300), cell: .zero) == PaneFit(cols: 20, rows: 5))
    }
}

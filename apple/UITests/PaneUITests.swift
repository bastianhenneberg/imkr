import XCTest

/// The pane view's functions against the test world (apple/testworld.py):
/// `wins` has two windows, the first split in two panes (`ONE`, `TWO`,
/// `THREE`); `links` shows a plain address, an OSC 8 link and a long link
/// broken over full lines; `sizes` says its size twice a second.
@MainActor
final class PaneUITests: XCTestCase {
    /// A cell of the pane's text at the readable size (12 pt Adwaita Mono, Dynamic Type's default):
    /// 600 of its 1000 units wide, 1.2 font sizes high.
    private let cell = CGSize(width: 7.2, height: 14.4)
    /// Left and right of the pane's text, in points (PaneSize.margin): its columns begin after it.
    private let margin: CGFloat = 8

    override func setUp() {
        continueAfterFailure = false
    }

    /// Opens `session`'s pane from the list and waits until its text says `showing`.
    private func open(_ app: XCUIApplication, _ session: String, showing: String) -> XCUIElement {
        let row = app.buttons["session.open.\(session)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "\(session) in the list")
        row.tap()
        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "the pane's screen")
        XCTAssertTrue(waitFor(screen, showing), "\(showing) on the screen: \(screen.label)")
        return screen
    }

    private func waitFor(_ screen: XCUIElement, _ text: String, timeout: TimeInterval = 15) -> Bool {
        let end = Date.now.addingTimeInterval(timeout)
        while !screen.label.contains(text), Date.now < end {
            usleep(200_000)
        }
        return screen.label.contains(text)
    }

    /// The point of the screen's text at `column` of the line that holds `part`.
    private func point(
        _ screen: XCUIElement, line part: String, below: Int = 0, column: Int
    ) throws -> XCUICoordinate {
        let lines = screen.label.components(separatedBy: "\n")
        let row = try XCTUnwrap(lines.firstIndex { $0.contains(part) }, "\(part) in \(screen.label)") + below
        return screen.coordinate(withNormalizedOffset: .zero).withOffset(
            CGVector(dx: margin + (CGFloat(column) + 0.5) * cell.width, dy: (CGFloat(row) + 0.5) * cell.height))
    }

    /// What the pasteboard holds, pasted into the pane's input as a person does: the app reads it, not the test.
    private func pasted(_ app: XCUIApplication) -> String {
        let input = app.descendants(matching: .any)["pane.input"].firstMatch
        input.focusAndType("")
        let paste = app.menuItems["Paste"].firstMatch
        for _ in 0..<3 where !paste.exists {
            input.tap()
            _ = paste.waitForExistence(timeout: 2)
        }
        XCTAssertTrue(paste.exists, "the field's Paste")
        paste.tap()
        usleep(500_000)
        return input.value as? String ?? ""
    }

    /// The window tabs go to the other window; the layout, its arrows and its count to the window's other pane.
    func testTheTabsAndTheLayoutGoToAnotherWindowAndPane() throws {
        let app = try pairedApp()
        let screen = open(app, "wins", showing: "ONE")
        XCTAssertFalse(app.descendants(matching: .any)["pane.map"].exists, "the layout folded away to begin with")
        app.buttons["pane.layout"].tap()
        let of = app.staticTexts["pane.of"]
        XCTAssertTrue(of.waitForExistence(timeout: 5), "the layout")
        XCTAssertEqual(of.label, "1 of 2")
        shoot(self, "live_pane_windows")
        app.buttons["pane.next"].tap()
        XCTAssertTrue(waitFor(screen, "TWO"), "the window's next pane: \(screen.label)")
        XCTAssertEqual(of.label, "2 of 2")
        app.buttons["pane.window.2"].tap()
        XCTAssertTrue(waitFor(screen, "THREE"), "window 2's pane: \(screen.label)")
        XCTAssertFalse(of.exists, "a window of one pane has no layout")
        shoot(self, "live_pane_window_2")
        app.buttons["pane.window.1"].tap()
        XCTAssertTrue(waitFor(screen, "ONE"), "back in window 1, its first pane: \(screen.label)")
        // Pictures of the menu, its question and typing straight in, beside Android's; nothing is closed.
        app.buttons["pane.more"].tap()
        let close = app.buttons["Close window…"].firstMatch
        XCTAssertTrue(close.waitForExistence(timeout: 5), "the menu")
        shoot(self, "live_pane_menu")
        close.tap()
        let cancel = app.buttons["Cancel"].firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 5), "the question")
        shoot(self, "live_pane_close")
        cancel.tap()
        XCTAssertTrue(waitUntilGone(cancel), "asked, not closed")
        app.buttons["pane.directSwitch"].tap()
        let direct = app.descendants(matching: .any)["pane.direct"]
        XCTAssertTrue(direct.waitForExistence(timeout: 5))
        XCTAssertLessThan(direct.frame.height, 60, "one line, as the text field")
        shoot(self, "live_pane_direct")
        app.buttons["pane.directSwitch"].tap()
    }

    /// With "Phone size" the pane has the phone's columns; off, its own; on again, the phone's.
    func testThePhoneSizeSwitchGivesThePaneThePhonesSizeOrItsOwn() throws {
        let app = try pairedApp()
        let screen = open(app, "sizes", showing: "SIZE")
        let phoneSize = app.buttons["pane.phoneSize"]
        XCTAssertTrue(phoneSize.exists)
        // Counted between the margins: the whole width would be two more.
        let fits = Int(((screen.frame.width - 2 * margin) / cell.width).rounded(.down))
        XCTAssertTrue(columns(screen) { $0 == fits }, "as many columns as fit the phone, \(fits): \(screen.label)")
        shoot(self, "live_pane_phone_size_on")
        phoneSize.tap()
        XCTAssertTrue(columns(screen) { $0 != fits }, "its own size, not the phone's: \(screen.label)")
        shoot(self, "live_pane_phone_size_off")
        phoneSize.tap()
        XCTAssertTrue(columns(screen) { $0 == fits }, "the phone's size again: \(screen.label)")
    }

    /// Waits until the pane says a number of columns that is `wanted`.
    private func columns(_ screen: XCUIElement, _ wanted: (Int) -> Bool) -> Bool {
        let end = Date.now.addingTimeInterval(15)
        while Date.now < end {
            let words = screen.label.components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }
            // The last: the lines before it went into the history when the screen was cleared.
            if let at = words.lastIndex(of: "SIZE"), at + 2 < words.count, let cols = Int(words[at + 2]),
                wanted(cols)
            {
                return true
            }
            usleep(200_000)
        }
        return false
    }

    /// A long press on the second line of a link broken over full lines marks it whole; Copy copies it as one.
    func testALongPressMarksAWrappedLinkWholeAndCopyCopiesIt() throws {
        let app = try pairedApp()
        let screen = open(app, "links", showing: "-end")
        let url =
            "https://github.com/peppermint-digital/imkr/blob/main/apple/App/Pane/PaneCanvas.swift"
            + "?probe=wrapped-link-0123456789abcdefghij-end"
        // The link's second line: it goes on from the first, a full one.
        try point(screen, line: "* See", below: 1, column: 6).press(forDuration: 1.2)
        XCTAssertTrue(app.descendants(matching: .any)["pane.mark.start"].waitForExistence(timeout: 5), "handles")
        XCTAssertTrue(app.descendants(matching: .any)["pane.mark.end"].exists)
        let copy = app.menuItems["Copy"].firstMatch
        XCTAssertTrue(copy.waitForExistence(timeout: 5), "the edit menu")
        XCTAssertTrue(app.menuItems["Select All"].exists, "Select All while not all is marked")
        shoot(self, "live_pane_marked")
        copy.tap()
        XCTAssertTrue(waitUntilGone(app.descendants(matching: .any)["pane.mark.start"]), "Copy ends the marking")
        XCTAssertEqual(pasted(app), url)
    }

    /// A tap on a link opens its menu with the address; Copy puts the address on the pasteboard.
    func testATapOnALinkOffersItsAddressAndCopyCopiesIt() throws {
        let app = try pairedApp()
        let screen = open(app, "links", showing: "shown text")
        let link = try point(screen, line: "shown text", column: 7)
        link.tap()
        let address = app.staticTexts["link.url"]
        XCTAssertTrue(address.waitForExistence(timeout: 5), "the link's menu")
        XCTAssertLessThan(abs(address.frame.midY - link.screenPoint.y), 150, "the menu at the link")
        XCTAssertEqual(address.label, "https://imkr.dev/osc8", "where it leads, not the text shown")
        XCTAssertTrue(app.buttons["link.open"].exists)
        shoot(self, "live_pane_link_menu")
        app.buttons["link.copy"].tap()
        XCTAssertTrue(waitUntilGone(address), "the menu closes")
        XCTAssertEqual(pasted(app), "https://imkr.dev/osc8")
        // Beside the link nothing opens.
        try point(screen, line: "osc8", column: 1).tap()
        XCTAssertFalse(app.staticTexts["link.url"].waitForExistence(timeout: 2))
    }
}

import XCTest

/// The session list's functions against the test world (apple/testworld.py):
/// `work` and `spare` run `cat`, `keep`'s board holds an open question.
@MainActor
final class ListUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    /// "Needs me" leaves only the session that waits: `keep`, whose keeper asks.
    func testNeedsMeShowsOnlyWhatWaitsAndAllAgain() throws {
        let app = try pairedApp()
        let work = app.buttons["session.open.work"]
        let keep = app.buttons["session.open.keep"]
        XCTAssertTrue(work.waitForExistence(timeout: 20), "work in the list")
        XCTAssertTrue(keep.exists, "keep in the list")
        let needsMe = app.buttons["sessions.needsMe"]
        XCTAssertEqual(needsMe.label, "Needs me: show only what waits for you, 1 session")
        shoot(self, "list-1-needs-me-off")
        needsMe.tap()
        XCTAssertTrue(waitUntilGone(work), "work does not wait: gone with Needs me")
        XCTAssertTrue(keep.exists, "keep asks: it stays")
        XCTAssertFalse(app.buttons["session.open.spare"].exists)
        shoot(self, "list-2-needs-me-on")
        needsMe.tap()
        XCTAssertTrue(work.waitForExistence(timeout: 5), "every session again")
    }

    /// The + opens the form; a shell started there opens its pane, and the list shows it.
    func testANewSessionStartsAShellAndOpensItsPane() throws {
        let app = try pairedApp()
        app.buttons["sessions.new"].tap()
        let start = app.buttons["start.start"]
        XCTAssertTrue(start.waitForExistence(timeout: 10), "the form")
        app.segmentedControls["start.starts"].buttons["Shell"].tap()
        app.textFields["start.name"].focusAndType("fresh")
        XCTAssertFalse(
            app.descendants(matching: .any)["start.message"].exists, "a shell takes no first message")
        shoot(self, "new-1-form")
        start.tap()
        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 30), "the new session's pane")
        XCTAssertTrue(app.navigationBars["Shell in fresh"].exists, app.navigationBars.firstMatch.identifier)
        shoot(self, "new-2-pane")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(app.buttons["session.open.fresh"].waitForExistence(timeout: 20), "fresh in the list")
    }

    /// A long press offers to close a session; it is closed only once asked.
    func testALongPressClosesASessionAfterAsking() throws {
        let app = try pairedApp()
        let spare = app.buttons["session.open.spare"]
        XCTAssertTrue(spare.waitForExistence(timeout: 20), "spare in the list")
        spare.press(forDuration: 1.2)
        let close = app.buttons["Close session…"]
        XCTAssertTrue(close.waitForExistence(timeout: 5), "the long press's menu")
        XCTAssertTrue(app.buttons["Later at the computer"].exists, "and marking it for later")
        shoot(self, "close-1-menu")
        close.tap()
        let alert = app.alerts["Close session spare?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 5), "asked by its name")
        XCTAssertTrue(alert.staticTexts["Every program in it ends."].exists)
        shoot(self, "close-2-asked")
        alert.buttons["Cancel"].tap()
        XCTAssertTrue(spare.exists, "cancelled: still there")
        spare.press(forDuration: 1.2)
        XCTAssertTrue(close.waitForExistence(timeout: 5))
        close.tap()
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        alert.buttons["Close session"].firstMatch.tap()
        XCTAssertTrue(waitUntilGone(spare, timeout: 20), "closed: gone from the list")
    }

    /// The settings unpair after asking: the pairing screen again.
    func testUnpairingAsksFirstThenThePairingScreen() throws {
        let app = try pairedApp()
        app.buttons["sessions.settings"].tap()
        let unpair = app.buttons["settings.unpair"]
        XCTAssertTrue(unpair.waitForExistence(timeout: 5), "the settings")
        // Each pairing of a test is another device to the machine: "iPhone", "iPhone 2" …
        let named = NSPredicate(format: "label BEGINSWITH %@", "Paired with proofbox as “iPhone")
        let paired = app.staticTexts.matching(named)
        XCTAssertTrue(paired.firstMatch.exists, "the pairing, named")
        // The app's version is imkr's, as on Android: build.sh takes it from Cargo.toml.
        let version = try XCTUnwrap(ProcessInfo.processInfo.environment["IMKR_VERSION"], "build.sh names the version")
        XCTAssertTrue(app.staticTexts["imkr app \(version)"].exists, "the app's version")
        shoot(self, "settings-1")
        app.buttons["settings.legend"].tap()
        let legendClose = app.buttons["legend.close"]
        XCTAssertTrue(legendClose.waitForExistence(timeout: 5), "the symbols")
        shoot(self, "settings-2-legend")
        legendClose.tap()
        unpair.tap()
        let alert = app.alerts["Unpair from proofbox?"]
        XCTAssertTrue(alert.waitForExistence(timeout: 5), "asked first")
        shoot(self, "settings-3-unpair")
        alert.buttons["Cancel"].tap()
        XCTAssertTrue(unpair.exists, "cancelled: still paired")
        unpair.tap()
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        alert.buttons["Unpair"].firstMatch.tap()
        XCTAssertTrue(app.textFields["pair.link"].waitForExistence(timeout: 10), "the pairing screen")
    }

    /// The settings' switch takes the answers button off the keepers' rows, and brings it back.
    func testTheAnswersButtonIsTurnedOffAndOn() throws {
        let app = try pairedApp()
        let button = app.buttons["answers.helm"]
        XCTAssertTrue(button.waitForExistence(timeout: 20), "shown to begin with")
        let name = app.buttons["session.open.helm"].frame
        XCTAssertLessThan(name.width, app.frame.width / 2, "as wide as the name, not the row")
        XCTAssertEqual(button.frame.minX, name.maxX, accuracy: 2, "right behind the name")
        for on in [false, true] {
            app.buttons["sessions.settings"].tap()
            let toggle = app.switches["settings.answers"].firstMatch
            XCTAssertTrue(toggle.waitForExistence(timeout: 5), "the switch")
            toggle.switches.firstMatch.tap()
            XCTAssertEqual(toggle.value as? String, on ? "1" : "0")
            shoot(self, "answers-button-\(on ? "on" : "off")")
            app.navigationBars.buttons.firstMatch.tap()
            XCTAssertTrue(app.buttons["session.open.helm"].waitForExistence(timeout: 5), "helm's row")
            XCTAssertEqual(button.waitForExistence(timeout: on ? 5 : 1), on)
        }
    }

    /// The ?N chip opens the keeper's board.
    func testTheQuestionChipOpensTheBoard() throws {
        let app = try pairedApp()
        let chip = app.buttons["questions.keep"]
        XCTAssertTrue(chip.waitForExistence(timeout: 20), "keep's question chip")
        chip.tap()
        let row = app.buttons["questions.F1"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "F1 on the board")
        XCTAssertTrue(row.label.contains("Ship the release today?"), row.label)
        shoot(self, "questions-1-board")
        row.tap()
        let field = app.descendants(matching: .any)["questions.field"]
        XCTAssertTrue(field.waitForExistence(timeout: 5), "the answer field")
        shoot(self, "questions-2-open")
    }

    /// A keeper's row opens what it answered; a reply goes to exactly that answer, and the keeper reads it.
    func testAKeepersAnswerIsReadWholeAndRepliedTo() throws {
        let app = try pairedApp()
        let button = app.buttons["answers.helm"]
        XCTAssertTrue(button.waitForExistence(timeout: 20), "helm's answers button")
        XCTAssertFalse(app.buttons["answers.work"].exists, "work is no keeper")
        button.tap()
        let row = app.buttons["answers.A1"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "A1 in the list")
        XCTAssertTrue(row.label.contains("How far is the map?"), row.label)
        shoot(self, "answers-1-list")
        row.tap()
        XCTAssertTrue(app.staticTexts["Half done"].waitForExistence(timeout: 5), "the heading, formatted")
        app.descendants(matching: .any)["answers.field"].firstMatch.focusAndType("take Leaflet")
        shoot(self, "answers-2-whole")
        app.buttons["answers.send"].tap()
        XCTAssertTrue(app.staticTexts["answers.sent"].waitForExistence(timeout: 10), "it reached the keeper")
        shoot(self, "answers-3-sent")
        app.buttons["answers.close"].tap()
        app.navigationBars.buttons.firstMatch.tap()
        let open = app.buttons["session.open.helm"]
        XCTAssertTrue(open.waitForExistence(timeout: 5))
        open.tap()
        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "helm's pane")
        let typed = NSPredicate(format: "label CONTAINS %@", "take Leaflet")
        XCTAssertEqual(
            XCTWaiter().wait(for: [expectation(for: typed, evaluatedWith: screen)], timeout: 20), .completed,
            screen.label)
        // The same answers from the pane's menu.
        app.buttons["pane.more"].tap()
        app.buttons["Answers"].tap()
        XCTAssertTrue(row.waitForExistence(timeout: 10), "A1 again")
    }
}

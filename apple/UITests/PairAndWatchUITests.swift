import XCTest

/// The app as a person uses it, against a real `imkr remote`: pair with the
/// link it printed, see the sessions, open a pane, type into it.
///
/// The machine comes from the environment (`TEST_RUNNER_` variables of
/// xcodebuild): apple/build.sh passes its private test world.
///   IMKR_PAIR_LINK     the link `imkr remote pair` printed
///   IMKR_OPEN_SESSION  the session whose pane is opened
///   IMKR_OPEN_PROGRAM  the program of that pane (default: its first pane)
///   IMKR_TYPE          typed into that pane, then awaited on its screen
///                      (left out: nothing is typed)
///   IMKR_DEVICE_NAME   the name to pair with (default: the app's)
///   IMKR_HOLD_SECONDS  a pause after each screenshot, for simctl's
@MainActor
final class PairAndWatchUITests: XCTestCase {
    private let env = ProcessInfo.processInfo.environment

    override func setUp() {
        continueAfterFailure = false
    }

    func testPairsSeesTheSessionsAndTypesIntoAPane() throws {
        let link = try XCTUnwrap(env["IMKR_PAIR_LINK"], "no IMKR_PAIR_LINK: run through apple/build.sh")
        let session = try XCTUnwrap(env["IMKR_OPEN_SESSION"])
        let app = XCUIApplication()
        app.launch()
        forgetAnEarlierPairing(app)

        let field = app.textFields["pair.link"]
        XCTAssertTrue(field.waitForExistence(timeout: 10), "the pairing screen")
        field.focusAndType(link)
        app.buttons["pair.read"].tap()
        let confirm = app.buttons["pair.confirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5), "the confirmation")
        if let name = env["IMKR_DEVICE_NAME"] {
            let nameField = app.textFields["pair.name"]
            nameField.clearAndType(name)
        }
        shoot("1-pair")
        confirm.tap()

        let prefix = ["pane", session, env["IMKR_OPEN_PROGRAM"]].compactMap(\.self).joined(separator: ".") + "."
        let pane = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH %@", prefix))
            .firstMatch
        XCTAssertTrue(pane.waitForExistence(timeout: 20), "\(prefix) in the list")
        shoot("2-sessions")
        pane.tap()

        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "the pane's screen")
        if let text = env["IMKR_TYPE"] {
            let input = app.textFields["pane.input"]
            input.focusAndType(text)
            app.buttons["pane.send"].tap()
            // The pane has this device's width: a long line comes wrapped.
            let end = Date.now.addingTimeInterval(20)
            while !screen.label.replacing("\n", with: "").contains(text), Date.now < end {
                usleep(200_000)
            }
            XCTAssertTrue(screen.label.replacing("\n", with: "").contains(text), screen.label)
        } else {
            sleep(2)
        }
        shoot("3-window")
    }

    func testAWrongLinkIsRefusedOnTheSpot() {
        let app = XCUIApplication()
        app.launch()
        forgetAnEarlierPairing(app)
        let field = app.textFields["pair.link"]
        XCTAssertTrue(field.waitForExistence(timeout: 10), "the pairing screen")
        field.focusAndType("https://example.com/")
        app.buttons["pair.read"].tap()
        let problem = app.staticTexts["pair.linkProblem"]
        XCTAssertTrue(problem.waitForExistence(timeout: 5), "what is wrong with the link")
        XCTAssertEqual(problem.label, "This is not an imkr pairing link.")
        XCTAssertFalse(app.buttons["pair.confirm"].exists)
    }

    /// A pairing from an earlier run is forgotten through the app's own menu.
    private func forgetAnEarlierPairing(_ app: XCUIApplication) {
        let list = app.descendants(matching: .any)["sessions.list"]
        let field = app.textFields["pair.link"]
        guard !field.waitForExistence(timeout: 3), list.exists else { return }
        var forget = app.buttons["sessions.forget"]
        if !forget.exists {
            // In the overflow menu, which keeps the label but not the identifier.
            app.navigationBars.buttons["More"].tap()
            forget = app.buttons["Forget this pairing"]
        }
        XCTAssertTrue(forget.waitForExistence(timeout: 5), "the menu's Forget this pairing")
        forget.tap()
    }

    private func shoot(_ name: String) {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
        if let hold = env["IMKR_HOLD_SECONDS"].flatMap(UInt32.init) {
            sleep(hold)
        }
    }
}

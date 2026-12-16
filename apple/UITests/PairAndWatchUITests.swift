import XCTest

/// The app as a person uses it, against a real `imkr remote`: pair with the
/// link it printed, see the sessions, open a pane, type into it.
///
/// The machine comes from the environment (`TEST_RUNNER_` variables of
/// xcodebuild): apple/build.sh passes its private test world.
///   IMKR_PAIR_LINK     the link `imkr remote pair` printed
///   IMKR_PAIR_LINKS    where a fresh link is fetched, to pair again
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
        let session = try XCTUnwrap(env["IMKR_OPEN_SESSION"])
        let app = XCUIApplication()
        app.launch()
        unpair(app)

        let field = app.textFields["pair.link"]
        XCTAssertTrue(field.waitForExistence(timeout: 10), "the pairing screen")
        field.focusAndType(try freshLink())
        app.buttons["pair.read"].tap()
        let confirm = app.buttons["pair.confirm"]
        XCTAssertTrue(confirm.waitForExistence(timeout: 5), "the confirmation")
        if let name = env["IMKR_DEVICE_NAME"] {
            let nameField = app.textFields["pair.name"]
            nameField.clearAndType(name)
        }
        shoot(self, "1-pair")
        confirm.tap()

        let prefix = ["pane", session, env["IMKR_OPEN_PROGRAM"]].compactMap(\.self).joined(separator: ".") + "."
        let pane = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH %@", prefix))
            .firstMatch
        XCTAssertTrue(pane.waitForExistence(timeout: 20), "\(prefix) in the list")
        shoot(self, "2-sessions")
        pane.tap()

        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "the pane's screen")
        if let text = env["IMKR_TYPE"] {
            let input = app.descendants(matching: .any)["pane.input"].firstMatch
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
        shoot(self, "3-window")
    }

    func testAWrongLinkIsRefusedOnTheSpot() {
        let app = XCUIApplication()
        app.launch()
        unpair(app)
        let field = app.textFields["pair.link"]
        XCTAssertTrue(field.waitForExistence(timeout: 10), "the pairing screen")
        field.focusAndType("https://example.com/")
        app.buttons["pair.read"].tap()
        let problem = app.staticTexts["pair.linkProblem"]
        XCTAssertTrue(problem.waitForExistence(timeout: 5), "what is wrong with the link")
        XCTAssertEqual(problem.label, "This is not an imkr pairing link.")
        XCTAssertFalse(app.buttons["pair.confirm"].exists)
    }
}

/// The link of the world's code in force: the one build.sh printed for the
/// first pairing, a fresh one (`IMKR_PAIR_LINKS`) after that, since a new
/// code replaces the last.
@MainActor
private var usedFirstLink = false

@MainActor
func freshLink() throws -> String {
    let env = ProcessInfo.processInfo.environment
    if !usedFirstLink, let link = env["IMKR_PAIR_LINK"] {
        usedFirstLink = true
        return link
    }
    let links = try XCTUnwrap(
        env["IMKR_PAIR_LINKS"].flatMap(URL.init(string:)), "no IMKR_PAIR_LINKS: run apple/build.sh")
    let link = try String(contentsOf: links, encoding: .utf8)
    XCTAssertTrue(link.contains("/pair?code="), link)
    return link
}

/// A pairing from an earlier test is forgotten through the settings, as a person does.
@MainActor
func unpair(_ app: XCUIApplication) {
    let field = app.textFields["pair.link"]
    let settings = app.buttons["sessions.settings"]
    let end = Date.now.addingTimeInterval(10)
    while !field.exists && !settings.exists && Date.now < end {
        usleep(200_000)
    }
    guard settings.exists else { return }
    settings.tap()
    let unpair = app.buttons["settings.unpair"]
    XCTAssertTrue(unpair.waitForExistence(timeout: 5), "the settings' Unpair")
    unpair.tap()
    let confirm = app.alerts.buttons["Unpair"].firstMatch
    XCTAssertTrue(confirm.waitForExistence(timeout: 5), "the question before unpairing")
    confirm.tap()
}

/// The app on the session list, freshly paired with the test world: a
/// pairing kept from an earlier run may be one an older world gave. The app
/// gets `environment` (the fake microphone, for one).
@MainActor
func pairedApp(environment: [String: String] = [:]) throws -> XCUIApplication {
    let app = XCUIApplication()
    app.launchEnvironment.merge(environment) { $1 }
    // "Phone size" is kept across launches, an earlier run may have left it off: each test begins with it on.
    app.launchArguments += ["-pane.phoneSize", "YES"]
    app.launch()
    unpair(app)
    let field = app.textFields["pair.link"]
    XCTAssertTrue(field.waitForExistence(timeout: 10), "the pairing screen")
    field.focusAndType(try freshLink())
    app.buttons["pair.read"].tap()
    let confirm = app.buttons["pair.confirm"]
    XCTAssertTrue(confirm.waitForExistence(timeout: 5), "the confirmation")
    confirm.tap()
    XCTAssertTrue(app.buttons["sessions.settings"].waitForExistence(timeout: 20), "the session list")
    return app
}

/// A screenshot kept with the test's results, as `name`.
@MainActor
func shoot(_ test: XCTestCase, _ name: String) {
    let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    shot.name = name
    shot.lifetime = .keepAlways
    test.add(shot)
    if let hold = ProcessInfo.processInfo.environment["IMKR_HOLD_SECONDS"].flatMap(UInt32.init) {
        sleep(hold)
    }
}

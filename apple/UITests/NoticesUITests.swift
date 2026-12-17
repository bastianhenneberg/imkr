import XCTest

/// Notifications against the test world (apple/testworld.py), while the app
/// is open: the world makes an agent wait, fail, finish or meet an account
/// dialog in a session of its own (`/notice`), or a keeper ask (`/ask`), and
/// the app's live connection turns it into a banner, which the system shows
/// (in SpringBoard, outside the app).
@MainActor
final class NoticesUITests: XCTestCase {
    private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    override func setUp() {
        continueAfterFailure = false
    }

    /// Notifications off again, from the list: a banner must not cover a later test's screen; the
    /// sessions the test made closed, so that they do not push a later test's out of sight.
    private func done(_ app: XCUIApplication, closing sessions: [String] = []) throws {
        for session in sessions {
            _ = try world("/close?session=\(session)")
        }
        let settings = app.buttons["sessions.settings"]
        let end = Date.now.addingTimeInterval(20)
        while !settings.exists, Date.now < end {
            if app.buttons["notices.close"].exists { app.buttons["notices.close"].tap() }
            let back = app.navigationBars.buttons.element(boundBy: 0)
            if back.exists { back.tap() } else { usleep(300_000) }
            usleep(500_000)
        }
        notices(app, on: false, kinds: Self.fresh)
    }

    /// The kinds as a fresh install has them, as on Android: all but "done". Each test leaves them so.
    private static let fresh = ["waiting": true, "question": true, "failed": true, "account": true, "done": false]

    /// A fresh install (apple/build.sh removes the app first) shows the kinds as Android does; the app's
    /// icon is the Android one, on the home screen.
    func testAFreshInstallShowsTheKindsAsAndroidDoes() throws {
        let app = try pairedApp()
        app.buttons["sessions.settings"].tap()
        app.buttons["settings.notices"].tap()
        XCTAssertTrue(app.switches["notices.on"].waitForExistence(timeout: 5), "the notifications' settings")
        XCTAssertEqual(app.switches["notices.on"].value as? String, "0", "off at first")
        for (kind, on) in Self.fresh {
            XCTAssertEqual(app.switches["notices.\(kind)"].value as? String, on ? "1" : "0", kind)
        }
        app.buttons["notices.close"].tap()
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["sessions.settings"].waitForExistence(timeout: 5), "the list")
        notices(app, on: true, kinds: [:])
        shoot(self, "live_notices_fresh")
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(springboard.icons["imkr"].waitForExistence(timeout: 10), "imkr on the home screen")
        sleep(1)
        shoot(self, "live_home_screen")
        app.activate()
        XCTAssertTrue(app.buttons["sessions.settings"].waitForExistence(timeout: 10), "the list again")
        try done(app)
    }

    /// Waits until a banner is on the screen, not only in the system's list, and has stopped sliding in:
    /// a picture taken before shows it blurred.
    private func settled(_ shown: XCUIElement) {
        let end = Date.now.addingTimeInterval(10)
        while !shown.isHittable, Date.now < end { usleep(100_000) }
        usleep(800_000)
    }

    /// Makes `what` happen in the test world: its answer.
    private func world(_ what: String) throws -> String {
        let links = try XCTUnwrap(ProcessInfo.processInfo.environment["IMKR_PAIR_LINKS"], "run apple/build.sh")
        let url = try XCTUnwrap(URL(string: links.replacing("/link", with: what)))
        return try String(contentsOf: url, encoding: .utf8)
    }

    /// The banner that shows `text`, in its title or under it.
    private func banner(_ text: String) -> XCUIElement {
        springboard.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }

    private func toggle(_ app: XCUIApplication, _ id: String, on: Bool) {
        let row = app.switches[id]
        XCTAssertTrue(row.waitForExistence(timeout: 5), id)
        if (row.value as? String == "1") != on {
            // The switch itself, not the row's label: a tap on the label does not turn it.
            row.switches.firstMatch.tap()
        }
    }

    /// Through the settings, as a person does: notifications `on`, the kinds as `kinds` says,
    /// the system's question allowed if it comes; back at the list.
    private func notices(_ app: XCUIApplication, on: Bool, kinds: [String: Bool]) {
        app.buttons["sessions.settings"].tap()
        let row = app.buttons["settings.notices"]
        XCTAssertTrue(row.waitForExistence(timeout: 5), "the settings' Notifications")
        row.tap()
        toggle(app, "notices.on", on: on)
        if on {
            // The simulator's language decides the button's word.
            let allow = springboard.alerts.buttons.matching(NSPredicate(format: "label IN %@", ["Allow", "Erlauben"]))
                .firstMatch
            if allow.waitForExistence(timeout: 5) { allow.tap() }
            let switched = app.switches["notices.on"]
            let end = Date.now.addingTimeInterval(5)
            while switched.value as? String != "1", Date.now < end { usleep(200_000) }
            XCTAssertEqual(switched.value as? String, "1", "notifications on")
        }
        for (kind, wanted) in kinds {
            toggle(app, "notices.\(kind)", on: wanted)
        }
        shoot(self, on ? "live_notices_on" : "live_notices_off")
        app.buttons["notices.close"].tap()
        XCTAssertTrue(row.waitForExistence(timeout: 5), "the settings again")
        XCTAssertEqual(row.label.contains(on ? "On" : "Off"), true, row.label)
        app.navigationBars.buttons.element(boundBy: 0).tap()
        XCTAssertTrue(app.buttons["sessions.settings"].waitForExistence(timeout: 5), "the list again")
    }

    /// An agent starts waiting: a banner says who and where; a tap opens its pane.
    func testAnAgentThatStartsWaitingNotifiesAndATapOpensItsPane() throws {
        let app = try pairedApp()
        notices(app, on: true, kinds: ["waiting": true])
        let session = try world("/notice?kind=blocked")
        let sessions = [session]
        let shown = banner("\(session) on proofbox, window 1")
        XCTAssertTrue(shown.waitForExistence(timeout: 20), "a banner for \(session)")
        XCTAssertTrue(shown.label.contains("claude needs you"), shown.label)
        settled(shown)
        shoot(self, "live_notice_waiting")
        XCTAssertFalse(app.staticTexts["pane.text"].exists, "no pane before the tap")
        shown.tap()
        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "the pane's screen")
        XCTAssertTrue(app.navigationBars["claude in \(session)"].waitForExistence(timeout: 5), "\(session)'s pane")
        let end = Date.now.addingTimeInterval(20)
        while !screen.label.contains("CLAUDE"), Date.now < end { usleep(200_000) }
        XCTAssertTrue(screen.label.contains("CLAUDE"), screen.label)
        shoot(self, "live_notice_waiting_opened")
        try done(app, closing: sessions)
    }

    /// A keeper asks: the banner shows the question; a tap opens it, ready to answer.
    func testAKeepersQuestionOpensReadyToAnswer() throws {
        let app = try pairedApp()
        notices(app, on: true, kinds: ["question": true])
        let sessions: [String] = []
        let text = "Deploy build \(Int.random(in: 1000...9999)) now?"
        let number = try world("/ask?text=\(text.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "")")
        let shown = banner("Keeper keep asks: \(text)")
        XCTAssertTrue(shown.waitForExistence(timeout: 20), "a banner for \(number)")
        settled(shown)
        shoot(self, "live_notice_question")
        shown.tap()
        let field = app.descendants(matching: .any)["questions.field"].firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 20), "the answer's field")
        XCTAssertTrue(app.staticTexts[text].exists, "\(number) open")
        XCTAssertTrue(app.buttons["questions.send"].exists, "ready to send")
        shoot(self, "live_notice_question_opened")
        app.swipeDown(velocity: .fast)
        try done(app, closing: sessions)
    }

    /// A kind switched off gives no banner; one switched on after it does.
    func testAKindSwitchedOffGivesNone() throws {
        let app = try pairedApp()
        notices(app, on: true, kinds: ["waiting": false, "question": true])
        let session = try world("/notice?kind=blocked")
        let sessions = [session]
        // Asked after it: once its banner shows, the waiting agent's event was taken before it. Watched all
        // along: a newer banner hides an older one.
        let text = "Switched off \(Int.random(in: 1000...9999))?"
        _ = try world("/ask?text=\(text.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? "")")
        let waiting = banner("\(session) on proofbox")
        var seen = false
        let end = Date.now.addingTimeInterval(20)
        while !banner(text).exists, Date.now < end {
            seen = seen || waiting.exists
            usleep(100_000)
        }
        XCTAssertTrue(banner(text).exists, "the question's banner")
        XCTAssertFalse(seen, "no banner for \(session)")
        settled(banner(text))
        shoot(self, "live_notice_switched_off")
        sleep(3)
        XCTAssertFalse(waiting.exists, "no banner for \(session)")
        try done(app, closing: sessions)
    }

    /// Each kind as a banner, for the pictures beside Android's: failed, done (switched on), an account.
    func testEachKindShowsItsBanner() throws {
        let app = try pairedApp()
        notices(app, on: true, kinds: ["failed": true, "done": true, "account": true])
        let kinds = [("failed", "claude stopped: API error"), ("done", "claude is done"), ("account", "claude pane")]
        var sessions: [String] = []
        for (kind, says) in kinds {
            let session = try world("/notice?kind=\(kind)")
            sessions.append(session)
            let shown = banner("\(session) on proofbox")
            // An account dialog is looked for every ten seconds.
            XCTAssertTrue(shown.waitForExistence(timeout: 30), "a banner for \(kind)")
            XCTAssertTrue(shown.label.contains(says), shown.label)
            settled(shown)
            shoot(self, "live_notice_\(kind)")
            // Gone before the next, so that each picture shows one.
            let end = Date.now.addingTimeInterval(15)
            while shown.exists, Date.now < end { usleep(300_000) }
        }
        try done(app, closing: sessions)
    }
}

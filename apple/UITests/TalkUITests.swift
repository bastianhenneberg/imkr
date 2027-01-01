import XCTest

/// The conversation beside the terminal against the test world
/// (apple/testworld.py): `talk` runs a fake Claude Code that keeps a
/// transcript of 150 prompts; each line typed to it is a turn, one with `ASK`
/// waits for a yes to a command.
@MainActor
final class TalkUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    private func open(_ app: XCUIApplication, _ session: String, showing: String) {
        let row = app.buttons["session.open.\(session)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "\(session) in the list")
        row.tap()
        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "the pane's screen")
        let end = Date.now.addingTimeInterval(15)
        while !screen.label.contains(showing), Date.now < end { usleep(200_000) }
        XCTAssertTrue(screen.label.contains(showing), "\(showing) on the screen: \(screen.label)")
    }

    private func type(_ app: XCUIApplication, _ text: String) {
        app.descendants(matching: .any)["pane.input"].firstMatch.focusAndType(text)
        app.buttons["pane.send"].tap()
    }

    /// Terminal to conversation: a turn arrives with its step, which opens whole; a
    /// question shows its command and leads to the terminal; the choice is kept for the pane.
    func testAnAgentsConversationBesideItsTerminal() throws {
        let app = try pairedApp()
        open(app, "work", showing: "READY")
        XCTAssertTrue(app.buttons["pane.window.1"].waitForExistence(timeout: 10), "the session's windows")
        XCTAssertFalse(app.buttons["pane.talk"].exists, "no agent, no conversation")
        app.navigationBars.buttons.firstMatch.tap()

        open(app, "talk", showing: "TALKER")
        let talk = app.buttons["pane.talk"]
        XCTAssertTrue(talk.waitForExistence(timeout: 10), "the switch")
        XCTAssertFalse(talk.isSelected, "the terminal to begin with")
        talk.tap()
        XCTAssertTrue(app.staticTexts["old prompt 149"].waitForExistence(timeout: 10), "the latest at the bottom")
        XCTAssertTrue(app.staticTexts["old prompt 149"].isHittable, "in sight")
        XCTAssertFalse(app.staticTexts["pane.text"].exists, "in the terminal's place")
        XCTAssertFalse(app.buttons["pane.phoneSize"].exists, "the phone size is the terminal's")

        let word = "n\(Int.random(in: 1000...9999))"
        type(app, "please build \(word)")
        let closing = app.staticTexts["CLOSING \(word)"]
        XCTAssertTrue(closing.waitForExistence(timeout: 20), "the agent's words")
        XCTAssertTrue(app.staticTexts["please build \(word)"].exists, "what it was told")
        shoot(self, "live_talk")
        let step = app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH 'talk.step.' AND label CONTAINS %@", "Build \(word)")
        ).firstMatch
        XCTAssertTrue(step.exists, "its step")
        step.tap()
        XCTAssertTrue(app.staticTexts["\u{200E}built \(word)"].waitForExistence(timeout: 10), "all of the step")
        shoot(self, "live_talk_step")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.1)).tap()
        XCTAssertTrue(waitUntilGone(app.staticTexts["\u{200E}built \(word)"]), "put away")

        type(app, "ASK about it")
        let command = app.staticTexts["talk.command"]
        XCTAssertTrue(command.waitForExistence(timeout: 20), "what it asks")
        XCTAssertEqual(command.label, "\u{200E}rm -r build")
        let answer = app.buttons["talk.answer"]
        XCTAssertTrue(answer.isHittable, "the way to the terminal in sight")
        shoot(self, "live_talk_asks")
        app.navigationBars.buttons.firstMatch.tap()
        let row = app.buttons["session.open.talk"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "the list")
        row.tap()
        XCTAssertTrue(answer.waitForExistence(timeout: 20), "the conversation again, as chosen")
        answer.tap()
        XCTAssertTrue(app.staticTexts["pane.text"].waitForExistence(timeout: 10), "the terminal")
        XCTAssertFalse(talk.isSelected)
    }

    /// Scrolled up, what was said before comes page by page and the place stays; one tap leads back to the end.
    func testScrollingUpBringsWhatWasSaidBefore() throws {
        let app = try pairedApp()
        open(app, "talk", showing: "TALKER")
        app.buttons["pane.talk"].tap()
        XCTAssertTrue(app.buttons["pane.talk"].waitForExistence(timeout: 10))
        let rows = app.scrollViews["talk.rows"]
        XCTAssertTrue(rows.waitForExistence(timeout: 10), "the conversation")
        let first = app.staticTexts["old prompt 0"]
        for _ in 0..<60 where !first.exists { rows.swipeDown(velocity: .fast) }
        XCTAssertTrue(first.exists, "the very first prompt")
        shoot(self, "live_talk_first")
        let toEnd = app.buttons["pane.toEnd"]
        XCTAssertTrue(toEnd.waitForExistence(timeout: 5), "the way back")
        toEnd.tap()
        XCTAssertTrue(waitUntilGone(first), "gone from the beginning")
        XCTAssertTrue(waitUntilGone(toEnd), "at the end")
    }
}

import XCTest

/// The notepad and dictation against the test world (apple/testworld.py):
/// `notes` runs `cat` as an idle agent, so a note handed over is typed in and
/// shows (dictation goes there too); the machine's speech-to-text service is a fake
/// that hears "Der Keeper soll die Pane rebasen." in every recording. The app
/// records from a fake microphone (`IMKR_FAKE_MICROPHONE`): the simulator has
/// none to speak into.
@MainActor
final class NotesUITests: XCTestCase {
    private let heard = "Der Keeper soll die Pane rebasen."

    override func setUp() {
        continueAfterFailure = false
    }

    private func open(_ app: XCUIApplication, _ session: String, showing: String) -> XCUIElement {
        let row = app.buttons["session.open.\(session)"]
        XCTAssertTrue(row.waitForExistence(timeout: 20), "\(session) in the list")
        row.tap()
        let screen = app.staticTexts["pane.text"]
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "the pane's screen")
        XCTAssertTrue(waitFor(screen, showing), "\(showing) on the screen: \(screen.label)")
        return screen
    }

    private func waitFor(_ element: XCUIElement, _ text: String, timeout: TimeInterval = 20) -> Bool {
        let end = Date.now.addingTimeInterval(timeout)
        while !element.label.contains(text), Date.now < end {
            usleep(200_000)
        }
        return element.label.contains(text)
    }

    private func waitForValue(_ element: XCUIElement, _ text: String, timeout: TimeInterval = 20) -> Bool {
        let end = Date.now.addingTimeInterval(timeout)
        while (element.value as? String) != text, Date.now < end {
            usleep(200_000)
        }
        return (element.value as? String) == text
    }

    /// A note written on the phone and handed to the agent is typed into its pane; it stays, struck through.
    func testANoteWrittenAndHandedOverIsTypedIntoThePane() throws {
        let app = try pairedApp()
        let screen = open(app, "notes", showing: "NOTES")
        let button = app.buttons["pane.notes"]
        XCTAssertTrue(button.waitForExistence(timeout: 5), "the notepad's button")
        XCTAssertEqual(button.label, "Notepad, 0 notes waiting")
        button.tap()
        XCTAssertTrue(app.staticTexts["No notes yet."].waitForExistence(timeout: 10), "an empty notepad")
        shoot(self, "live_notepad_empty")
        let note = "hand me over \(Int.random(in: 1000...9999))"
        app.descendants(matching: .any)["notes.field"].firstMatch.focusAndType(note)
        app.buttons["notes.add"].tap()
        let text = app.staticTexts["notes.text.0"]
        XCTAssertTrue(text.waitForExistence(timeout: 10), "the note added")
        XCTAssertEqual(text.label, note)
        XCTAssertTrue(waitFor(button, "1 note waiting", timeout: 10), button.label)
        shoot(self, "live_notepad_notes")
        XCTAssertFalse(screen.label.contains(note), "not typed in before it is handed over")
        app.buttons["notes.send.0"].tap()
        XCTAssertTrue(waitUntilGone(app.buttons["notes.send.0"]), "handed over: no hand-over any more")
        XCTAssertTrue(text.exists, "kept, struck through")
        XCTAssertTrue(waitFor(button, "0 notes waiting", timeout: 10), button.label)
        shoot(self, "live_notepad_handed")
        let title = app.staticTexts["Notes for the agent"]
        // A tap over the pane, outside the sheet, closes it, as Android's scrim does.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)).tap()
        XCTAssertTrue(waitUntilGone(title), "the notepad closed")
        XCTAssertTrue(waitFor(screen, note), "typed into the pane once its agent is idle: \(screen.label)")
        shoot(self, "live_notepad_typed")
    }

    /// Dictation: the microphone shows, a tap locks a recording, stop sends it to
    /// the machine, its text waits in the field and goes when sent; held, letting go sends.
    func testDictationFromOfferedToTextToSent() throws {
        let app = try pairedApp(environment: ["IMKR_FAKE_MICROPHONE": "granted"])
        let screen = open(app, "notes", showing: "NOTES")
        let microphone = app.descendants(matching: .any)["pane.dictate"].firstMatch
        XCTAssertTrue(microphone.waitForExistence(timeout: 10), "the machine dictates: the microphone shows")
        XCTAssertEqual(microphone.label, "Dictate: hold, or tap to lock")
        shoot(self, "live_dictate_offered")
        microphone.tap()
        XCTAssertTrue(app.images["pane.dictateLocked"].waitForExistence(timeout: 5), "a tap locks")
        XCTAssertTrue(app.buttons["pane.dictateCancel"].exists, "cancel beside it")
        XCTAssertEqual(microphone.label, "Stop dictating and send")
        let line = app.staticTexts["pane.dictation"]
        XCTAssertTrue(waitFor(line, "Listening 0:01, locked: stop to send", timeout: 5), line.label)
        shoot(self, "live_dictate_locked")
        microphone.tap()
        let input = app.descendants(matching: .any)["pane.input"].firstMatch
        XCTAssertTrue(waitForValue(input, heard), "the text in the field: \(String(describing: input.value))")
        shoot(self, "live_dictate_text")
        XCTAssertFalse(screen.label.contains(heard), "not sent by itself")
        app.buttons["pane.send"].tap()
        XCTAssertTrue(waitFor(screen, heard), "sent into the pane: \(screen.label)")
        XCTAssertTrue(waitForValue(input, ""), "the field empty again")
        // Held, it records until let go; then the text goes into the field as well.
        microphone.press(forDuration: 1.5)
        XCTAssertTrue(waitForValue(input, heard), "held and let go: \(String(describing: input.value))")
    }

    /// The app leaves the front mid-dictation (#1917: the phone locked, the text was gone): the
    /// recording ends, its text waits in the field when the app is back, and is not sent by itself.
    func testLeavingTheAppMidDictationKeepsWhatWasSaid() throws {
        let app = try pairedApp(environment: ["IMKR_FAKE_MICROPHONE": "granted"])
        let screen = open(app, "notes", showing: "NOTES")
        let microphone = app.descendants(matching: .any)["pane.dictate"].firstMatch
        XCTAssertTrue(microphone.waitForExistence(timeout: 10), "the machine dictates: the microphone shows")
        // The pane is the world's, shared with the other tests: what they typed into it stays.
        let sentBefore = screen.label.components(separatedBy: heard).count
        microphone.tap()
        let line = app.staticTexts["pane.dictation"]
        XCTAssertTrue(waitFor(line, "Listening 0:02, locked", timeout: 5), line.label)
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10), "the app left the front")
        sleep(3)
        app.activate()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 10), "the app is back")
        let input = app.descendants(matching: .any)["pane.input"].firstMatch
        XCTAssertTrue(waitForValue(input, heard), "what was said is in the field: \(String(describing: input.value))")
        XCTAssertFalse(app.images["pane.dictateLocked"].exists, "no recording runs on")
        shoot(self, "live_dictate_left")
        sleep(2)
        XCTAssertEqual(
            screen.label.components(separatedBy: heard).count, sentBefore, "not sent by itself: \(screen.label)")
    }

    /// The microphone refused: the line says where to allow it, nothing records.
    func testARefusedMicrophoneSaysWhereToAllowIt() throws {
        let app = try pairedApp(environment: ["IMKR_FAKE_MICROPHONE": "denied"])
        _ = open(app, "notes", showing: "NOTES")
        let microphone = app.descendants(matching: .any)["pane.dictate"].firstMatch
        XCTAssertTrue(microphone.waitForExistence(timeout: 10), "the microphone")
        microphone.tap()
        let line = app.staticTexts["pane.dictation"]
        XCTAssertTrue(line.waitForExistence(timeout: 5), "the line over the input")
        XCTAssertEqual(
            line.label, "Dictation needs the microphone: allow it for imkr in the Settings app, under Apps.")
        XCTAssertFalse(app.images["pane.dictateLocked"].exists, "nothing records")
        XCTAssertFalse(app.images["pane.dictateHeld"].exists, "nothing records")
        shoot(self, "live_dictate_refused")
    }
}

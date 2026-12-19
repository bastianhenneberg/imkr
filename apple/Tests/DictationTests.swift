import Foundation
import ImkrCore
import Testing

@testable import Imkr

@MainActor
struct DictationTests {
    let client = FakeClient()
    let microphone = TestMicrophone()
    let put = Locked<[String]>([])
    let awake = FakeAwake()

    /// Dictation offered by the machine, the limit `seconds` long.
    func dictation(seconds: Int = 120) async -> Dictation {
        client.dictationOffered.set(.success(true))
        let dictation = Dictation(
            client: client, microphone: microphone, limitBytes: seconds * Recording.bytesPerSecond, awake: awake
        ) { [put] text in put.update { $0.append(text) } }
        await dictation.ask()
        return dictation
    }

    @Test func theMicrophoneShowsOnlyWhenTheMachineDictates() async {
        let none = Dictation(client: client, microphone: microphone, limitBytes: 1, awake: awake)
        await none.ask()
        #expect(!none.state.offered, "a machine too old for it")
        client.dictationOffered.set(.success(false))
        await none.ask()
        #expect(!none.state.offered, "a machine without a service")
        none.start()
        #expect(none.state.phase == .idle, "nothing records without the microphone shown")
        #expect(await dictation().state.offered)
        #expect(await dictation(seconds: 120).state.limitSeconds == 120)
    }

    @Test func heldItRecordsLetGoTheTextGoesIntoTheDraft() async {
        client.dictating.set(.success("Der Keeper soll die Pane rebasen."))
        let dictation = await dictation()
        dictation.take(.start)
        #expect(dictation.state.phase == .recording)
        #expect(await eventually { microphone.recording.get })
        dictation.take(.stop)
        #expect(await eventually { dictation.state.phase == .idle && !put.get.isEmpty })
        #expect(put.get == ["Der Keeper soll die Pane rebasen."])
        #expect(client.dictated.get.map(\.0) == [Recording.bytesPerSecond])
        #expect(client.dictated.get.map(\.1) == [16_000], "Whisper's own rate")
        #expect(dictation.state.problem == nil && dictation.state.note == nil)
        #expect(client.sent.get.isEmpty, "nothing typed into the pane by itself")
    }

    @Test func lockedLettingGoDoesNotStopIt() async {
        client.dictating.set(.success("text"))
        let dictation = await dictation()
        dictation.take(.start)
        dictation.take(.lock)
        #expect(dictation.state.locked)
        // The finger is lifted: the gesture says nothing more, recording goes on.
        try? await Task.sleep(for: .milliseconds(50))
        #expect(dictation.state.phase == .recording && microphone.recording.get)
        dictation.take(.stop)
        #expect(await eventually { put.get == ["text"] })
        #expect(!dictation.state.locked)
    }

    @Test func cancelledNothingIsSent() async {
        let dictation = await dictation()
        dictation.take(.start)
        #expect(await eventually { microphone.recording.get })
        dictation.take(.cancel)
        #expect(await eventually { dictation.state.phase == .idle && !microphone.recording.get })
        try? await Task.sleep(for: .milliseconds(50))
        #expect(client.dictated.get.isEmpty)
        #expect(put.get.isEmpty)
        #expect(dictation.state.note == nil)
    }

    @Test func tooShortIsSaidNotSent() async {
        microphone.heard.set(Data(count: Dictation.shortest - 2))
        let dictation = await dictation()
        dictation.take(.start)
        dictation.take(.stop)
        #expect(await eventually { dictation.state.note == .tooShort })
        #expect(client.dictated.get.isEmpty)
    }

    @Test func nothingHeardIsSaid() async {
        client.dictating.set(.success("  \n"))
        let dictation = await dictation()
        dictation.take(.start)
        dictation.take(.stop)
        #expect(await eventually { dictation.state.note == .nothingHeard })
        #expect(put.get.isEmpty)
    }

    @Test func atTheLimitItStopsAndSaysSo() async {
        client.dictating.set(.success("so far"))
        microphone.heard.set(Data(count: 3 * Recording.bytesPerSecond))
        let dictation = await dictation(seconds: 1)
        dictation.take(.start)
        // Still held: the limit ends it.
        #expect(await eventually { dictation.state.note == .limitReached })
        #expect(put.get == ["so far"])
        #expect(microphone.limits.get == [Recording.bytesPerSecond])
        #expect(client.dictated.get.map(\.0) == [Recording.bytesPerSecond])
        #expect(limitText(minutes: 2) == "Stopped at 2 minutes: the text so far is in the field.")
        #expect(limitText(minutes: 1) == "Stopped at 1 minute: the text so far is in the field.")
    }

    @Test func aFailingServiceIsSaidAndNoHalfTextGoesIn() async {
        let failed = ClientError.Server(status: 502, detail: "the speech-to-text service failed: CUDA out of memory")
        client.dictating.set(.failure(failed))
        let dictation = await dictation()
        dictation.take(.start)
        dictation.take(.stop)
        #expect(await eventually { dictation.state.problem == failed.shown })
        #expect(dictation.state.phase == .idle)
        #expect(put.get.isEmpty)
    }

    @Test func noMicrophoneIsSaid() async {
        microphone.failure.set(MicrophoneError(message: "This phone has no microphone that records speech."))
        let dictation = await dictation()
        dictation.take(.start)
        #expect(await eventually { dictation.state.problem == "This phone has no microphone that records speech." })
        #expect(dictation.state.phase == .idle)
    }

    @Test func refusedTheMicrophoneSaysWhereToAllowIt() async {
        let dictation = await dictation()
        dictation.take(.refused)
        #expect(dictation.state.note == .refused)
        #expect(dictation.state.phase == .idle)
    }

    @Test func theSecondsCountWhileRecording() async {
        let dictation = await dictation()
        dictation.take(.start)
        #expect(await eventually(3) { dictation.state.seconds >= 1 })
        dictation.take(.cancel)
        #expect(await eventually { dictation.state.phase == .idle })
    }

    @Test func aNewPressStartsAfresh() async {
        client.dictating.set(.failure(.TooOld))
        let dictation = await dictation()
        dictation.take(.start)
        dictation.take(.stop)
        #expect(await eventually { dictation.state.problem != nil })
        dictation.take(.start)
        #expect(dictation.state.problem == nil && dictation.state.phase == .recording)
        dictation.take(.cancel)
    }

    @Test func thePaneModelPutsTheTextAtTheCursor() async {
        let core = FakeCore()
        core.client.dictationOffered.set(.success(true))
        core.client.dictating.set(.success("rebase"))
        let model = PaneModel(
            core: core, paired: paired, address: address, sizes: FakePhoneSizeStore(), drafts: FakeDraftStore(),
            microphone: microphone, awake: awake)
        await model.dictation.ask()
        model.draft = "please now"
        model.cursor = 6..<6
        model.dictation.take(.start)
        model.dictation.take(.stop)
        #expect(await eventually { model.draft == "please rebase now" })
        #expect(model.cursor == 13..<13, "after the text put in")
        #expect(core.client.sent.get.isEmpty, "the draft waits to be checked")
    }

    /// The auto-lock ended a long dictation and the text was gone (#1917).
    @Test func theScreenStaysOnOnlyWhileItRecords() async {
        client.dictating.set(.success("text"))
        let dictation = await dictation()
        #expect(awake.screen.isEmpty, "nothing recorded yet")
        dictation.take(.start)
        #expect(awake.screen == [true])
        dictation.take(.lock)
        dictation.take(.stop)
        #expect(await eventually { dictation.state.phase == .idle && put.get == ["text"] })
        #expect(awake.screen == [true, false], "stopped")
        #expect(awake.asked == 1 && awake.finishing == 0, "seconds asked for the text, and given back")
        dictation.take(.start)
        dictation.take(.cancel)
        #expect(await eventually { dictation.state.phase == .idle && !microphone.recording.get })
        #expect(awake.screen == [true, false, true, false], "cancelled")
        client.dictating.set(.failure(.TooOld))
        dictation.take(.start)
        dictation.take(.stop)
        #expect(await eventually { dictation.state.problem != nil })
        #expect(awake.screen == [true, false, true, false, true, false], "the machine failed")
        #expect(awake.finishing == 0)
        microphone.failure.set(MicrophoneError(message: "The microphone stopped."))
        dictation.take(.start)
        #expect(await eventually { dictation.state.problem == "The microphone stopped." })
        #expect(awake.screen.suffix(2) == [true, false], "the microphone failed")
        #expect(awake.screen.count == 8)
    }

    /// The side button, a call: the recording ends and its text goes into the draft, not into the pane.
    @Test func leavingTheAppPutsWhatWasSaidIntoTheDraftOnly() async {
        client.dictating.set(.success("bis hierher gesagt"))
        let dictation = await dictation()
        dictation.take(.start)
        dictation.take(.lock)
        #expect(await eventually { microphone.recording.get })
        dictation.take(.leave)
        // The press is taken away as the screen goes off: it drops nothing now.
        dictation.take(.cancel)
        #expect(await eventually { dictation.state.phase == .idle && !put.get.isEmpty })
        #expect(put.get == ["bis hierher gesagt"])
        #expect(client.dictated.get.count == 1)
        #expect(client.sent.get.isEmpty, "nothing typed into the pane by itself")
        #expect(awake.screen == [true, false])
        // The next recording is its own: cancelled, it is dropped again.
        dictation.take(.start)
        dictation.take(.cancel)
        #expect(await eventually { dictation.state.phase == .idle && !microphone.recording.get })
        try? await Task.sleep(for: .milliseconds(50))
        #expect(client.dictated.get.count == 1)
        // Leaving with nothing recording does nothing.
        dictation.take(.leave)
        #expect(dictation.state.phase == .idle && client.dictated.get.count == 1)
    }

    /// Held, not locked, and the side button or a call: iOS takes the touch away,
    /// maybe before the scene leaves the front (#1917). Either way round, what was
    /// said lands in the draft and is not sent.
    @Test func aHeldRecordingWhosePressIsTakenAwayKeepsWhatWasSaid() async {
        client.dictating.set(.success("bis hierher gesagt"))
        let dictation = await dictation()
        var gesture = HoldGesture(lockAt: 56, cancelAt: 80, tapSeconds: 0.4)
        dictation.take(gesture.down())
        #expect(await eventually { microphone.recording.get })
        if let step = gesture.takenAway() { dictation.take(step) }
        dictation.take(.leave)
        #expect(await eventually { dictation.state.phase == .idle && !put.get.isEmpty })
        #expect(put.get == ["bis hierher gesagt"])
        #expect(client.dictated.get.count == 1)
        #expect(client.sent.get.isEmpty, "nothing typed into the pane by itself")
    }

    /// Held, a pill over the microphone shows the way to lock, as in chat apps (#11649).
    @Test func theLockHintShowsOnlyWhileHeld() async {
        client.dictating.set(.success("text"))
        let dictation = await dictation()
        #expect(!dictation.state.showsLockHint)
        dictation.take(.start)
        #expect(dictation.state.showsLockHint, "held")
        dictation.take(.lock)
        #expect(!dictation.state.showsLockHint, "locked")
        dictation.take(.stop)
        #expect(await eventually { dictation.state.phase == .idle })
        #expect(!dictation.state.showsLockHint, "let go")
        dictation.take(.start)
        #expect(dictation.state.showsLockHint)
        dictation.take(.cancel)
        #expect(await eventually { dictation.state.phase == .idle })
        #expect(!dictation.state.showsLockHint, "thrown away")
    }

    /// Held, the line over the input ends before the lock hint: no word runs under it.
    @Test func heldTheLineKeepsClearOfTheLockHint() {
        let held = DictationState(offered: true, phase: .recording)
        #expect(DictationLine.trailing(held) == 88, "padding, send, gap, microphone, and the hint's gap")
        #expect(DictationLine.trailing(DictationState(offered: true, phase: .recording, locked: true)) == 0)
        #expect(DictationLine.trailing(DictationState(offered: true, phase: .turning)) == 0)
    }

    /// The slides and the lock hint measure what the Android app's do: mobile/look/look.txt.
    @Test func theSlidesAndTheLockHintAreTheAndroidAppsSizes() {
        let sizes = LookFixture.shared.sizes
        #expect(sizes["dictate-lock"] == DictateButton.lockSlide)
        #expect(sizes["dictate-cancel"] == DictateButton.cancelSlide)
        #expect(sizes["lock-hint-width"] == DictateButton.lockHintWidth)
        #expect(sizes["lock-hint-height"] == DictateButton.lockHintHeight)
        #expect(sizes["lock-hint-gap"] == DictateButton.lockHintGap)
    }

    /// iOS ended the app in the background after a dictation: the draft is there when the pane opens again.
    @Test func theDraftOutlivesTheApp() async {
        let core = FakeCore()
        core.client.dictationOffered.set(.success(true))
        core.client.dictating.set(.success("und diktiert"))
        let drafts = FakeDraftStore()
        func open() -> PaneModel {
            PaneModel(
                core: core, paired: paired, address: address, sizes: FakePhoneSizeStore(), drafts: drafts,
                microphone: microphone, awake: awake)
        }
        let before = open()
        await before.dictation.ask()
        before.draft = "getippt"
        before.dictation.take(.start)
        before.dictation.take(.lock)
        #expect(await eventually { microphone.recording.get })
        before.dictation.take(.leave)
        #expect(await eventually { before.draft == "getippt und diktiert" })
        #expect(open().draft == "getippt und diktiert", "the pane opened again")
        let other = PaneAddress(host: nil, session: "work", pane: 4, label: "work · 1 · sh")
        #expect(
            PaneModel(
                core: core, paired: paired, address: other, sizes: FakePhoneSizeStore(), drafts: drafts,
                microphone: microphone, awake: awake
            ).draft.isEmpty,
            "another pane has its own")
        #expect(core.client.sent.get.isEmpty, "nothing typed into the pane by itself")
        before.draft = ""
        #expect(drafts.stored.get.isEmpty, "an emptied draft is not kept")
    }

    @Test func insertingKeepsWordsApart() {
        #expect(inserting("hello", into: "").draft == "hello")
        #expect(inserting(" hello ", into: "say").draft == "say hello")
        #expect(inserting("hello", into: "say ").draft == "say hello")
        let draft = "ab cd"
        let at = draft.index(draft.startIndex, offsetBy: 2)
        #expect(inserting("x", into: draft, at: at..<at).draft == "ab x cd")
        let word = draft.index(draft.startIndex, offsetBy: 3)..<draft.endIndex
        let replaced = inserting("ef", into: draft, at: word)
        #expect(replaced.draft == "ab ef")
        #expect(replaced.draft.distance(from: replaced.draft.startIndex, to: replaced.cursor) == 5)
    }
}

struct HoldGestureTests {
    func gesture() -> HoldGesture {
        HoldGesture(lockAt: 56, cancelAt: 80, tapSeconds: 0.4)
    }

    @Test func downStartsHeldUpStops() {
        var hold = gesture()
        #expect(hold.down() == .start)
        #expect(hold.move(dx: -10, dy: -10) == nil)
        #expect(hold.up(held: 2) == .stop)
    }

    @Test func aTapLocks() {
        var hold = gesture()
        #expect(hold.up(held: 0.1) == .lock)
    }

    @Test func slidUpItLocksAndLettingGoSaysNothing() {
        var hold = gesture()
        #expect(hold.move(dx: 0, dy: -55) == nil)
        #expect(hold.move(dx: 0, dy: -56) == .lock)
        #expect(hold.move(dx: -100, dy: -60) == nil, "decided")
        #expect(hold.up(held: 3) == nil)
    }

    @Test func slidLeftItCancels() {
        var hold = gesture()
        #expect(hold.move(dx: -79, dy: 0) == nil)
        #expect(hold.move(dx: -80, dy: 0) == .cancel)
        #expect(hold.up(held: 3) == nil)
    }

    /// The side button or a call cancels the touch, perhaps before the scene leaves (#1917).
    @Test func takenAwayAHeldOneIsKeptALockedOneGoesOn() {
        var held = gesture()
        #expect(held.takenAway() == .leave)
        var slid = gesture()
        #expect(slid.move(dx: -80, dy: 0) == .cancel)
        #expect(slid.takenAway() == nil, "slid left, it stays thrown away")
        var locked = gesture()
        _ = locked.move(dx: 0, dy: -60)
        #expect(locked.takenAway() == nil)
    }
}

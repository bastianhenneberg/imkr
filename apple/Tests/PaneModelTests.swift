import ImkrCore
import Testing

@testable import Imkr

@MainActor
struct PaneModelTests {
    let core = FakeCore()

    func model() -> PaneModel {
        PaneModel(core: core, paired: paired, address: address)
    }

    @Test func showsTheScreensAndTheMachinesWordsAtThisSize() async {
        let model = model()
        let fit = PaneFit(cols: 40, rows: 30)
        let watching = Task { await model.watch(fit: fit, retryAfter: 0.01) }
        core.paneWatch.feed.give(.success(.screen(screen: paneScreen("READY"))))
        #expect(await eventually { model.screen?.text == "READY" })
        core.paneWatch.feed.give(.success(.problem(detail: "session work ended")))
        #expect(await eventually { model.problem == "session work ended" })
        #expect(model.screen?.text == "READY", "the last screen stays under the problem")
        core.paneWatch.feed.give(.success(.screen(screen: paneScreen("READY\nhello"))))
        #expect(await eventually { model.problem == nil && model.screen?.text == "READY\nhello" })
        watching.cancel()
        await watching.value
        #expect(core.paneWatch.feed.isStopped)
        #expect(core.fits.get == [fit])
    }

    @Test func sendTypesTheDraftWithEnterAndEmptiesIt() async {
        let model = model()
        model.draft = "hello from the iPhone"
        await model.send()
        #expect(
            core.client.sent.get == [
                FakeClient.Sent(session: "work", pane: 3, text: "hello from the iPhone", enter: true)
            ])
        #expect(model.draft.isEmpty)
    }

    @Test func aDraftThatWasNotSentStays() async {
        core.client.failure.set(.Server(status: 409, detail: "the pane asks for rights"))
        let model = model()
        model.draft = "rm -rf build"
        await model.send()
        #expect(model.draft == "rm -rf build")
        #expect(model.problem?.contains("the pane asks for rights") == true)
    }

    @Test func theKeyBarTypesItsKeysAndTooOldSaysSo() async {
        let model = model()
        await model.type(.ctrlC)
        #expect(core.client.keysTyped.get == [.ctrlC])
        core.client.failure.set(.TooOld)
        await model.type(.esc)
        #expect(model.problem == ClientError.TooOld.shown)
    }

    @Test func leavingGivesThePaneItsSizeBack() async {
        let model = model()
        await model.release()
        #expect(core.client.released.get == [3])
    }
}

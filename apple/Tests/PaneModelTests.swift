import ImkrCore
import Testing

@testable import Imkr

@MainActor
struct PaneModelTests {
    let core = FakeCore()

    let sizes = FakePhoneSizeStore()
    let talks = FakeTalkChoice()

    func model() -> PaneModel {
        PaneModel(
            core: core, paired: paired, address: address, sizes: sizes, talks: talks, drafts: FakeDraftStore(),
            awake: FakeAwake())
    }

    /// While the conversation shows the terminal is not watched and has its own size back; the choice is kept.
    @Test func theConversationInTheTerminalsPlace() async {
        let model = model()
        #expect(!model.talking, "the terminal to begin with")
        let fit = PaneFit(cols: 40, rows: 30)
        let watching = Task { await model.watch(fit: fit, retryAfter: 0.01) }
        #expect(await eventually { core.fits.get.count == 1 })
        model.setTalking(true)
        watching.cancel()
        await watching.value
        await model.watch(fit: fit)
        #expect(core.fits.get.count == 1, "not watched")
        #expect(core.client.released.get == [3])
        #expect(self.model().talking, "kept for the pane")
        model.draft = "go on"
        await model.send()
        #expect(core.client.sent.get.map(\.text) == ["go on"], "typed all the same")
        model.setTalking(false)
        #expect(!self.model().talking)
    }

    @Test func showsTheScreensAndTheMachinesWordsAtThisSize() async {
        let model = model()
        let fit = PaneFit(cols: 40, rows: 30)
        let watching = Task { await model.watch(fit: fit, retryAfter: 0.01) }
        core.paneWatch.feed.give(.success(.screen(screen: paneScreen("READY"))))
        #expect(await eventually { model.screen?.text == "READY" })
        core.paneWatch.feed.give(.success(.problem(detail: "session work ended")))
        #expect(
            await eventually {
                model.readProblem == ClientError.Server(status: 409, detail: "session work ended").shown
            })
        #expect(model.screen?.text == "READY", "the last screen stays under the problem")
        core.paneWatch.feed.give(.success(.screen(screen: paneScreen("READY\nhello"))))
        #expect(await eventually { model.readProblem == nil && model.screen?.text == "READY\nhello" })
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

    @Test func whatIsTypedInTheConversationSaysThatNoDialogIsSeen() async {
        let model = model()
        await model.type(.enter)
        model.setTalking(true)
        await model.type(.enter)
        model.draft = "yes"
        await model.send()
        model.direct([.keys([.enter])])
        // Looked at as it is typed: the terminal shows before it goes.
        model.setTalking(false)
        #expect(await eventually { core.client.saidNoDialog.get == [false, true, true, true] })
        model.direct([.text("1")])
        #expect(await eventually { core.client.saidNoDialog.get == [false, true, true, true, false] })
    }

    @Test func aDraftThatWasNotSentStays() async {
        core.client.failure.set(.Server(status: 409, detail: "the pane asks for rights"))
        let model = model()
        model.draft = "rm -rf build"
        await model.send()
        #expect(model.draft == "rm -rf build")
        #expect(model.sendProblem?.contains("the pane asks for rights") == true)
    }

    @Test func theKeyBarTypesItsKeysAndTooOldSaysSo() async {
        let model = model()
        await model.type(.ctrlC)
        #expect(core.client.keysTyped.get == [.ctrlC])
        core.client.failure.set(.TooOld)
        await model.type(.esc)
        #expect(model.sendProblem == ClientError.TooOld.shown)
    }

    @Test func leavingGivesThePaneItsSizeBack() async {
        let model = model()
        let watching = Task { await model.watch(fit: PaneFit(cols: 40, rows: 30), retryAfter: 0.01) }
        #expect(await eventually { core.fits.get.count == 1 })
        watching.cancel()
        await watching.value
        await model.release()
        #expect(core.client.released.get == [3])
    }

    @Test func typeOnlySendsWithoutEnterAndADraftChangedMeanwhileStays() async {
        let model = model()
        model.draft = "ls"
        await model.send(enter: false)
        #expect(core.client.sent.get == [FakeClient.Sent(session: "work", pane: 3, text: "ls", enter: false)])
        #expect(model.draft.isEmpty)
        core.client.sendGate.set(false)
        model.draft = "pwd"
        let sending = Task { await model.send() }
        #expect(await eventually { model.sending })
        model.draft = "pwd -P"
        await model.type(.enter)
        #expect(core.client.keysTyped.get.isEmpty, "nothing more is typed while typing")
        core.client.sendGate.set(true)
        await sending.value
        #expect(model.draft == "pwd -P", "not what was typed meanwhile")
    }

    @Test func withPhoneSizeThePaneIsWatchedAtTheScreensSizeWithoutAtItsOwn() async {
        let model = model()
        let fit = PaneFit(cols: 40, rows: 30)
        let first = Task { await model.watch(fit: fit, retryAfter: 0.01) }
        #expect(await eventually { core.fits.get.count == 1 })
        first.cancel()
        await first.value
        await model.setPhoneSize(false)
        #expect(sizes.stored.get == false, "kept for the next pane")
        #expect(core.client.released.get == [3], "off gives the pane its own size back")
        let second = Task { await model.watch(fit: fit, retryAfter: 0.01) }
        #expect(await eventually { core.fits.get.count == 2 })
        second.cancel()
        await second.value
        #expect(core.fits.get == [fit, nil])
        // Watched at its own size only: nothing to give back on leaving.
        await model.release()
        #expect(core.client.released.get == [3])
    }

    @Test func aMachineTooOldToWatchIsReadAndAtOnceAfterTyping() async {
        core.paneWatch.feed.give(.failure(.TooOld))
        core.client.reading.set(.success(paneScreen("READY\n\n")))
        let model = model()
        let fit = PaneFit(cols: 40, rows: 30)
        let watching = Task { await model.watch(fit: fit, retryAfter: 30) }
        #expect(await eventually { model.screen?.text == "READY\n\n" })
        #expect(model.shown?.text == "READY", "without the empty rows below")
        await model.type(.enter)
        #expect(await eventually { core.client.readsAt.get.count == 2 }, "read again at once")
        watching.cancel()
        await watching.value
        #expect(core.client.readsAt.get.allSatisfy { $0 == fit })
    }

    @Test func aRevokedDeviceStopsWatchingAndSaysUnpaired() async {
        core.paneWatch.feed.give(.failure(.NotPaired))
        let model = model()
        await model.watch(fit: nil, retryAfter: 0.01)
        #expect(model.unpaired)
    }

    @Test func typedStraightInTheKeysGoOnInTheirOrderGatheredForAMoment() async {
        let model = model()
        model.direct(Typed.inserted("l"))
        model.direct(Typed.inserted("s"))
        model.direct([.keys([.backspace])])
        model.direct(Typed.inserted("s\n"))
        #expect(await eventually { core.client.calls.get.count == 4 })
        #expect(core.client.calls.get == ["ls", "backspace", "s", "enter"])
        #expect(core.client.sent.get.allSatisfy { !$0.enter })
    }

    @Test func turnsOfTheWheelAskedForMeanwhileGoAsOneAndTheWayBackIsCounted() async {
        core.client.scrolling.set(.success(true))
        core.client.scrollGate.set(false)
        let model = model()
        model.wheel.turn(3)
        try? await Task.sleep(for: .milliseconds(50))
        model.wheel.turn(2)
        model.wheel.turn(1)
        core.client.scrollGate.set(true)
        #expect(await eventually { core.client.scrolled.get == [3, 3] })
        #expect(await eventually { model.wheel.back == 6 })
        model.wheel.toEnd()
        #expect(await eventually { core.client.scrolled.get == [3, 3, -17] })
        #expect(await eventually { model.wheel.back == 0 })
    }

    @Test func aProgramThatDoesNotTakeTheWheelIsNotCountedATooOldMachineSaysSo() async {
        core.client.scrolling.set(.success(false))
        let model = model()
        model.wheel.turn(2)
        #expect(await eventually { core.client.scrolled.get == [2] })
        #expect(model.wheel.back == 0)
        core.client.scrolling.set(.failure(.TooOld))
        model.wheel.turn(1)
        #expect(await eventually { model.wheel.problem == ClientError.TooOld.shown })
    }
}

@MainActor
struct WindowModelTests {
    let core = FakeCore()
    let at = PaneAddress(host: nil, session: "work", pane: 2, label: "zsh in work")
    let work = session(
        "work",
        [
            pane(1, "claude", 1, "imkr").doing(.working, 0),
            pane(2, "zsh", 1, "imkr"),
            pane(3, "zsh", 2, "docs"),
        ])

    @Test func theSessionListsLastLookShowsTheWindowsAtOnceThenTheLiveWatch() async {
        let model = WindowModel(core: core, paired: paired, seen: machineState([work]))
        #expect(model.session(at)?.panes.count == 3)
        let watching = Task { await model.watch(retryAfter: 0.01) }
        let blocked = session("keep", [pane(1, "claude", 1, "x").doing(.blocked, 0)])
        core.stateWatch.feed.give(.success(machineState([work, blocked])))
        #expect(await eventually { model.waiting(at).map(\.name) == ["keep"] })
        watching.cancel()
        await watching.value
    }

    @Test func aSessionOfTheSameNameOnAnotherMachineIsAnotherSession() {
        let model = WindowModel(core: core, paired: paired, seen: machineState([work.with(host: "laptop")]))
        #expect(model.session(at) == nil)
    }

    @Test func aSplitGoesToTheMachineTheNewPaneComesBackToShowTheTabsAreReadAtOnce() async {
        core.client.splitting.set(.success(NewPane(pane: 7, window: 1)))
        core.client.stateRead.set(.success(machineState([work])))
        let model = WindowModel(core: core, paired: paired, seen: nil)
        await model.split(at, how: .below)
        #expect(core.client.splits.get.map(\.0) == [2])
        #expect(core.client.splits.get.map(\.1) == [.below])
        #expect(model.done == .split(pane: 7))
        #expect(model.session(at) != nil, "the tabs read at once")
        model.followed()
        #expect(model.done == nil)
    }

    @Test func closingNamesThePaneToShowNextOfTheWindowOfAnotherWindowOrNone() async {
        core.client.shutResult.set(.success(()))
        // Shown: pane 4, the second of window 2; none of the right ones is the session's first.
        let four = session(
            "work",
            [
                pane(1, "claude", 1, "imkr").doing(.working, 0),
                pane(2, "zsh", 1, "imkr"),
                pane(3, "zsh", 2, "docs"),
                pane(4, "cargo", 2, "docs"),
            ])
        let shown = PaneAddress(host: nil, session: "work", pane: 4, label: "cargo in work")
        let model = WindowModel(core: core, paired: paired, seen: machineState([four]))
        await model.shut(.pane(pane: 4), shown: shown)
        #expect(model.done == .shut(next: four.panes[2]), "the window's other pane")
        await model.shut(.pane(pane: 1), shown: shown)
        #expect(model.done == .shut(next: four.panes[3]), "the pane on screen stays")
        await model.shut(.window(window: 2), shown: shown)
        #expect(model.done == .shut(next: four.panes[0]), "another window's")
        await model.shut(.session, shown: shown)
        #expect(model.done == .shut(next: nil), "back to the sessions")
        #expect(core.client.shutTargets.get == [.pane(pane: 4), .pane(pane: 1), .window(window: 2), .session])
    }

    @Test func aRefusedChangeSaysWhy() async {
        core.client.splitting.set(.failure(.Server(status: 409, detail: "no room")))
        let model = WindowModel(core: core, paired: paired, seen: machineState([work]))
        await model.split(at, how: .beside)
        #expect(model.changeProblem == ClientError.Server(status: 409, detail: "no room").shown)
        #expect(model.done == nil)
        #expect(!model.changing)
    }
}

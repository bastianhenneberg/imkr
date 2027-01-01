import ImkrCore
import Testing

@testable import Imkr

/// A conversation followed while somebody looks (Android: TalkViewModelTest).
@MainActor
struct TalkModelTests {
    let core = FakeCore()
    private let gone = ClientError.Unreachable(host: "proofbox", port: 4658, reason: "no route")

    private func model() -> TalkModel {
        TalkModel(core: core, paired: paired, address: address)
    }

    private func ids(_ model: TalkModel) -> [String]? {
        model.state.talk?.rows.map(\.id)
    }

    /// The feed followed last, once there are `count`.
    private func feed(_ count: Int = 1) async -> FakeTalkFeed {
        _ = await eventually { core.talkFeed.went.get.count == count }
        return core.talkFeed.went.get.last ?? FakeTalkFeed()
    }

    @Test func whatIsSaidShowsAsItComesAndGoesOnWhenLookedAtAgain() async {
        let model = model()
        let looking = Task { await model.follow(retryAfter: 0.01) }
        let first = await feed()
        first.feed.give(.success(.now(talk: talk(prompt(1, "go")))))
        #expect(await eventually { ids(model) == ["e1"] })
        first.feed.give(.success(.now(talk: talk(prompt(1, "go"), said(2, "Done."), number: 2))))
        #expect(await eventually { ids(model) == ["e1", "e2"] })
        looking.cancel()
        await looking.value
        #expect(first.feed.isStopped, "nobody looks, nothing is followed")
        #expect(ids(model) == ["e1", "e2"], "what was read stays")
        let again = Task { await model.follow(retryAfter: 0.01) }
        let second = await feed(2)
        second.feed.give(.success(.now(talk: talk(prompt(1, "go"), said(3, "More."), number: 3))))
        #expect(await eventually { ids(model) == ["e1", "e3"] })
        again.cancel()
        await again.value
    }

    @Test func aLostConnectionSaysSoKeepsWhatWasReadAndGoesOn() async {
        let model = model()
        let looking = Task { await model.follow(retryAfter: 0.01) }
        let feed = await feed()
        feed.feed.give(.success(.now(talk: talk(prompt(1, "go")))))
        feed.feed.give(.failure(gone))
        #expect(await eventually { model.state.problem == gone.shown })
        #expect(ids(model) == ["e1"])
        feed.feed.give(.success(.now(talk: talk(prompt(1, "go"), said(2, "Done."), number: 2))))
        #expect(await eventually { ids(model) == ["e1", "e2"] && model.state.problem == nil })
        feed.feed.give(.success(.problem(detail: "no such pane")))
        #expect(
            await eventually {
                model.state.problem == ClientError.Server(status: 409, detail: "no such pane").shown
            })
        looking.cancel()
        await looking.value
    }

    @Test func aMachineTooOldIsAskedOnceAtEachLook() async {
        let model = model()
        let looking = Task { await model.follow(retryAfter: 0.01) }
        await feed().feed.give(.failure(.Server(status: 404, detail: "too old")))
        await looking.value
        #expect(model.state.tooOld)
        #expect(model.state.problem == nil)
        #expect(core.talkFeed.went.get.count == 1)
        // Updated meanwhile.
        let again = Task { await model.follow(retryAfter: 0.01) }
        await feed(2).feed.give(.success(.now(talk: talk(prompt(1, "go")))))
        #expect(await eventually { ids(model) == ["e1"] && !model.state.tooOld })
        again.cancel()
        await again.value
    }

    /// The dialog is not seen from here, and Return would say yes to it.
    @Test func keysGoToThePaneOnlyWhileItIsKnownThatNoDialogWaits() async {
        let model = model()
        #expect(!model.state.typing, "nothing is known yet")
        let looking = Task { await model.follow(retryAfter: 0.01) }
        let feed = await feed()
        feed.feed.give(.success(.now(talk: talk(prompt(1, "go")))))
        #expect(await eventually { model.state.typing })
        feed.feed.give(.success(.now(talk: talk(prompt(1, "go"), number: 2, asks: releaseAsk))))
        #expect(await eventually { !model.state.typing })
        feed.feed.give(.success(.now(talk: talk(prompt(1, "go"), number: 3))))
        #expect(await eventually { model.state.typing })
        feed.feed.give(.success(.now(talk: talk(prompt(1, "go"), number: 4, state: .blocked))))
        #expect(await eventually { !model.state.typing })
        feed.feed.give(.success(.now(talk: talk(prompt(1, "go"), number: 5))))
        #expect(await eventually { model.state.typing })
        feed.feed.give(.failure(gone))
        #expect(await eventually { model.state.problem != nil && !model.state.typing })
        looking.cancel()
        await looking.value
    }

    @Test func aPhoneTheMachineDoesNotKnowAnyMoreIsToldApart() async {
        let model = model()
        let looking = Task { await model.follow(retryAfter: 0.01) }
        await feed().feed.give(.failure(.NotPaired))
        await looking.value
        #expect(model.unpaired)
    }

    @Test func whatWasSaidBeforeComesWhenAskedFor() async {
        let model = model()
        await model.older()
        #expect(model.state.olderProblem == nil, "nothing to ask before the first rows")
        let looking = Task { await model.follow(retryAfter: 0.01) }
        let feed = await feed()
        feed.feed.give(.success(.now(talk: talk(said(5, "Done."), number: 3, older: true))))
        #expect(await eventually { ids(model) == ["e5"] })
        core.talkFeed.before.set(.failure(gone))
        await model.older()
        #expect(model.state.olderProblem == gone.shown)
        #expect(!model.state.loadingOlder)
        core.talkFeed.before.set(.success(talk(prompt(4, "go"), said(5, "Done."), number: 4)))
        await model.older()
        #expect(ids(model) == ["e4", "e5"])
        #expect(model.state.olderProblem == nil)
        // What set out before that and came after it is old.
        feed.feed.give(.success(.now(talk: talk(said(5, "Done."), number: 3))))
        feed.feed.give(.success(.problem(detail: "no such pane")))
        #expect(await eventually { model.state.problem != nil })
        #expect(ids(model) == ["e4", "e5"])
        looking.cancel()
        await looking.value
    }

    @Test func aStepOpensWithAllOfItAndSaysWhyItDoesNot() async {
        let model = model()
        core.client.entry.set(.success(wholeStep))
        await model.open(7)
        #expect(model.state.opened == Opened(order: 7, whole: wholeStep))
        #expect(core.client.entriesAsked.get == [7])
        core.client.entry.set(.failure(gone))
        await model.open(8)
        #expect(model.state.opened == Opened(order: 8, problem: gone.shown))
        model.shut()
        #expect(model.state.opened == nil)
    }
}

import ImkrCore
import Testing

@testable import Imkr

@MainActor
struct SessionsModelTests {
    let core = FakeCore()

    @Test func showsEachStateAsItComesAndStopsWhenLeft() async {
        let model = SessionsModel(core: core, paired: paired)
        let watching = Task { await model.watch(retryAfter: 0.01) }
        core.stateWatch.feed.give(.success(machineState(sessions: ["work"])))
        #expect(await eventually { model.state?.machines.first?.sessions.map(\.name) == ["work"] })
        core.stateWatch.feed.give(.success(machineState(sessions: ["work", "api"])))
        #expect(await eventually { model.state?.machines.first?.sessions.count == 2 })
        watching.cancel()
        await watching.value
        #expect(core.stateWatch.feed.isStopped, "leaving the list ends the connection")
    }

    @Test func aLostConnectionIsShownOverTheLastStateUntilItIsBack() async {
        let model = SessionsModel(core: core, paired: paired)
        let watching = Task { await model.watch(retryAfter: 0.01) }
        core.stateWatch.feed.give(.success(machineState(sessions: ["work"])))
        core.stateWatch.feed.give(.failure(.Unreachable(host: "127.0.0.1", port: 4658, reason: "refused")))
        #expect(await eventually { model.problem?.contains("port 4658") == true })
        #expect(model.state != nil, "the last state stays")
        #expect(!model.notPaired)
        core.stateWatch.feed.give(.success(machineState(sessions: ["work"])))
        #expect(await eventually { model.problem == nil })
        watching.cancel()
        await watching.value
    }

    @Test func aForgottenDeviceIsAskedToPairAgain() async {
        let model = SessionsModel(core: core, paired: paired)
        let watching = Task { await model.watch(retryAfter: 0.01) }
        core.stateWatch.feed.give(.failure(.NotPaired))
        #expect(await eventually { model.notPaired })
        watching.cancel()
        await watching.value
    }

    /// A group opened or shut stays so: kept in the store, and read from it by the next list.
    @Test func aFoldIsKeptAcrossLaunches() {
        let store = FakeFoldStore()
        let model = SessionsModel(core: core, paired: paired, folds: store)
        #expect(model.folds.isEmpty, "every group as it starts")
        model.fold("closed:proofbox", open: true)
        model.fold("session::work", open: false)
        #expect(model.folds == ["closed:proofbox": true, "session::work": false])
        let next = SessionsModel(core: core, paired: paired, folds: store)
        #expect(next.folds == ["closed:proofbox": true, "session::work": false])
    }

    /// The filter comes from the store and goes back to it.
    @Test func theFilterIsKeptAcrossLaunches() {
        let store = FakeFoldStore()
        store.filter.set(ListFilter(needsMe: true, machine: nil))
        let model = SessionsModel(core: core, paired: paired, folds: store)
        #expect(model.filter == ListFilter(needsMe: true))
        model.show(ListFilter(needsMe: true, machine: "laptop"))
        #expect(model.filter == ListFilter(needsMe: true, machine: "laptop"))
        #expect(SessionsModel(core: core, paired: paired, folds: store).filter.machine == "laptop")
    }

    @Test func aMarkForLaterGoesToTheMachineAndTheListIsReadAgain() async {
        core.client.laterResult.set(.success(()))
        core.client.stateRead.set(.success(fixtureState))
        let model = SessionsModel(core: core, paired: paired, folds: FakeFoldStore())
        let imkr = fixtureState.machines[0].sessions[0]
        await model.later(imkr, on: true)
        #expect(core.client.laters.get.map(\.0) == ["imkr"])
        #expect(core.client.laters.get.map(\.1) == [true])
        #expect(core.client.stateAsked.get == 1)
        #expect(model.state == fixtureState)
        #expect(model.markProblem == nil)
    }

    @Test func aMarkAnOlderMachineCannotKeepSaysSoApartFromTheList() async {
        core.client.stateRead.set(.success(fixtureState))
        let model = SessionsModel(core: core, paired: paired, folds: FakeFoldStore())
        await model.later(fixtureState.machines[0].sessions[0], on: true)
        #expect(model.markProblem == ClientError.TooOld.shown)
        #expect(model.problem == nil, "the list itself is current")
    }

    @Test func closingASessionGoesToTheMachineAndTheListIsReadAgain() async {
        core.client.shutResult.set(.success(()))
        core.client.stateRead.set(.success(fixtureState))
        let model = SessionsModel(core: core, paired: paired, folds: FakeFoldStore())
        await model.close(fixtureState.machines[0].sessions[1])
        #expect(core.client.shuts.get == ["android4-design"])
        #expect(core.client.stateAsked.get == 1)
        #expect(model.closeProblem == nil)
    }

    @Test func aCloseTheMachineRefusedSaysSoApartFromTheList() async {
        core.client.stateRead.set(.success(fixtureState))
        let model = SessionsModel(core: core, paired: paired, folds: FakeFoldStore())
        await model.close(fixtureState.machines[0].sessions[1])
        #expect(model.closeProblem == ClientError.TooOld.shown)
    }

    @Test func refreshAsksAtOnceAndShowsWhatTheMachineSays() async {
        core.client.stateRead.set(.success(waitingState))
        let model = SessionsModel(core: core, paired: paired, folds: FakeFoldStore())
        await model.refresh()
        #expect(core.client.stateAsked.get == 1)
        #expect(model.state == waitingState)
        #expect(!model.refreshing)
    }

    @Test func aMachineOnANewerImkrOffersItsRelease() async {
        core.client.stateRead.set(.success(fixtureState))
        let newer = SessionsModel(core: core, paired: paired, folds: FakeFoldStore(), appVersion: "0.21.152")
        await newer.refresh()
        #expect(newer.update == Release(major: 0, minor: 21, patch: 153))
        let same = SessionsModel(core: core, paired: paired, folds: FakeFoldStore(), appVersion: "0.21.153")
        await same.refresh()
        #expect(same.update == nil)
    }
}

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
}

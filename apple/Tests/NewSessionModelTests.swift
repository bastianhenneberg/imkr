import Foundation
import ImkrCore
import Testing

@testable import Imkr

/// Android's NewSessionViewModelTest, the same values.
@MainActor
struct NewSessionModelTests {
    let core = FakeCore()
    let launches = Launches()

    init() {
        core.client.folderList.set(.success(["api", "site"]))
        core.client.starting.set(
            .success(StartedSession(host: "laptop", session: "site", pane: 0, asking: false, sent: true)))
    }

    private func loaded() async -> NewSessionModel {
        let model = NewSessionModel(core: core, paired: paired, launches: launches)
        await model.load(seen: fixtureState)
        return model
    }

    @Test func theMachinesThatAnswerThePairedOneChosenItsHomesFoldersListed() async {
        let model = await loaded()
        // desktop is off; kiserver answered with no sessions.
        #expect(
            model.machines == [
                Place(host: nil, name: "codingmachine"), Place(host: "laptop", name: "laptop"),
                Place(host: "kiserver", name: "kiserver"),
            ])
        #expect(model.host == nil)
        #expect(model.dir == "~")
        #expect(model.folders == ["api", "site"])
        #expect(core.client.foldersAsked.get == ["-:~"])
        // Known from the list's last look: not asked again.
        #expect(core.client.stateAsked.get == 0)
    }

    @Test func withoutALookTheMachineIsAsked() async {
        core.client.stateRead.set(.success(fixtureState))
        let model = NewSessionModel(core: core, paired: paired, launches: launches)
        await model.load(seen: nil)
        #expect(core.client.stateAsked.get == 1)
        #expect(model.machines.count == 3)
    }

    @Test func foldersAreWalkedIntoUpPastTheHomeToTheTopAndHomeAgain() async {
        let model = await loaded()
        await model.into("api")
        #expect(model.dir == "~/api")
        #expect(model.folderName == "api")
        await model.into("src")
        await model.up()
        #expect(model.dir == "~/api")
        await model.up()
        #expect(model.dir == "~")
        await model.up()
        #expect(model.dir == "/")
        #expect(!model.canGoUp)
        await model.into("srv")
        #expect(model.dir == "/srv")
        await model.into("www")
        await model.up()
        #expect(model.dir == "/srv")
        await model.goHome()
        #expect(model.dir == "~")
        #expect(core.client.foldersAsked.get.last == "-:~")
    }

    @Test func anotherMachineStartsFromItsHomeAgainItsFoldersReadThere() async {
        let model = await loaded()
        await model.into("api")
        await model.choose("laptop")
        #expect(model.host == "laptop")
        #expect(model.dir == "~")
        #expect(core.client.foldersAsked.get.last == "laptop:~")
    }

    @Test func anAgentSessionStartsWithItsNameAndFirstMessage() async {
        let model = await loaded()
        await model.choose("laptop")
        await model.into("site")
        model.name = "  "
        model.message = "look at the failing test"
        await model.start()
        #expect(
            core.client.startsAsked.get == [
                NewSession(
                    host: "laptop", dir: "~/site", name: nil, starts: .agent, message: "look at the failing test")
            ])
        #expect(model.started == StartedSession(host: "laptop", session: "site", pane: 0, asking: false, sent: true))
        #expect(launches.all.isEmpty, "the form takes it off")
    }

    @Test func leftWhileItStartsItGoesOnInTheBackground() async {
        let gate = DispatchSemaphore(value: 0)
        core.client.startGate.set(gate)
        let model = await loaded()
        await model.choose("laptop")
        await model.into("site")
        let start = Task { await model.start() }
        #expect(await eventually { model.launch != nil })
        #expect(model.launch?.machine == "laptop")
        #expect(launches.background.isEmpty)
        model.leave()
        #expect(launches.background.map(\.name) == ["site"])
        gate.signal()
        await start.value
        #expect(model.started == nil, "nobody waits for it: no pane opens")
        #expect(launches.background.first?.started?.session == "site")
    }

    @Test func aShellGetsNoMessageEvenOneTypedBefore() async {
        let model = await loaded()
        model.message = "rm -rf build"
        model.name = "scratch"
        model.starts = .shell
        await model.start()
        #expect(
            core.client.startsAsked.get == [
                NewSession(host: nil, dir: "~", name: "scratch", starts: .shell, message: nil)
            ])
    }

    @Test func aRefusedStartSaysWhyAndKeepsTheForm() async {
        core.client.starting.set(.failure(.Server(status: 409, detail: "there is a session site already")))
        let model = await loaded()
        await model.start()
        #expect((model.problem as? ClientError) == .Server(status: 409, detail: "there is a session site already"))
        #expect(model.started == nil)
        #expect(!model.starting)
    }

    @Test func aMachineTooOldForItSaysSoWhereTheFoldersWouldBe() async {
        core.client.folderList.set(.failure(.TooOld))
        let model = await loaded()
        #expect((model.foldersProblem as? ClientError) == .TooOld)
        #expect(model.folders == [])
    }
}

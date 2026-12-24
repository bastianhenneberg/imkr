import Foundation
import ImkrCore
import Testing

@testable import Imkr

/// Android's LaunchesTest, the same values.
@MainActor
struct LaunchesTests {
    let core = FakeCore()
    let asked = NewSession(host: "laptop", dir: "~/site", name: nil, starts: .agent, message: nil)
    let started = StartedSession(host: "laptop", session: "site-2", pane: 4, asking: false, sent: true)

    /// Holds the machine's answer back until the returned gate is opened.
    private func held() -> DispatchSemaphore {
        let gate = DispatchSemaphore(value: 0)
        core.client.startGate.set(gate)
        return gate
    }

    @Test func leftBehindItStaysListedAndIsReportedOnceThrough() async {
        core.client.starting.set(.success(started))
        let gate = held()
        var reported: [String] = []
        let launches = Launches { reported.append($0.said) }
        let begun = launches.begin(asked, machine: "laptop", client: core.client)
        #expect(launches.running)
        #expect(launches.background.isEmpty, "the form waits for it")
        #expect(begun.launch.said == "Starting site")
        launches.leave(begun.launch.id)
        #expect(launches.background.map(\.name) == ["site"])
        #expect(reported.isEmpty)
        gate.signal()
        let done = await begun.result.value
        #expect(
            done?.route?.panes
                == [PaneAddress(host: "laptop", session: "site-2", pane: 4, label: "Agent in site-2")])
        #expect(launches.background.map(\.said) == ["site-2 is ready"])
        #expect(reported == ["site-2 is ready"])
        #expect(!launches.running)
        launches.drop(begun.launch.id)
        #expect(launches.all.isEmpty)
    }

    @Test func whatTheFormWaitsForIsNotReported() async {
        core.client.starting.set(.success(started))
        var reported = 0
        let launches = Launches { _ in reported += 1 }
        _ = await launches.begin(asked, machine: "laptop", client: core.client).result.value
        #expect(reported == 0)
        #expect(launches.background.isEmpty)
    }

    @Test func afterUnpairingNothingComesBack() async {
        core.client.starting.set(.success(started))
        let gate = held()
        var reported = 0
        let launches = Launches { _ in reported += 1 }
        let begun = launches.begin(asked, machine: "laptop", client: core.client)
        launches.leave(begun.launch.id)
        launches.clear()
        gate.signal()
        #expect(await begun.result.value == nil)
        #expect(reported == 0)
        #expect(launches.all.isEmpty)
    }

    /// iOS cuts the connection of an app it stopped: that is no word about the session.
    @Test func aLostConnectionDoesNotClaimTheSessionDidNotStart() {
        var launch = Launch(id: 1, asked: asked, machine: "laptop", since: .now)
        launch.outcome = .failure(ClientError.Unreachable(host: "laptop", port: 4658, reason: "timed out"))
        #expect(launch.said.hasPrefix("No answer about site: see in the list whether it started."))
        launch.outcome = .failure(ClientError.Server(status: 409, detail: "taken"))
        #expect(launch.said.hasPrefix("site did not start."))
    }

    @Test func theNotificationSaysWhatCameOfItAndOpensItsPane() throws {
        var launch = Launch(id: 1, asked: asked, machine: "laptop", since: .now, left: true)
        #expect(shownLaunch(launch) == nil, "still starting")
        launch.outcome = .success(started)
        let ready = try #require(shownLaunch(launch))
        #expect(ready.kind == .done)
        #expect(ready.title == "site-2 is ready")
        #expect(ready.body == "on laptop")
        #expect(
            ready.open == .pane(PaneAddress(host: "laptop", session: "site-2", pane: 4, label: "Agent in site-2")))
        launch.outcome = .success(
            StartedSession(host: "laptop", session: "site-2", pane: 4, asking: true, sent: false))
        #expect(shownLaunch(launch)?.kind == .waiting)
        #expect(shownLaunch(launch)?.title == "site-2 asks you something first")
        launch.outcome = .failure(ClientError.TooOld)
        #expect(shownLaunch(launch)?.kind == .failed)
        #expect(shownLaunch(launch)?.open == nil)
    }

    @Test func aFolderNamesTheSessionTheHomeAndTheTopThemselves() {
        #expect(lastName("~/site") == "site")
        #expect(lastName("~/site/") == "site")
        #expect(lastName("~") == "~")
        #expect(lastName("/") == "/")
    }
}

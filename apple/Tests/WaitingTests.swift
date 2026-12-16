import ImkrCore
import Testing

@testable import Imkr

/// Android's WaitingTest, the same values (the jump to the next waiting
/// session belongs to the pane and comes with it).
struct WaitingTests {
    private let needsMe = ListFilter(needsMe: true)

    private func names(_ sessions: [Session]) -> [String] { sessions.map(\.name) }

    @Test func aKeepersQuestionAndABlockedAgentWaitAFailedOrDoneOneDoesNot() {
        #expect(names(waitingIn(waitingState)) == ["imkr", "android4-design", "review"])
        #expect(names(waitingIn(nothingWaits)) == [])
    }

    @Test func anAgentWaitingInTheBackgroundDoesNotWaitForThePerson() {
        let background = session("s", pane(1, "claude", 1, "a").doing(.background, 1))
        #expect(!background.waits)
        #expect(background.with(questions: 1).waits)
    }

    @Test func aWaitingSessionOpensOnItsBlockedAgentElseItsFirstAgentElseItsFirstPane() {
        let blocked = session(
            "s", pane(1, "zsh", 1, "a"), pane(2, "claude", 1, "a").doing(.working, 1),
            pane(3, "codex", 2, "a").doing(.blocked, 1))
        #expect(waitingPane(blocked)?.id == 3)
        let asking = session("k", pane(1, "zsh", 1, "a"), pane(2, "claude", 1, "a").doing(.idle, 1))
        #expect(waitingPane(asking.with(questions: 2))?.id == 2)
        #expect(waitingPane(session("z", pane(1, "zsh", 1, "a")))?.id == 1)
        #expect(waitingPane(session("empty")) == nil)
    }

    @Test func onlyWhatWaitsKeepsTheSessionsAboveItAndTheMachinesThatHaveOne() {
        let only = filtered(waitingState, needsMe)
        #expect(only.machines.map(\.name) == ["codingmachine", "laptop"])
        #expect(names(only.machines[0].sessions) == ["imkr", "android4-design"])
        #expect(names(only.machines[1].sessions) == ["review"])
        #expect(only.machines[0].closed.isEmpty)
    }

    @Test func aWaitingBeeKeepsItsKeeperAQuietKeeperAloneGoes() {
        let machine = fixtureState.machines[0]
        // The keeper's question answered: it stays only as the bee's keeper.
        let quiet = machine.sessions.map { $0.keeper ? $0.with(questions: 0) : $0 }
        let only = filtered(fixtureState.with(machines: [machine.with(sessions: quiet)]), needsMe)
        #expect(names(only.machines[0].sessions) == ["imkr", "android4-design"])
        let noBee = quiet.filter { $0.depth == 0 }
        #expect(filtered(fixtureState.with(machines: [machine.with(sessions: noBee)]), needsMe).machines.isEmpty)
    }

    @Test func oneMachineAloneWithOrWithoutNeedsMeAMachineGoneShowsAll() {
        let laptop = ListFilter(machine: "laptop")
        #expect(filtered(waitingState, laptop).machines.map(\.name) == ["laptop"])
        #expect(names(filtered(waitingState, laptop).machines[0].sessions) == ["site", "notes", "review"])
        let both = filtered(waitingState, ListFilter(needsMe: true, machine: "laptop"))
        #expect(both.machines.count == 1)
        #expect(names(both.machines[0].sessions) == ["review"])
        #expect(chosenMachine(waitingState, ListFilter(machine: "gone")) == nil)
        #expect(filtered(waitingState, ListFilter(machine: "gone")) == waitingState)
        // Nothing waits on desktop: needs me leaves nothing there.
        #expect(filtered(waitingState, ListFilter(needsMe: true, machine: "desktop")).machines.isEmpty)
    }

    @Test func needsMeShowsTheWindowsWhereSomethingWaits() {
        let all = waitingState.machines.flatMap(\.sessions)
        func windows(_ name: String) -> [Int] {
            all.first { $0.name == name }.map { waitingWindows($0).map(\.number) } ?? []
        }
        // Blocked in window 1; the shell's window 2 goes.
        #expect(windows("android4-design") == [1])
        // Blocked in window 2 of laptop's review.
        #expect(windows("review") == [2])
        // The keeper asks: the window of its agent, where the jump opens.
        #expect(windows("imkr") == [1])
        // Not waiting itself: no windows.
        #expect(windows("site") == [])
    }

    /// The tree with "Needs me": the waiting sessions' windows only.
    @Test func theTreeWithNeedsMeLeavesOutTheWindowsWhereNothingWaits() {
        let rows = treeRows(filtered(waitingState, needsMe).machines, folds: [:], windows: waitingWindows)
        let windows: [String] = rows.compactMap { row in
            guard case .window(let session, let window, _) = row else { return nil }
            return "\(session.name) \(window.number)"
        }
        #expect(windows == ["imkr 1", "android4-design 1", "review 2"])
    }
}

import ImkrCore
import Testing

@testable import Imkr

/// What goes on under a row, with the values of the Android app's SummaryTest
/// (android/app/src/test/.../sessions/SummaryTest.kt).
struct SummaryTests {
    private func agent(_ name: String, _ states: AgentState...) -> Session {
        let panes = states.enumerated().map { i, state in pane(i, "claude", i + 1, name).doing(state, 10) }
        return session(name, panes)
    }

    /// The bee takes the most urgent state among the sessions and counts the
    /// sessions in it, not their agents (src/sidebar.rs `the_bee_takes_the_most_urgent_state_of_the_bees`).
    @Test func theBeeTakesTheMostUrgentStateOfTheSessionsUnderIt() {
        // The cases are in mobile/look/look.txt, which the Android app's SummaryTest reads as well.
        let cases = LookFixture.shared.hives
        #expect(cases.count == 8)
        for (states, want) in cases {
            let sessions = states.enumerated().map { i, states in
                session("s\(i)", states.enumerated().map { j, state in pane(j, "claude", j + 1, "s").doing(state, 10) })
            }
            #expect(hiveOf(sessions) == want, "\(states)")
        }
        #expect(hiveOf([]) == nil)
    }

    @Test func aShutRowKeepsItsQuestionsAndCountsEveryAgent() {
        let asks = session("keeper").with(keeper: true, questions: 2)
        let summary = shutSummary([asks, agent("b", .blocked), agent("c", .background, .working)])
        #expect(summary.questions == 2)
        #expect(summary.agents == [.blocked: 1, .working: 2])
        #expect(summary.hive == Hive(state: .blocked, count: 1))
    }

    @Test func anOpenRowHasTheMarkAloneAndNothingUnderItIsEmpty() {
        let open = openSummary([agent("a", .working).with(questions: 1)])
        #expect(open == Summary(hive: Hive(state: .working, count: 1)))
        #expect(openSummary([]).isEmpty)
        #expect(shutSummary([]).isEmpty)
    }

    /// A keeper, its bee that works, that bee's bee that is blocked and asks,
    /// and a session after them that works.
    private var machine: Machine {
        Machine(
            host: nil, name: "box", problem: nil,
            sessions: [
                agent("keeper", .working).with(keeper: true),
                agent("bee", .working).with(depth: 1),
                agent("bee2", .blocked).with(depth: 2, questions: 1),
                agent("other", .working),
            ],
            closed: [])
    }

    private func hidden(_ folds: [String: Bool]) -> [String: Summary] {
        var hidden: [String: Summary] = [:]
        for row in treeRows([machine], folds: folds) {
            switch row {
            case .machine(let machine, _, _, _, let summary): hidden[machine.name] = summary
            case .session(let session, _, _, _, let summary, _): hidden[session.name] = summary
            default: break
            }
        }
        return hidden
    }

    @Test func aKeepersBeeCountsItsBeesDownToTheDeepestOpenOrShut() {
        #expect(hidden([:])["keeper"] == Summary(hive: Hive(state: .blocked, count: 1)))
        let shut = hidden(["session::keeper": false])["keeper"]
        #expect(
            shut
                == Summary(questions: 1, agents: [.working: 1, .blocked: 1], hive: Hive(state: .blocked, count: 1)))
    }

    @Test func aBeeCountsItsOwnBeeOnlyASessionWithoutBeesShowsNothing() {
        let rows = hidden([:])
        #expect(rows["bee"]?.hive == Hive(state: .blocked, count: 1))
        #expect(rows["bee2"]?.isEmpty == true)
        #expect(rows["other"]?.isEmpty == true)
        #expect(hidden(["session::other": false])["other"]?.isEmpty == true)
    }

    @Test func aMachineShowsItsMarkOnlyWhileShutOfEverySessionOnIt() {
        #expect(hidden([:])["box"]?.isEmpty == true)
        let shut = hidden(["machine:box": false])["box"]
        #expect(shut?.hive == Hive(state: .blocked, count: 1))
        #expect(shut?.questions == 1)
    }

    /// As the sidebar shows how long (src/sidebar.rs `age`).
    @Test func anAgeIsItsLargestWholeUnit() {
        #expect(LookFixture.shared.ages.count == 4)
        for (seconds, text) in LookFixture.shared.ages {
            #expect(age(seconds) == text)
        }
    }
}

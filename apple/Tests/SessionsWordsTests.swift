import ImkrCore
import Testing

@testable import Imkr

/// What the list says where the words depend on the values, as Android's plurals.
struct SessionsWordsTests {
    @Test func theCloseQuestionNamesTheAgents() {
        let design = fixtureState.machines[0].sessions[1]
        #expect(closeSaid(design) == "Every program in it ends, the agent claude too.")
        #expect(closeSaid(session("bare", pane(0, "zsh", 1, "bare"))) == "Every program in it ends.")
        let two = session(
            "two", pane(0, "claude", 1, "a").doing(.working, 1), pane(1, "codex", 2, "a").doing(.idle, 1))
        #expect(closeSaid(two) == "Every program in it ends, the agents claude, codex too.")
    }

    @Test func needsMeSaysHowManyWait() {
        #expect(needsMeSaid(3) == "Needs me: show only what waits for you, 3 sessions")
        #expect(needsMeSaid(1) == "Needs me: show only what waits for you, 1 session")
        #expect(needsMeSaid(0) == "Needs me: show only what waits for you, 0 sessions")
        #expect(needsMeSaid(waitingIn(waitingState).count) == needsMeSaid(3))
    }

    @Test func theLongPressMarksOrTakesTheMarkOff() {
        let imkr = fixtureState.machines[0].sessions[0]
        #expect(laterSaid(imkr) == "Later at the computer")
        let marked = Session(
            host: nil, name: "imkr", dormant: nil, keeper: true, later: LaterMark(at: 0, by: "Pixel"), questions: 0,
            depth: 0, elsewhere: nil, by: nil, dots: [], panes: [])
        #expect(laterSaid(marked) == "Not later any more")
    }
}

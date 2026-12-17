import ImkrCore
import Testing

@testable import Imkr

/// Android's `NOTICE` (app/src/test/.../Fakes.kt): an agent that waits.
let notice = Notice(
    kind: .waiting, machine: "workstation", host: nil, session: "php", pane: 7, window: 2, agent: "claude",
    text: "needs you", id: nil, question: nil)

/// A keeper's question on a machine behind the paired one: its number only.
let questionNotice = Notice(
    kind: .question, machine: "workstation", host: "laptop", session: "keeper", pane: 0, window: 0, agent: "keeper",
    text: "asks F7", id: nil, question: 7)

func with(
    _ notice: Notice, kind: NoticeKind? = nil, host: String?? = nil, pane: UInt64? = nil, text: String? = nil,
    id: UInt64?? = nil, question: UInt32?? = nil
) -> Notice {
    Notice(
        kind: kind ?? notice.kind, machine: notice.machine, host: host ?? notice.host, session: notice.session,
        pane: pane ?? notice.pane, window: notice.window, agent: notice.agent, text: text ?? notice.text,
        id: id ?? notice.id, question: question ?? notice.question)
}

/// Android's NoticesTest, the same values: what a notice looks like and where a tap goes.
struct NoticeShownTests {
    @Test func aWaitingAgentSaysWhoWhereAndOpensItsPane() {
        let shown = shownNotice(notice)
        #expect(shown.kind == .waiting)
        #expect(shown.title == "claude needs you")
        #expect(shown.body == "php on workstation, window 2")
        #expect(shown.subtitle == nil)
        #expect(shown.open == .pane(PaneAddress(host: nil, session: "php", pane: 7, label: "claude in php")))
    }

    @Test func eachKindGoesInItsGroupATestWhereWaitingAgentsDo() {
        let titles = [NoticeKind.waiting, .failed, .account, .done, .test, .question].map(\.title)
        #expect(
            titles == [
                "An agent waits for you", "An agent failed", "An agent's account ran out", "An agent is done",
                "An agent waits for you", "A keeper asks you something",
            ])
        let test = shownNotice(with(notice, kind: .test))
        #expect(test.title == "workstation can reach this phone")
        #expect(test.body == "A test from imkr push test.")
        #expect(test.open == nil)
    }

    @Test func oneNotificationPerPaneANewerOneReplacesIt() {
        let failed = shownNotice(with(notice, kind: .failed, text: "stopped: API error"))
        #expect(failed.title == "claude stopped: API error")
        #expect(failed.id == shownNotice(notice).id)
        #expect(shownNotice(with(notice, pane: 8)).id != failed.id)
        #expect(shownNotice(with(notice, host: "laptop")).id != failed.id)
    }

    @Test func aTapOpensThePaneItNamesAndNothingElseDoes() {
        let shown = shownNotice(with(notice, host: "laptop"))
        let info: [AnyHashable: Any] = tapInfo(shown.open)
        #expect(tapped(info) == shown.open)
        #expect(tapped(info) == .pane(PaneAddress(host: "laptop", session: "php", pane: 7, label: "claude in php")))
        #expect(tapInfo(shownNotice(with(notice, kind: .test)).open).isEmpty)
        #expect(tapped([:]) == nil)
        // Not what a notification of the app carries.
        #expect(tapped(["open": "pane", "session": "php"]) == nil)
        #expect(tapped(["open": "elsewhere", "session": "php", "pane": "7"]) == nil)
    }

    @Test func aKeepersQuestionShowsItsFirstLineAndAllOfItBelowAndTapsIntoIt() {
        let shown = shownNotice(questionNotice, asked: "Delete the old branch?\nOr keep it until Friday?")
        #expect(shown.kind == .question)
        #expect(shown.title == "Keeper keeper asks: Delete the old branch?")
        #expect(shown.subtitle == "F7 on workstation")
        #expect(shown.body == "Delete the old branch?\nOr keep it until Friday?")
        #expect(shown.open == .questions(host: "laptop", session: "keeper", question: 7))
        #expect(tapped(tapInfo(shown.open)) == shown.open)
    }

    @Test func aQuestionThatCannotBeReadIsNamedByItsNumber() {
        let shown = shownNotice(questionNotice)
        #expect(shown.title == "Keeper keeper asks F7")
        #expect(shown.body == "F7 on workstation")
        #expect(shown.subtitle == nil)
        // One notification per question, not per pane.
        #expect(shownNotice(with(questionNotice, question: 8)).id != shown.id)
        #expect(shownNotice(questionNotice, asked: "Delete?").id == shown.id)
        // A tap without a number still opens the board.
        let bare = tapped(["open": "questions", "session": "keeper"])
        #expect(bare == .questions(host: nil, session: "keeper", question: nil))
    }
}

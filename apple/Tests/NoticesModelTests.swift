import Foundation
import ImkrCore
import Testing

@testable import Imkr

/// Android's NoticeStore, LiveTest and NoticesViewModelTest: the choice, the
/// permission asked at the moment it is needed, and the live connection's
/// notices shown as chosen, once.
@MainActor
struct NoticesModelTests {
    private let suite = "imkr.tests.notices.\(UUID().uuidString)"
    let core = FakeCore()
    let notifications = FakeNotifications()

    private var store: DefaultsNoticeStore { DefaultsNoticeStore(suite: suite) }

    private func model(_ choice: NoticeChoice? = NoticeChoice(on: true)) -> NoticesModel {
        if let choice { store.save(choice) }
        return NoticesModel(core: core, store: store, notifications: notifications)
    }

    private func clean() {
        UserDefaults.standard.removePersistentDomain(forName: suite)
    }

    /// Listens while `events` arrive and `done` comes true, then ends the connection.
    private func listen(_ model: NoticesModel, _ events: [LiveEvent], until done: () -> Bool) async -> Bool {
        let listening = Task { await model.listen(paired) }
        for event in events { core.listener.give(event) }
        let came = await eventually { done() }
        core.listener.stop()
        await listening.value
        return came
    }

    @Test func theChoiceStartsOffDoneOffAndIsReadBackAsSaved() {
        defer { clean() }
        #expect(store.load() == NoticeChoice(on: false, kinds: [.waiting, .question, .failed, .account]))
        store.save(NoticeChoice(on: true, kinds: [.done, .failed]))
        #expect(DefaultsNoticeStore(suite: suite).load() == NoticeChoice(on: true, kinds: [.done, .failed]))
    }

    @Test func thePhoneKeepsWhichEventsItShowedTheNewest() {
        defer { clean() }
        let store = store
        #expect(store.firstTime("workstation", id: 1))
        #expect(!store.firstTime("workstation", id: 1))
        #expect(store.firstTime("laptop", id: 1), "another machine's event 1")
        for id in 2...UInt64(rememberedEvents + 1) { _ = store.firstTime("workstation", id: id) }
        #expect(store.firstTime("workstation", id: 1), "forgotten after \(rememberedEvents) newer")
        #expect(!store.firstTime("workstation", id: UInt64(rememberedEvents) + 1))
        #expect(store.after("workstation") == nil)
        store.keepAfter("workstation", id: 1_797_459_962_410)
        #expect(DefaultsNoticeStore(suite: suite).after("workstation") == 1_797_459_962_410)
    }

    @Test func turningOnAsksFirstAndRefusedTheyStayOff() async {
        defer { clean() }
        notifications.now.set(.notAsked)
        notifications.answer.set(false)
        let model = model(nil)
        await model.turn(true)
        #expect(notifications.asked.get == 1)
        #expect(!model.choice.on)
        #expect(model.permission == .refused)
        #expect(!store.load().on)
        // Refused once, iOS does not ask again: the Settings app does.
        await model.turn(true)
        #expect(notifications.asked.get == 1)
        #expect(!model.choice.on)
    }

    @Test func turningOnAllowedIsKeptAndOffAsksNothing() async {
        defer { clean() }
        notifications.now.set(.notAsked)
        let model = model(nil)
        await model.turn(true)
        #expect(notifications.asked.get == 1)
        #expect(model.choice.on)
        #expect(store.load().on)
        await model.turn(false)
        await model.turn(true)
        #expect(notifications.asked.get == 1, "allowed once, not asked again")
        await model.turn(false)
        #expect(!model.choice.on)
        #expect(!store.load().on)
    }

    @Test func aSwitchedKindIsKeptAndTheMachineAskedForIt() async {
        defer { clean() }
        let model = model()
        model.switchKind(.done, on: true)
        model.switchKind(.account, on: false)
        #expect(store.load().kinds == [.waiting, .question, .failed, .done])
        _ = await listen(model, []) { true }
        #expect(core.listened.get.map(\.0) == [[.waiting, .question, .failed, .done]])
    }

    @Test func aNoticeFromTheLiveConnectionIsShownAndWhereItGotToIsKept() async {
        defer { clean() }
        let model = model()
        let came = await listen(
            model, [.connected(at: 41), .notified(notice: with(notice, id: 42)), .lost(reason: "gone", retryInMs: 1)]
        ) { notifications.posted.get.count == 1 }
        #expect(came)
        #expect(notifications.posted.get == [shownNotice(with(notice, id: 42))])
        #expect(store.after(paired.machine) == 42)
        // Back again: from after the last event.
        _ = await listen(model, []) { true }
        #expect(core.listened.get.map(\.1) == [nil, 42])
    }

    @Test func nothingIsListenedForWhileOff() async {
        defer { clean() }
        let model = model(NoticeChoice(on: false))
        // Through the helper: were it to listen, the test ends the connection instead of waiting on it.
        _ = await listen(model, []) { true }
        #expect(core.listened.get.isEmpty)
    }

    @Test func aKindSwitchedOffIsNotShownDoneOffUnlessChosen() async {
        defer { clean() }
        let model = model()
        let came = await listen(model, [.notified(notice: with(notice, kind: .done)), .notified(notice: notice)]) {
            notifications.posted.get.count == 1
        }
        #expect(came)
        #expect(notifications.posted.get.map(\.kind) == [.waiting])
    }

    @Test func anEventThatComesAgainIsShownOnce() async {
        defer { clean() }
        let model = model()
        let again = with(notice, id: 1_765_432_100_000)
        let other = with(notice, id: 1_765_432_100_001)
        // From an imkr before ids: no number to know it by, shown each time. The test last, once all
        // before it were taken.
        let events: [LiveEvent] = [again, again, other, notice, notice, with(notice, kind: .test)].map {
            .notified(notice: $0)
        }
        let came = await listen(model, events) { notifications.posted.get.last?.kind == .test }
        #expect(came)
        #expect(notifications.posted.get.map(\.kind) == [.waiting, .waiting, .waiting, .waiting, .test])
    }

    @Test func aKeepersQuestionIsShownWithItsTextReadFromTheBoard() async {
        defer { clean() }
        let open = BoardQuestion(
            id: 7, text: "Delete the old branch?\nOr keep it until Friday?", from: "bee api-fix", recommend: nil,
            refs: [], open: true, answer: nil, answeredBy: nil, askedAt: 1_765_432_100, answeredAt: nil)
        core.client.boardRead.set(.success(SessionBoard(open: [open], answered: [], answers: [])))
        let model = model()
        let came = await listen(model, [.notified(notice: questionNotice)]) { notifications.posted.get.count == 1 }
        #expect(came)
        #expect(notifications.posted.get.first?.title == "Keeper keeper asks: Delete the old branch?")
        #expect(notifications.posted.get.first?.open == .questions(host: "laptop", session: "keeper", question: 7))
    }

    @Test func aQuestionTheBoardCannotGiveIsNamedByItsNumber() async {
        defer { clean() }
        let model = model()
        let came = await listen(model, [.notified(notice: questionNotice)]) { notifications.posted.get.count == 1 }
        #expect(came)
        #expect(notifications.posted.get.first?.title == "Keeper keeper asks F7")
    }

    @Test func aSwitchedOffQuestionIsNotEvenRead() async {
        defer { clean() }
        let model = model(NoticeChoice(on: true, kinds: [.waiting]))
        let came = await listen(model, [.notified(notice: questionNotice), .notified(notice: notice)]) {
            notifications.posted.get.count == 1
        }
        #expect(came)
        #expect(core.client.boardReads.get == 0)
        #expect(notifications.posted.get.map(\.kind) == [.waiting])
    }

    @Test func leavingEndsTheConnection() async {
        defer { clean() }
        let model = model()
        let listening = Task { await model.listen(paired) }
        #expect(await eventually { core.listened.get.count == 1 })
        listening.cancel()
        await listening.value
        #expect(core.listener.feed.isStopped)
    }
}

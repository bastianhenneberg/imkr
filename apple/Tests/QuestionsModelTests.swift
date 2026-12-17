import ImkrCore
import Testing

@testable import Imkr

/// Android's QuestionsViewModelTest, the same values.
@MainActor
struct QuestionsModelTests {
    let core = FakeCore()

    init() {
        core.client.boardRead.set(.success(board))
    }

    private func read() async -> QuestionsModel {
        let model = QuestionsModel(core: core, paired: paired, host: "laptop", session: "keeper")
        await model.refresh()
        return model
    }

    @Test func readsTheBoardAndOpensAnEntry() async {
        let model = await read()
        #expect(model.board == board)
        model.open(.question(3))
        #expect(model.question == openQuestion)
        model.open(.reply(2))
        #expect(model.reply == keeperReply)
        #expect(model.question == nil)
        model.close()
        #expect(model.opened == nil)
    }

    @Test func anAnswerGoesWordForWordOnceAndTheBoardIsReadAgain() async {
        let model = await read()
        model.open(.question(3))
        let words = "  Keep it; \"until\" Friday,\nthen delete it.  "
        model.draft = words
        let answered = BoardQuestion(
            id: 3, text: longQuestion, from: "bee api-fix", recommend: "Keep it until Friday.", refs: [1],
            open: false, answer: words, answeredBy: nil, askedAt: 1_765_432_100, answeredAt: nil)
        core.client.boardRead.set(
            .success(SessionBoard(open: [], answered: [answered, answeredQuestion], answers: [])))
        let first = Task { await model.answer() }
        let second = Task { await model.answer() }
        await first.value
        await second.value
        #expect(core.client.answered.get.map(\.0) == [3])
        #expect(core.client.answered.get.map(\.1) == [words])
        #expect(model.opened == nil)
        #expect(model.draft == "")
        #expect(model.board?.open.isEmpty == true, "read again")
    }

    @Test func theRecommendationGoesIntoTheDraftNotToTheMachine() async {
        let model = await read()
        model.open(.question(3))
        model.recommend()
        #expect(model.draft == "Keep it until Friday.")
        #expect(core.client.answered.get.isEmpty)
    }

    @Test func answeredMeanwhileTheAnswerIsRefusedAndTheDraftKept() async {
        let model = await read()
        model.open(.question(3))
        model.draft = "Delete it."
        core.client.answering.set(.failure(.Server(status: 409, detail: "F3 was answered meanwhile")))
        let answered = BoardQuestion(
            id: 3, text: longQuestion, from: "bee api-fix", recommend: "Keep it until Friday.", refs: [1],
            open: false, answer: "Keep it.", answeredBy: nil, askedAt: 1_765_432_100, answeredAt: nil)
        core.client.boardRead.set(.success(SessionBoard(open: [], answered: [answered], answers: [])))
        await model.answer()
        #expect((model.sendProblem as? ClientError) == .Server(status: 409, detail: "F3 was answered meanwhile"))
        #expect(model.draft == "Delete it.")
        // Still open, now with the answer that counts, and no field.
        #expect(model.question?.answer == "Keep it.")
        #expect(model.question?.open == false)
        await model.answer()
        #expect(core.client.answered.get.count == 1)
    }

    @Test func nothingIsSentBlankOrForAQuestionThatIsNotOpen() async {
        let model = await read()
        model.open(.question(3))
        model.draft = " \n "
        await model.answer()
        model.open(.question(1))
        model.draft = "Again."
        await model.answer()
        #expect(core.client.answered.get.isEmpty)
    }

    @Test func aMachineThatDoesNotKnowTheDeviceAnyMoreUnpairs() async {
        core.client.boardRead.set(.failure(.NotPaired))
        let model = await read()
        #expect(model.notPaired)
        #expect((model.readProblem as? ClientError) == .NotPaired)
    }

    @Test func aTappedQuestionOpensOnceTheBoardShowsItReadyToAnswer() async {
        let model = QuestionsModel(core: core, paired: paired, host: "laptop", session: "keeper", open: 3)
        #expect(model.opened == nil, "not before the board is read")
        await model.refresh()
        #expect(model.opened == .question(3))
        #expect(model.question == openQuestion)
        // Once: closed, a later read leaves it closed.
        model.close()
        await model.refresh()
        #expect(model.opened == nil)
    }

    @Test func aTappedQuestionGoneFromTheBoardOpensNothing() async {
        let model = QuestionsModel(core: core, paired: paired, host: "laptop", session: "keeper", open: 9)
        await model.refresh()
        #expect(model.opened == nil)
    }

    @Test func aMachineWithoutTheBoardIsTooOld() {
        #expect(
            boardProblemText(ClientError.Server(status: 404, detail: "not found"))
                == "The imkr on this machine is too old for questions: update it there.")
        #expect(boardProblemText(ClientError.TooOld) == ClientError.TooOld.shown)
    }
}

import Foundation
import ImkrCore
import SwiftUI
import Testing

@testable import Imkr

/// Android's AnswersViewModelTest and TextBlocks' texts, the same values.
@MainActor
struct AnswersModelTests {
    let core = FakeCore()

    init() {
        core.client.answersRead.set(.success([releaseAnswer, shortAnswer]))
    }

    private func read() async -> AnswersModel {
        let model = AnswersModel(core: core, paired: paired, host: "laptop", session: "keeper")
        await model.refresh()
        return model
    }

    @Test func readsTheAnswersAndOpensOneWhole() async {
        let model = await read()
        #expect(model.answers == [releaseAnswer, shortAnswer])
        model.open(releaseAnswer)
        #expect(model.opened == releaseAnswer)
        model.close()
        #expect(model.opened == nil)
    }

    @Test func aReplyGoesToExactlyTheAnswerShownOnce() async {
        let model = await read()
        model.open(releaseAnswer)
        model.draft = "Release it.\nThen the iPhone."
        let first = Task { await model.reply() }
        let second = Task { await model.reply() }
        await first.value
        await second.value
        #expect(core.client.replies.get.map(\.0) == ["keeper"])
        #expect(core.client.replies.get.map(\.1) == [12])
        #expect(core.client.replies.get.map(\.2) == ["Release it.\nThen the iPhone."])
        #expect(model.sent)
        #expect(model.draft == "")
    }

    @Test func aReplyThatDoesNotArriveSaysWhyAndStaysInTheField() async {
        let model = await read()
        core.client.replying.set(.failure(.Server(status: 409, detail: "no agent there")))
        model.open(releaseAnswer)
        model.draft = "Release it."
        await model.reply()
        #expect((model.sendProblem as? ClientError) == .Server(status: 409, detail: "no agent there"))
        #expect(model.draft == "Release it.")
        #expect(!model.sent)
    }

    @Test func aDraftStaysForItsAnswerAndNeverGoesToAnother() async {
        let model = await read()
        model.open(releaseAnswer)
        model.draft = "Release it."
        model.close()
        model.open(releaseAnswer)
        #expect(model.draft == "Release it.")
        model.open(shortAnswer)
        #expect(model.draft == "")
    }

    @Test func nothingBlankIsSent() async {
        let model = await read()
        model.open(shortAnswer)
        model.draft = " \n "
        await model.reply()
        #expect(core.client.replies.get.isEmpty)
    }

    @Test func aFailedReadKeepsWhatWasReadAndAForgottenDeviceUnpairs() async {
        let model = await read()
        core.client.answersRead.set(.failure(.NotPaired))
        await model.refresh()
        #expect(model.answers?.count == 2)
        #expect((model.readProblem as? ClientError) == .NotPaired)
        #expect(model.notPaired)
    }

    @Test func theListShowsHowAnAnswerBegins() {
        #expect(
            beginning(of: releaseAnswer.blocks)
                == "Release 0.22 Two of three bees are done. The iPhone app waits for apple/build.sh, see the run. "
                + "• Server and command line are merged and tested on both machines ◦ The docs too")
        #expect(beginning(of: [.rule, .code(text: "a\nb")]) == "a b")
    }

    @Test func aTextKeepsItsLooksAndItsLink() {
        let text = styled([span("plain "), span("bold", bold: true), span("run", link: "https://example.org/run")])
        #expect(String(text.characters) == "plain boldrun")
        let looks = text.runs.map { ($0.inlinePresentationIntent, $0.link?.absoluteString) }
        #expect(looks.map(\.0) == [nil, .stronglyEmphasized, nil])
        #expect(looks.map(\.1) == [nil, nil, "https://example.org/run"])
    }
}

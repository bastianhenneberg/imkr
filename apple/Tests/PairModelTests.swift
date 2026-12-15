import ImkrCore
import Testing

@testable import Imkr

@MainActor
struct PairModelTests {
    let core = FakeCore()
    let store = FakeStore()

    func model() -> PairModel {
        PairModel(core: core, store: store, deviceName: "iPhone")
    }

    @Test func aLinkReadAsksToConfirmIt() {
        let model = model()
        model.linkText = "http://127.0.0.1:4657/pair?code=ABCD-EFGH"
        model.readLink()
        #expect(model.link == link)
        #expect(model.linkProblem == nil)
    }

    @Test(arguments: [
        (PairLinkError.NotAPairLink, PairModel.LinkProblem.notAPairLink),
        (.MissingCode, .missingCode),
        (.BadCertificate, .badCertificate),
    ])
    func aTextThatIsNoLinkSaysWhy(error: PairLinkError, problem: PairModel.LinkProblem) {
        core.parsed.set(.failure(error))
        let model = model()
        model.linkText = "https://example.com/"
        model.readLink()
        #expect(model.link == nil)
        #expect(model.linkProblem == problem)
        model.linkText = "http://"
        #expect(model.linkProblem == nil, "editing the text clears what was wrong with it")
    }

    @Test func confirmingPairsStoresAndMovesOn() async {
        let model = model()
        model.scanned("http://127.0.0.1:4657/pair?code=ABCD-EFGH")
        model.deviceName = "  my phone \n"
        await model.confirm()
        #expect(core.pairedAs.get == ["my phone"], "the name goes trimmed")
        #expect(store.stored.get == paired, "stored before the app moves on")
        #expect(model.paired == paired)
        #expect(model.link == nil && model.linkText.isEmpty, "the code does not stay on screen")
        #expect(!model.pairing)
    }

    @Test func aRefusedCodeIsShownAndNothingStored() async {
        core.pairing.set(.failure(.WrongCode(detail: "unknown or expired code")))
        let model = model()
        model.scanned("http://127.0.0.1:4657/pair?code=WRONG")
        await model.confirm()
        #expect(model.paired == nil)
        #expect(store.stored.get == nil)
        #expect(model.link == link, "the link stays, to try again")
        #expect(model.problem?.contains("unknown or expired code") == true)
    }

    @Test func aPairingTheStoreRefusesIsNoPairing() async {
        store.failure.set(KeychainError(status: -25308))
        let model = model()
        model.scanned("http://127.0.0.1:4657/pair?code=ABCD-EFGH")
        await model.confirm()
        #expect(model.paired == nil, "a pairing not kept would be lost at the next launch")
        #expect(model.problem != nil)
    }

    @Test func goingToTheBackgroundForgetsTheCode() {
        let model = model()
        model.scanned("http://127.0.0.1:4657/pair?code=ABCD-EFGH")
        model.forgetCode()
        #expect(model.link == nil)
        #expect(model.linkText.isEmpty)
    }
}

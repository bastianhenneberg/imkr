import ImkrCore
import Testing

@testable import Imkr

@MainActor
struct AppModelTests {
    let store = FakeStore()

    @Test func withoutAPairingItAsksForOne() async {
        let app = AppModel(core: FakeCore(), store: store)
        await app.load()
        #expect(app.phase == .unpaired)
    }

    @Test func aStoredPairingOpensTheSessions() async {
        store.stored.set(paired)
        let app = AppModel(core: FakeCore(), store: store)
        await app.load()
        #expect(app.phase == .paired(paired))
    }

    @Test func anUnreadableStoreSaysSo() async {
        store.failure.set(KeychainError(status: -25293))
        let app = AppModel(core: FakeCore(), store: store)
        await app.load()
        guard case .failed(let words) = app.phase else {
            Issue.record("phase \(app.phase)")
            return
        }
        #expect(words.contains("Keychain"))
    }

    @Test func forgettingEmptiesTheStoreAndAsksAgain() async {
        store.stored.set(paired)
        let drafts = FakeDraftStore()
        drafts.save(paneDraftKey(paired, address), "half a thought")
        let talks = FakeTalkChoice()
        talks.save(address, true)
        let app = AppModel(core: FakeCore(), store: store, drafts: drafts, talks: talks)
        await app.load()
        let asked = NewSession(host: nil, dir: "~/site", name: nil, starts: .shell, message: nil)
        _ = app.launches.begin(asked, machine: "workstation", client: FakeClient())
        await app.forget()
        #expect(app.launches.all.isEmpty)
        #expect(store.stored.get == nil)
        #expect(drafts.stored.get.isEmpty, "no draft kept for the machine left")
        #expect(talks.stored.get.isEmpty, "nor which of its panes show the conversation")
        #expect(app.phase == .unpaired)
    }

    /// A machine that forgot the device sends it to the pairing screen, which says why; pairing ends it.
    @Test func aRevokedDevicePairsAgainToldWhy() async {
        store.stored.set(paired)
        let app = AppModel(core: FakeCore(), store: store)
        await app.load()
        await app.forget(reason: .revoked)
        #expect(app.phase == .unpaired)
        #expect(app.pairAgain == .revoked)
        app.didPair(paired)
        #expect(app.pairAgain == nil)
        await app.forget()
        #expect(app.pairAgain == nil, "unpaired by hand: nothing to explain")
    }

    @Test func aTappedNotificationIsHeldUntilTheListOpensIt() {
        let app = AppModel(core: FakeCore(), store: store)
        #expect(app.tapped == nil)
        let open = NoticeOpen.questions(host: nil, session: "keep", question: 1)
        app.open(open)
        #expect(app.tapped == open)
        app.didOpen()
        #expect(app.tapped == nil)
    }
}

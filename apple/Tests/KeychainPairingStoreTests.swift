import ImkrCore
import Testing

@testable import Imkr

/// The real Keychain of the simulator the tests run in.
@Suite(.serialized)
struct KeychainPairingStoreTests {
    let store = KeychainPairingStore()

    @Test func keepsOnePairingAndForgetsIt() throws {
        try store.forget()
        #expect(try store.load() == nil)
        try store.save(paired)
        #expect(try store.load() == paired)
        let again = Paired(token: "u", name: "iPhone-2", machine: "m", host: "h", port: 1, fingerprint: nil)
        try store.save(again)
        #expect(try store.load() == again, "a new pairing replaces the old one")
        try store.forget()
        #expect(try store.load() == nil)
    }
}

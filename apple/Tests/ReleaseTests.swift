import Testing

@testable import Imkr

/// Android's ReleaseTest and ShellQuotedTest, the same values.
struct ReleaseTests {
    @Test func aNewerMachineOffersItsRelease() {
        #expect(updateFor(app: "0.21.155", machine: "0.21.156") == Release(major: 0, minor: 21, patch: 156))
        #expect(updateFor(app: "0.21.155", machine: "0.22.0") == Release(major: 0, minor: 22, patch: 0))
        #expect(updateFor(app: "0.21.155", machine: "1.0.0") == Release(major: 1, minor: 0, patch: 0))
    }

    @Test func numbersCompareAsNumbersNotAsText() {
        #expect(updateFor(app: "0.21.9", machine: "0.21.10") == Release(major: 0, minor: 21, patch: 10))
        #expect(updateFor(app: "0.21.10", machine: "0.21.9") == nil)
    }

    @Test func theSameOrAnOlderMachineOffersNothing() {
        for machine in ["0.21.155", "0.21.154", "0.20.999"] {
            #expect(updateFor(app: "0.21.155", machine: machine) == nil, "\(machine)")
        }
        #expect(updateFor(app: "1.0.0", machine: "0.99.99") == nil)
    }

    @Test func whatCannotBeReadOffersNothing() {
        let unreadable = [
            "", "0.21", "0.21.156.1", "v0.21.156", "0.21.156-rc1", " 0.21.156", "0.21.x", "0.021.156",
            "0.21.9999999999",
        ]
        for machine in unreadable {
            #expect(updateFor(app: "0.21.155", machine: machine) == nil, "\(machine)")
        }
        #expect(updateFor(app: "dev", machine: "0.21.156") == nil)
    }

    @Test func theLinkIsTheReleasesPage() {
        #expect(
            Release(major: 0, minor: 21, patch: 156).page?.absoluteString
                == "https://github.com/bastianhenneberg/imkr/releases/tag/v0.21.156")
    }

    @Test func plainNamesStayAsTheyAre() {
        #expect(shellQuoted("Pixel-2") == "Pixel-2")
    }

    @Test func anythingElseIsOneSingleQuotedWord() {
        #expect(shellQuoted("Pixel 8") == "'Pixel 8'")
        #expect(shellQuoted("a$b \"c\"") == "'a$b \"c\"'")
        #expect(shellQuoted("Bastian's phone") == "'Bastian'\\''s phone'")
        #expect(shellQuoted("") == "''")
    }
}

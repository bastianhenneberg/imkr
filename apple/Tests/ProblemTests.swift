import ImkrCore
import Testing

@testable import Imkr

struct ProblemTests {
    @Test func theCoresErrorsSayWhatToDo() {
        #expect(
            ClientError.Unreachable(host: "100.97.97.130", port: 4658, reason: "timed out").shown
                == "Cannot reach 100.97.97.130, port 4658: timed out.")
        #expect(ClientError.WrongCertificate(host: "h").shown.contains("imkr remote rotate-cert"))
        #expect(ClientError.Server(status: 409, detail: "busy").shown == "The machine said: busy (HTTP 409).")
    }

    @Test func anyOtherErrorIsABug() {
        #expect(problemText(KeychainError(status: -1)).contains("This is a bug in imkr."))
        #expect(problemText(ClientError.NotPaired) == ClientError.NotPaired.shown)
    }
}

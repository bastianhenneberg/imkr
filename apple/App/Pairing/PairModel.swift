import Foundation
import ImkrCore
import Observation

/// Pairs the device: a link pasted or scanned, read by the core, confirmed,
/// then `pair`; the pairing is stored before the app moves on (Android:
/// pairing/PairViewModel.kt).
@MainActor
@Observable
final class PairModel {
    /// Why a pasted or scanned text is no pairing link.
    enum LinkProblem: Equatable {
        case notAPairLink, missingCode, badCertificate
    }

    /// What was pasted, while it is not yet read.
    var linkText = "" {
        didSet { linkProblem = nil }
    }
    private(set) var linkProblem: LinkProblem?
    /// The link read: the screen asks to confirm it.
    private(set) var link: PairLink?
    var deviceName: String
    private(set) var pairing = false
    private(set) var problem: String?
    /// Paired and stored: the app moves on.
    private(set) var paired: Paired?

    private let core: any Core
    private let store: any PairingStore

    init(core: any Core, store: any PairingStore, deviceName: String) {
        self.core = core
        self.store = store
        self.deviceName = deviceName
    }

    /// Reads the pasted link; on success the screen asks to confirm it.
    func readLink() {
        do {
            link = try core.parsePairLink(linkText)
            problem = nil
        } catch PairLinkError.NotAPairLink {
            linkProblem = .notAPairLink
        } catch PairLinkError.MissingCode {
            linkProblem = .missingCode
        } catch PairLinkError.BadCertificate {
            linkProblem = .badCertificate
        } catch {
            problem = problemText(error)
        }
    }

    /// A QR code was read: its text is the link.
    func scanned(_ text: String) {
        linkText = text
        readLink()
    }

    /// The camera could not scan: the link can still be pasted.
    func scanFailed() {
        problem = String(localized: "The camera cannot scan now: paste the link instead.")
    }

    /// Back from the confirmation to the link.
    func editLink() {
        link = nil
        problem = nil
    }

    func confirm() async {
        guard let link, !pairing else { return }
        let name = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        pairing = true
        problem = nil
        defer { pairing = false }
        do {
            paired = try await Blocking.run { [core, store] in
                let paired = try core.pair(link, deviceName: name)
                try store.save(paired)
                return paired
            }
            linkText = ""
            self.link = nil
        } catch {
            problem = problemText(error)
        }
    }

    /// The app went to the background: the code in the link is a secret and
    /// does not stay on screen. A pairing under way finishes.
    func forgetCode() {
        guard !pairing else { return }
        linkText = ""
        link = nil
    }
}

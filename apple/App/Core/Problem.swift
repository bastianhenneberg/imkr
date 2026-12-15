import Foundation
import ImkrCore

extension ClientError {
    /// What a screen says about it.
    var shown: String {
        switch self {
        case .NotPaired:
            String(localized: "This device is not paired with the machine (any more): pair it again.")
        case .WrongCode(let detail):
            String(localized: "The code was not accepted: \(detail). Run imkr remote pair again for a new one.")
        case .NameRefused(let detail):
            detail
        case .NotInVpn(let host):
            String(
                localized: """
                    \(host) is neither this device nor inside a VPN (Tailscale or NetBird). \
                    Without one, the app does not connect.
                    """)
        case .WrongCertificate(let host):
            String(
                localized: """
                    \(host) is not the machine this device was paired with: it did not show the certificate \
                    from the pairing. If the machine got a new one (imkr remote rotate-cert), pair again; \
                    if not, someone may be in between.
                    """)
        case .Unreachable(let host, let port, let reason):
            // As text: a number would be grouped by the locale ("4,658").
            String(localized: "Cannot reach \(host), port \(String(port)): \(reason).")
        case .Server(let status, let detail):
            String(localized: "The machine said: \(detail) (HTTP \(String(status))).")
        case .Recording(let detail):
            detail
        case .TooOld:
            String(localized: "The imkr on the machine is too old for this: update it there.")
        }
    }
}

/// What a call into the core raised, in words for a screen: the core's own
/// errors as it names them, anything else (a Rust panic arrives as an
/// internal error) as the bug it is.
func problemText(_ error: any Error) -> String {
    switch error {
    case let error as ClientError:
        error.shown
    default:
        String(localized: "The app's core failed: \(String(describing: error)). This is a bug in imkr.")
    }
}

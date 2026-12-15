import Foundation
import ImkrCore

/// A pairing as bytes, for the Keychain.
enum PairingCodec {
    /// Bumped when the layout changes: a layout not known here reads as none.
    static let version = 1

    private struct Stored: Codable {
        let version: Int
        let token: String
        let name: String
        let machine: String
        let host: String
        let port: UInt16
        let fingerprint: String?
    }

    static func encode(_ paired: Paired) throws -> Data {
        try JSONEncoder().encode(
            Stored(
                version: version, token: paired.token, name: paired.name, machine: paired.machine,
                host: paired.host, port: paired.port, fingerprint: paired.fingerprint))
    }

    /// The pairing in `data`, nil if it is none of a layout known here.
    static func decode(_ data: Data) -> Paired? {
        guard let stored = try? JSONDecoder().decode(Stored.self, from: data), stored.version == version else {
            return nil
        }
        return Paired(
            token: stored.token, name: stored.name, machine: stored.machine, host: stored.host,
            port: stored.port, fingerprint: stored.fingerprint)
    }
}

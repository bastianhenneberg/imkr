import Foundation
import ImkrCore
import Testing

@testable import Imkr

struct PairingCodecTests {
    @Test func aPairingComesBackAsItWent() throws {
        #expect(PairingCodec.decode(try PairingCodec.encode(paired)) == paired)
        let plain = Paired(token: "t", name: "iPhone", machine: "m", host: "100.64.0.1", port: 4657, fingerprint: nil)
        #expect(PairingCodec.decode(try PairingCodec.encode(plain)) == plain)
    }

    @Test func whatIsNoPairingOfThisLayoutReadsAsNone() throws {
        #expect(PairingCodec.decode(Data("garbage".utf8)) == nil)
        var other = try #require(
            try JSONSerialization.jsonObject(with: PairingCodec.encode(paired)) as? [String: Any])
        other["version"] = PairingCodec.version + 1
        #expect(PairingCodec.decode(try JSONSerialization.data(withJSONObject: other)) == nil)
    }
}

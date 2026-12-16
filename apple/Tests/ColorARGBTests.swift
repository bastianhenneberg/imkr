import SwiftUI
import Testing

@testable import Imkr

struct ColorARGBTests {
    @Test func aColourIsAlphaRedGreenBlue() {
        let resolved = Color(argb: 0x8000_FF00).resolve(in: EnvironmentValues())
        #expect(resolved.red == 0)
        #expect(resolved.green == 1)
        #expect(resolved.blue == 0)
        #expect(abs(Double(resolved.opacity) - 128.0 / 255) < 0.001)
    }
}

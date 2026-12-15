import Foundation
import ImkrCore
import SwiftUI
import Testing

@testable import Imkr

struct PaneTextTests {
    @Test func spansAreUTF16RangesAsTheCoreCountsThem() {
        // The emoji is two UTF-16 units: "red" starts at 2, not at 1.
        let screen = paneScreen(
            "😀red\nplain",
            spans: [
                PaneSpan(
                    start: 2, end: 5, color: 0xFFFF_0000, background: nil, bold: true, italic: false, underline: true)
            ])
        let text = PaneText.attributed(screen, fontSize: 13)
        let styled = text.runs.filter { $0.swiftUI.foregroundColor != nil }
        #expect(styled.count == 1)
        guard let run = styled.first else { return }
        #expect(String(text[run.range].characters) == "red")
        #expect(run.swiftUI.foregroundColor == Color(argb: 0xFFFF_0000))
        #expect(run.swiftUI.underlineStyle == .single)
        #expect(run.swiftUI.font != nil, "bold comes as a font of its own")
        #expect(String(text.characters) == "😀red\nplain", "the text stays as it came")
    }

    @Test func aColourIsAlphaRedGreenBlue() {
        let resolved = Color(argb: 0x8000_FF00).resolve(in: EnvironmentValues())
        #expect(resolved.red == 0)
        #expect(resolved.green == 1)
        #expect(resolved.blue == 0)
        #expect(abs(Double(resolved.opacity) - 128.0 / 255) < 0.001)
    }

    @Test func aSpanOutsideTheTextIsLeftOut() {
        let screen = paneScreen(
            "ab",
            spans: [
                PaneSpan(
                    start: 1, end: 9, color: 0xFF00_00FF, background: nil, bold: false, italic: false, underline: false)
            ])
        let text = PaneText.attributed(screen, fontSize: 13)
        #expect(text.runs.allSatisfy { $0.swiftUI.foregroundColor == nil })
    }
}

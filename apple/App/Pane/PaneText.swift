import Foundation
import ImkrCore
import SwiftUI

/// A pane's screen as styled text: the core gives its looks as UTF-16
/// ranges with ARGB colours, as Swift's NSRange counts.
enum PaneText {
    static func attributed(_ screen: PaneScreen, fontSize: Double) -> AttributedString {
        var text = AttributedString(screen.text)
        for span in screen.spans where span.end > span.start {
            let utf16 = NSRange(location: Int(span.start), length: Int(span.end - span.start))
            guard let range = Range(utf16, in: text) else { continue }
            if let color = span.color {
                text[range].swiftUI.foregroundColor = Color(argb: color)
            }
            if let background = span.background {
                text[range].swiftUI.backgroundColor = Color(argb: background)
            }
            if span.bold || span.italic {
                var font = Font.system(size: fontSize, design: .monospaced)
                if span.bold { font = font.bold() }
                if span.italic { font = font.italic() }
                text[range].swiftUI.font = font
            }
            if span.underline {
                text[range].swiftUI.underlineStyle = .single
            }
        }
        return text
    }
}

extension Color {
    /// A colour as the core gives it: alpha, red, green, blue, a byte each.
    init(argb: UInt32) {
        func byte(_ shift: UInt32) -> Double { Double((argb >> shift) & 0xFF) / 255 }
        self.init(.sRGB, red: byte(16), green: byte(8), blue: byte(0), opacity: byte(24))
    }
}

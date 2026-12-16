import SwiftUI

/// A colour as numbers: red, green, blue a byte each, and how opaque. The
/// tests compare these with the values the Android app uses.
struct RGB: Hashable, Sendable {
    let red: UInt8
    let green: UInt8
    let blue: UInt8
    var alpha: Double = 1

    init(_ hex: UInt32, alpha: Double = 1) {
        red = UInt8((hex >> 16) & 0xFF)
        green = UInt8((hex >> 8) & 0xFF)
        blue = UInt8(hex & 0xFF)
        self.alpha = alpha
    }

    func opacity(_ alpha: Double) -> RGB {
        RGB((UInt32(red) << 16) | (UInt32(green) << 8) | UInt32(blue), alpha: alpha)
    }

    var color: Color {
        Color(.sRGB, red: Double(red) / 255, green: Double(green) / 255, blue: Double(blue) / 255, opacity: alpha)
    }

    var uiColor: UIColor {
        UIColor(red: Double(red) / 255, green: Double(green) / 255, blue: Double(blue) / 255, alpha: alpha)
    }
}

/// imkr's built-in theme `imkr` ("honey on the terminal's own colours",
/// `HONEY` in src/theme.rs), as the Android app has it (android/.../ui/Honey.kt):
/// where it gives RGB, these are its values; where it names one of the
/// terminal's own colours, they are One Dark's.
enum Honey {
    /// `accent`, and `warning` (working agents).
    static let accent = RGB(0xFABE00)
    /// `keeper`: a keeper's hive and name and the bee before a bee's name.
    static let keeper = accent
    /// `warning` dim, as a terminal draws it: agents waiting for a job in the background.
    static let accentDim = accent.opacity(0.55)
    /// `on_accent`: black.
    static let onAccent = RGB(0x000000)
    /// `danger` (`LightRed`): blocked agents.
    static let danger = RGB(0xE06C75)
    /// `success` (`LightGreen`): idle and finished agents.
    static let success = RGB(0x98C379)
    static let blue = RGB(0x61AFEF)
    /// Machines.
    static let cyan = RGB(0x56B6C2)
    /// Failed agents.
    static let magenta = RGB(0xC678DD)
    static let orange = RGB(0xE8914A)
    /// `muted` (`Gray`): hints, directories, times, what does not run.
    static let muted = RGB(0x8B929E)
    /// `subtle` (`DarkGray`): outlines.
    static let subtle = RGB(0x3E4451)
    /// The terminal's own background and text.
    static let background = RGB(0x1E2127)
    static let surface = RGB(0x282C34)
    static let text = RGB(0xDCDFE4)

    /// The colour of window `n`, as the Android app keeps it: window 6 shares the keeper's honey.
    static func window(_ n: Int) -> RGB {
        let palette = [blue, magenta, cyan, success, orange, accent]
        return palette[(max(n, 1) - 1) % palette.count]
    }
}

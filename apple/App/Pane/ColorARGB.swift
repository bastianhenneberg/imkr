import SwiftUI

extension Color {
    /// A colour as the core gives it: alpha, red, green, blue, a byte each.
    init(argb: UInt32) {
        func byte(_ shift: UInt32) -> Double { Double((argb >> shift) & 0xFF) / 255 }
        self.init(.sRGB, red: byte(16), green: byte(8), blue: byte(0), opacity: byte(24))
    }
}

import ImkrCore
import SwiftUI

/// A glyph and how it is drawn.
struct Look: Hashable, Sendable {
    let glyph: String
    let color: RGB
    let bold: Bool
}

/// How imkr's TUI marks things, as the Android app draws them
/// (android/.../ui/Glyphs.kt, which names where in imkr each comes from).
enum Glyphs {
    /// A session that is stopped or closed (src/sidebar.rs, the session's marker).
    static let dormant = "◌"
    /// A group that is open or shut.
    static let open = "▾"
    static let shut = "▸"
    /// Nerd Fonts' `md-bee` (src/sidebar.rs `Icons::bee`), drawn in the symbols font.
    static let bee = scalar(0xF0FA1)
    /// Unpairing, as the Android app's settings show it (`md-link_off`).
    static let unpair = scalar(0xF0338)
    /// Notifications on and off, as the Android app's settings show them
    /// (`md-bell_outline`, `md-bell_off_outline`).
    static let notices = scalar(0xF009C)
    static let noticesOff = scalar(0xF0A91)
    /// A keeper's session (`md-hexagon_multiple_outline`).
    static let keeper = scalar(0xF10F2)
    /// A session of its own (`md-console`).
    static let session = scalar(0xF018D)
    /// A window (`md-application_outline`).
    static let window = scalar(0xF0614)
    /// A shell (`md-console_line`).
    static let shell = scalar(0xF07B7)
    /// Open questions (`md-comment_question`).
    static let questions = scalar(0xF0817)
    /// Marked for later (`md-clock_outline`).
    static let later = scalar(0xF0150)
    /// The machine this device is paired with, and those it reaches.
    static let home = "⌂"
    static let away = "⇄"

    /// A working agent's mark, animated: the glyphs Claude Code's spinner
    /// draws, there and back (src/pane.rs `starts_status`).
    static let spinner = ["✢", "✶", "✻", "✽", "✻", "✶", "✢", "·"]
    /// How long a spinner frame shows, in milliseconds.
    static let spinnerFrameMs: Int64 = 120

    /// The spinner frame at `elapsedMs` since it started.
    static func spinnerFrame(_ elapsedMs: Int64) -> Int {
        Int((elapsedMs / spinnerFrameMs) % Int64(spinner.count))
    }

    /// The glyph of `state` (src/agent.rs `AgentState::symbol`) and its style (src/sidebar.rs `state_style`).
    static func look(_ state: AgentState) -> Look {
        switch state {
        case .working: Look(glyph: spinner[0], color: Honey.accent, bold: false)
        case .background: Look(glyph: "◔", color: Honey.accentDim, bold: false)
        case .blocked: Look(glyph: "◆", color: Honey.danger, bold: true)
        case .idle: Look(glyph: "✓", color: Honey.success, bold: false)
        case .done: Look(glyph: "✦", color: Honey.success, bold: true)
        case .failed: Look(glyph: "✗", color: Honey.magenta, bold: true)
        }
    }

    /// The colour of `state` where it marks more than one agent: idle ones grey (src/sidebar.rs `hive_style`).
    static func stateColor(_ state: AgentState) -> RGB {
        state == .idle ? Honey.muted : look(state).color
    }

    /// An agent's dot after its session's name (src/sidebar.rs `dots_in`): its
    /// window's number in a circle, in its state's style; idle ones dim.
    static func dot(_ state: AgentState, window: Int) -> Look {
        // `md-numeric_N_circle`, each followed by its outline, hence two apart.
        let glyph = (1...maxCircled).contains(window) ? scalar(numericCircle + 2 * UInt32(window - 1)) : "●\(window)"
        if state == .idle {
            return Look(glyph: glyph, color: Honey.muted, bold: false)
        }
        let look = look(state)
        return Look(glyph: glyph, color: look.color, bold: look.bold)
    }

    private static let numericCircle: UInt32 = 0xF0CA0
    private static let maxCircled = 9

    private static func scalar(_ value: UInt32) -> String {
        Unicode.Scalar(value).map { String(Character($0)) } ?? ""
    }
}

/// The fonts the app bundles (apple/App/Fonts, licences beside them), as the Android app does.
enum Fonts {
    /// Nerd Fonts' symbols: no font of the phone has them.
    static let symbols = "SymbolsNFM"
    /// The pane's text.
    static let terminal = "Adwaita-Mono"
    static let terminalBold = "Adwaita-Mono-Bold"

    /// Whether `scalar` is in a private use area, where Nerd Fonts put their icons.
    static func privateUse(_ scalar: Unicode.Scalar) -> Bool {
        let value = scalar.value
        return (0xE000...0xF8FF).contains(value) || (0xF0000...0xFFFFD).contains(value)
            || (0x100000...0x10FFFD).contains(value)
    }
}

extension AttributedString {
    /// `text` with its Nerd Font icons in the symbols font at `size`: no other font has them.
    static func withSymbols(_ text: String, size: Double) -> AttributedString {
        var result = AttributedString()
        var run = ""
        var inIcon = false
        func flush() {
            guard !run.isEmpty else { return }
            var part = AttributedString(run)
            if inIcon {
                part.font = .custom(Fonts.symbols, fixedSize: size)
            }
            result += part
            run = ""
        }
        for scalar in text.unicodeScalars {
            let icon = Fonts.privateUse(scalar)
            if icon != inIcon {
                flush()
                inIcon = icon
            }
            run.unicodeScalars.append(scalar)
        }
        flush()
        return result
    }
}

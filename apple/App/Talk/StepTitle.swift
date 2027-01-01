import ImkrCore
import SwiftUI

/// `✓ Bash  Run the tests`.
struct StepTitle: View {
    let step: TalkStep

    var body: some View {
        Text(title)
            .foregroundStyle(Honey.text.color)
            .accessibilityLabel(Text(verbatim: "\(step.tool) \(step.title)"))
            .accessibilityValue(Text(stepLook(step.state).word))
    }

    private var title: AttributedString {
        let look = stepLook(step.state)
        var glyph = AttributedString("\(look.glyph) ")
        glyph.foregroundColor = look.color.color
        glyph.inlinePresentationIntent = .stronglyEmphasized
        var tool = AttributedString(step.tool)
        tool.inlinePresentationIntent = .stronglyEmphasized
        return glyph + tool + AttributedString(step.title.isEmpty ? "" : "  \(step.title)")
    }
}

/// How a step's state looks, and what it is called.
func stepLook(_ state: StepState) -> (glyph: String, color: RGB, word: String) {
    switch state {
    case .running: ("✻", Honey.accent, String(localized: "running"))
    case .done: ("✓", Honey.success, String(localized: "done"))
    case .failed: ("✗", Honey.magenta, String(localized: "failed"))
    case .refused: ("⊘", Honey.danger, String(localized: "not allowed"))
    case .stopped: ("■", Honey.muted, String(localized: "stopped"))
    }
}

/// How long `step` took, where that says something.
func took(_ step: TalkStep) -> String? {
    guard let seconds = step.seconds, seconds > 0 else { return nil }
    return seconds < 60
        ? String(localized: "\(String(seconds)) s")
        : String(localized: "\(String(seconds / 60)) min \(String(seconds % 60)) s")
}

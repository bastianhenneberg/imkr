import ImkrCore
import SwiftUI

/// What the agent did between its words: one line, a tap shows each step. A
/// single step shows at once.
struct TalkSteps: View {
    let steps: [TalkStep]
    let files: UInt32
    let added: UInt32
    let removed: UInt32
    let failed: UInt32
    @Binding var unfolded: Bool
    let onOpen: (UInt64) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if steps.count > 1 {
                Button {
                    unfolded.toggle()
                } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(line).foregroundStyle(Honey.muted.color)
                        // While it is at it: what it does.
                        if let last = steps.last, last.state == .running, !unfolded {
                            StepTitle(step: last)
                        }
                    }
                    .font(.subheadline)
                    .multilineTextAlignment(.leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityValue(unfolded ? Text("Unfolded") : Text("Folded"))
                .accessibilityHint(unfolded ? Text("Fold away") : Text("Open"))
                .accessibilityIdentifier("talk.steps")
            }
            if unfolded || steps.count == 1 {
                ForEach(steps, id: \.id) { step in
                    TalkStepRow(step: step) { onOpen(step.order) }
                }
            }
        }
        .background(Honey.surface.color, in: .rect(cornerRadius: 8))
    }

    private var line: AttributedString {
        stepsLine(
            steps: steps.count, files: Int(files), added: Int(added), removed: Int(removed),
            failed: Int(failed))
    }
}

/// `12 steps · 3 files +84 −12 · 1 failed`.
func stepsLine(steps: Int, files: Int, added: Int, removed: Int, failed: Int) -> AttributedString {
    var line = AttributedString(
        steps == 1 ? String(localized: "1 step") : String(localized: "\(String(steps)) steps"))
    if files > 0 {
        let changed = files == 1 ? String(localized: "1 file") : String(localized: "\(String(files)) files")
        line += AttributedString(" · \(changed) \(linesChanged(added, removed))")
    }
    if failed > 0 {
        var words = AttributedString(String(localized: "\(String(failed)) failed"))
        words.foregroundColor = Honey.magenta.color
        line += AttributedString(" · ") + words
    }
    return line
}

/// `+84 −12`.
func linesChanged(_ added: Int, _ removed: Int) -> String {
    "+\(added) \u{2212}\(removed)"
}

/// One step: how it went, its tool and what for; a tap shows all of it.
private struct TalkStepRow: View {
    let step: TalkStep
    let onOpen: () -> Void

    var body: some View {
        Button(action: onOpen) {
            HStack(spacing: 8) {
                StepTitle(step: step)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if let took = took(step) {
                    Text(took).font(.caption.weight(.medium)).foregroundStyle(Honey.muted.color)
                }
            }
            .font(.subheadline)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("talk.step.\(step.order)")
    }
}

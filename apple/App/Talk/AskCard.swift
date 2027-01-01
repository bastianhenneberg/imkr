import ImkrCore
import SwiftUI

/// What the agent waits for the person to say, whole: the command it wants to
/// run, its plan, or its question with the options. It is answered in the
/// terminal (Android: talk/AskCard.kt).
struct AskCard: View {
    let asks: TalkAsk
    let onTerminal: () -> Void

    var body: some View {
        WaitsCard(title: title, onTerminal: onTerminal) {
            // A command without a description is its own title.
            if !asks.title.isEmpty && asks.title != asks.input {
                Text(asks.title)
            }
            if !asks.input.isEmpty {
                Text(leftToRight(asks.input))
                    .font(.callout.monospaced())
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Honey.surface.color, in: .rect(cornerRadius: 8))
                    .accessibilityIdentifier("talk.command")
            }
            if !asks.plan.isEmpty {
                TextBlocksView(blocks: asks.plan)
            }
            ForEach(asks.questions.indices, id: \.self) { at in
                AskQuestion(question: asks.questions[at])
            }
            if asks.cut > 0 {
                Text(
                    asks.cut == 1
                        ? "At least 1 more character is not shown here: read all of it in the terminal before you answer."
                        : """
                        At least \(String(asks.cut)) more characters are not shown here: \
                        read all of it in the terminal before you answer.
                        """
                )
                .foregroundStyle(Honey.danger.color)
            }
        }
    }

    private var title: String {
        switch asks.kind {
        case .permission: String(localized: "May it use \(asks.tool)?")
        case .plan: String(localized: "Is this plan good?")
        case .question: String(localized: "It asks you")
        }
    }
}

/// A question and its options, numbered as the terminal numbers them.
private struct AskQuestion: View {
    let question: TalkQuestion

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(question.text)
            if question.many {
                Text("More than one can be chosen.").font(.caption.weight(.medium)).foregroundStyle(Honey.muted.color)
            }
            ForEach(question.options.indices, id: \.self) { at in
                let option = question.options[at]
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: "\(at + 1). \(option.label)").bold()
                    if !option.text.isEmpty {
                        Text(option.text)
                            .font(.subheadline)
                            .foregroundStyle(Honey.muted.color)
                            .padding(.leading, 18)
                    }
                }
            }
        }
    }
}

/// `text` with each line read from left to right, whatever letters it begins
/// with: in a command each character stands where it stands in the terminal.
func leftToRight(_ text: String) -> String {
    text.split(separator: "\n", omittingEmptySubsequences: false).map { "\u{200E}\($0)" }.joined(separator: "\n")
}

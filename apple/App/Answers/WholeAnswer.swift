import ImkrCore
import SwiftUI

/// One answer whole, under the question it answers, the reply's field below.
struct WholeAnswer: View {
    @Bindable var model: AnswersModel
    let answer: KeeperAnswer
    let onClose: () -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let question = answer.question {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Your question:")
                            .font(.footnote)
                            .foregroundStyle(Honey.accent.color)
                        Text(question)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
                    .background(Honey.subtle.color, in: .rect(cornerRadius: 12))
                }
                TextBlocksView(blocks: answer.blocks)
            }
            .foregroundStyle(Honey.text.color)
            .textSelection(.enabled)
            .padding(16)
        }
        .accessibilityIdentifier("answers.whole")
        .scrollDismissesKeyboard(.interactively)
        .background(Honey.background.color)
        .safeAreaInset(edge: .bottom) { reply }
        .navigationTitle(answerTitle(answer))
        .navigationBarTitleDisplayMode(.inline)
        .imkrBar()
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Close", action: onClose)
                    .accessibilityIdentifier("answers.close")
            }
        }
    }

    /// Where the person replies to this answer, and whether it reached the keeper.
    private var reply: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let problem = model.sendProblem {
                Text(problemText(problem))
                    .foregroundStyle(Honey.danger.color)
                    .accessibilityIdentifier("answers.sendProblem")
            }
            if model.sent {
                Text("Sent. What the keeper answers comes as a new entry.")
                    .foregroundStyle(Honey.success.color)
                    .accessibilityIdentifier("answers.sent")
            }
            HStack(alignment: .bottom, spacing: 8) {
                TextField("Reply to A\(String(answer.id))", text: $model.draft, axis: .vertical)
                    .lineLimit(1...6)
                    .padding(10)
                    .background(Honey.background.color, in: .rect(cornerRadius: 12))
                    .disabled(model.sending)
                    .accessibilityIdentifier("answers.field")
                Button("Send", systemImage: "arrow.up.circle.fill") {
                    Task { await model.reply() }
                }
                .labelStyle(.iconOnly)
                .font(.title)
                .frame(minWidth: 44, minHeight: 44)
                .disabled(!model.canReply)
                .accessibilityIdentifier("answers.send")
            }
        }
        .padding(12)
        .background(Honey.surface.color)
    }
}

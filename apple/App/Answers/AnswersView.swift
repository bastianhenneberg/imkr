import ImkrCore
import SwiftUI

/// A keeper's answers with their model, which lives as long as the screen.
struct AnswersView: View {
    @State private var model: AnswersModel
    let onNotPaired: () -> Void

    init(app: AppModel, paired: Paired, host: String?, session: String) {
        _model = State(initialValue: AnswersModel(core: app.core, paired: paired, host: host, session: session))
        onNotPaired = { Task { await app.forget(reason: .revoked) } }
    }

    var body: some View {
        AnswersContent(model: model)
            .task { await model.refresh() }
            .onChange(of: model.notPaired) { _, gone in
                if gone { onNotPaired() }
            }
    }
}

/// What a keeper answered the person: the answers, the newest first, each
/// with the question it answers; a tapped one whole in a sheet, with a field
/// to reply to exactly that one (Android: answers/AnswersScreen.kt).
struct AnswersContent: View {
    let model: AnswersModel
    @State private var whole = false

    var body: some View {
        List {
            if let problem = model.readProblem {
                Text(problemText(problem))
                    .foregroundStyle(Honey.danger.color)
                    .accessibilityIdentifier("answers.problem")
            }
            if let answers = model.answers {
                if answers.isEmpty {
                    Text(
                        """
                        Nothing here yet. From now on, what you ask this keeper and what it answers is kept \
                        here, without the bees' messages.
                        """
                    )
                    .foregroundStyle(Honey.muted.color)
                    .accessibilityIdentifier("answers.none")
                }
                ForEach(answers, id: \.id) { answer in
                    Button {
                        model.open(answer)
                        whole = true
                    } label: {
                        AnswerRow(answer: answer)
                    }
                    .accessibilityIdentifier("answers.A\(answer.id)")
                }
                .listRowBackground(Color.clear)
            }
        }
        .listStyle(.plain)
        .accessibilityIdentifier("answers.list")
        .scrollContentBackground(.hidden)
        .background(Honey.background.color)
        .refreshable { await model.refresh() }
        .overlay {
            if model.answers == nil && model.readProblem == nil {
                ProgressView().tint(Honey.accent.color)
            }
        }
        .navigationTitle("Answers of \(model.session)")
        .navigationBarTitleDisplayMode(.inline)
        .imkrBar()
        .sheet(isPresented: $whole, onDismiss: model.close) {
            if let answer = model.opened {
                NavigationStack {
                    WholeAnswer(model: model, answer: answer) { whole = false }
                }
                .privacyCover()
            }
        }
    }
}

/// An answer in the list: when, what was asked, how the answer begins.
private struct AnswerRow: View {
    let answer: KeeperAnswer

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(answerTitle(answer))
                .font(.footnote)
                .foregroundStyle(Honey.muted.color)
            if let question = answer.question {
                Text(question.replacing("\n", with: " "))
                    .bold()
                    .lineLimit(2)
                    .foregroundStyle(Honey.text.color)
            }
            Text(beginning(of: answer.blocks))
                .lineLimit(2)
                .foregroundStyle(Honey.muted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }
}

/// An answer's number and when it was given.
func answerTitle(_ answer: KeeperAnswer) -> String {
    let at = Date(timeIntervalSince1970: TimeInterval(answer.at)).formatted(date: .numeric, time: .shortened)
    return "A\(String(answer.id)) · \(at)"
}

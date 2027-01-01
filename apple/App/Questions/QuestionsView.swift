import ImkrCore
import SwiftUI

/// A keeper's question board: its open questions, your last answers and its
/// last answers, one row each; a tapped row opens whole in a sheet, where an
/// open question is answered (Android: questions/QuestionsScreen.kt).
struct QuestionsView: View {
    @State private var model: QuestionsModel
    let onNotPaired: () -> Void

    init(app: AppModel, paired: Paired, host: String?, session: String, open: UInt32? = nil) {
        _model = State(
            initialValue: QuestionsModel(core: app.core, paired: paired, host: host, session: session, open: open))
        onNotPaired = { Task { await app.forget(reason: .revoked) } }
    }

    var body: some View {
        QuestionsContent(model: model)
            .task { await model.refresh() }
            .onChange(of: model.notPaired) { _, gone in
                if gone { onNotPaired() }
            }
    }
}

/// The board's list and its sheet, from the model.
struct QuestionsContent: View {
    @Bindable var model: QuestionsModel

    var body: some View {
        List {
            if let problem = model.readProblem {
                Text(boardProblemText(problem))
                    .foregroundStyle(Honey.danger.color)
                    .accessibilityIdentifier("questions.problem")
            }
            if let board = model.board {
                Section("Open") {
                    if board.open.isEmpty {
                        Text("No open questions.").foregroundStyle(Honey.muted.color)
                    }
                    ForEach(board.open, id: \.id) { question in
                        line("F\(question.id)", [question.from, question.text]) { model.open(.question(question.id)) }
                    }
                }
                if !board.answered.isEmpty {
                    Section("Your answers") {
                        ForEach(board.answered, id: \.id) { question in
                            line("F\(question.id)", [question.text, question.answer.map { "→ \($0)" }]) {
                                model.open(.question(question.id))
                            }
                        }
                    }
                }
                if !board.answers.isEmpty {
                    Section("The keeper's answers") {
                        ForEach(board.answers, id: \.id) { reply in
                            line("A\(reply.id)", [reply.question, "→ \(reply.text)"]) { model.open(.reply(reply.id)) }
                        }
                    }
                }
            }
        }
        .accessibilityIdentifier("questions.list")
        .scrollContentBackground(.hidden)
        .background(Honey.background.color)
        .refreshable { await model.refresh() }
        .overlay {
            if model.board == nil && model.readProblem == nil {
                ProgressView().tint(Honey.accent.color)
            }
        }
        .navigationTitle("Questions of \(model.session)")
        .navigationBarTitleDisplayMode(.inline)
        .imkrBar()
        .sheet(item: $model.opened, onDismiss: model.close) { entry in
            NavigationStack {
                switch entry {
                case .question:
                    if let question = model.question { QuestionSheet(model: model, question: question) }
                case .reply:
                    if let reply = model.reply { ReplySheet(reply: reply, onClose: model.close) }
                }
            }
            .presentationDetents([.medium, .large])
            .privacyCover()
        }
    }

    /// One entry on exactly one row: its number, then the rest cut to the width.
    private func line(_ number: String, _ rest: [String?], onTap: @escaping () -> Void) -> some View {
        Button(action: onTap) {
            Text(number + "  " + rest.compactMap(\.self).map { $0.replacing("\n", with: " ") }.joined(separator: " · "))
                .lineLimit(1)
                .truncationMode(.tail)
                .foregroundStyle(Honey.text.color)
        }
        .accessibilityIdentifier("questions.\(number)")
    }
}

/// A question whole; an open one with the answer field under it.
private struct QuestionSheet: View {
    @Bindable var model: QuestionsModel
    let question: BoardQuestion

    var body: some View {
        Form {
            Section {
                Text(asked).font(.footnote).foregroundStyle(Honey.muted.color)
                Text(question.text)
                if !question.refs.isEmpty {
                    Text("About \(question.refs.map { "F\($0)" }.joined(separator: ", "))")
                }
                if let recommend = question.recommend {
                    Text("Recommended: \(recommend)")
                }
                if let answer = question.answer {
                    let at = question.answeredAt.map(time) ?? ""
                    Group {
                        if let by = question.answeredBy {
                            Text("Your answer (\(at), from \(by)):")
                        } else {
                            Text("Your answer (\(at)):")
                        }
                    }
                    .bold()
                    Text(answer)
                }
            }
            if question.open {
                Section {
                    TextField("Your answer", text: $model.draft, axis: .vertical)
                        .lineLimit(2...8)
                        .disabled(model.sending)
                        .accessibilityIdentifier("questions.field")
                    if question.recommend != nil {
                        Button("Take the recommendation", action: model.recommend)
                            .disabled(model.sending)
                    }
                }
            }
            if let problem = model.sendProblem {
                Text(boardProblemText(problem)).foregroundStyle(Honey.danger.color)
            }
        }
        .scrollContentBackground(.hidden)
        .background(Honey.surface.color)
        .navigationTitle("F\(String(question.id)) · \(status)")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Close", action: model.close)
            }
            if question.open {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Send") { Task { await model.answer() } }
                        .disabled(model.sending || model.draft.allSatisfy(\.isWhitespace))
                        .accessibilityIdentifier("questions.send")
                }
            }
        }
    }

    private var status: String {
        if question.open { return String(localized: "open") }
        return question.answer != nil ? String(localized: "answered") : String(localized: "taken off the board")
    }

    private var asked: String {
        let at = time(question.askedAt)
        return question.from.map { String(localized: "From \($0), asked \(at)") } ?? String(localized: "Asked \(at)")
    }
}

/// One of the keeper's answers whole: read only.
private struct ReplySheet: View {
    let reply: KeeperAnswer
    let onClose: () -> Void

    var body: some View {
        Form {
            if let question = reply.question {
                Section("Your question:") { Text(question) }
            }
            Section("The keeper's answer:") { Text(reply.text) }
        }
        .scrollContentBackground(.hidden)
        .background(Honey.surface.color)
        .navigationTitle("A\(String(reply.id)) · \(time(reply.at))")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Close", action: onClose)
            }
        }
    }
}

/// `seconds` since 1970 as the phone shows a date and time, short.
private func time(_ seconds: UInt64) -> String {
    Date(timeIntervalSince1970: TimeInterval(seconds)).formatted(date: .numeric, time: .shortened)
}

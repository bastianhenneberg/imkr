import ImkrCore
import SwiftUI

/// A new session (Android: start/NewSessionScreen.kt): the machine, what it
/// runs, a name and a first message for the agent, both optional, and the
/// folder, browsed from the home; Start at the bottom.
struct NewSessionView: View {
    @Bindable var model: NewSessionModel

    var body: some View {
        List {
            Section("Machine") {
                ChipRow(
                    choices: model.machines.map { ($0.name, $0.host == model.host) },
                    disabled: model.starting
                ) { i in
                    let host = model.machines[i].host
                    Task { await model.choose(host) }
                }
            }
            Section {
                Picker("Starts", selection: $model.starts) {
                    Text("Agent").tag(SessionStarts.agent)
                    Text("Shell").tag(SessionStarts.shell)
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("start.starts")
                TextField("Name (optional)", text: $model.name, prompt: Text(model.folderName))
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .disabled(model.starting)
                    .accessibilityIdentifier("start.name")
                if model.starts == .agent {
                    TextField("First message to the agent (optional)", text: $model.message, axis: .vertical)
                        .lineLimit(2...6)
                        .disabled(model.starting)
                        .accessibilityIdentifier("start.message")
                }
            }
            Section("Folder") {
                HStack {
                    Text(model.dir)
                        .lineLimit(1)
                        .truncationMode(.head)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityIdentifier("start.dir")
                    Button("Up") { Task { await model.up() } }
                        .disabled(!model.canGoUp || model.starting)
                        .buttonStyle(.borderless)
                    Button("Home") { Task { await model.goHome() } }
                        .disabled(model.dir == NewSessionModel.home || model.starting)
                        .buttonStyle(.borderless)
                }
                folders
            }
        }
        .scrollContentBackground(.hidden)
        .background(Honey.background.color)
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .bottom) { startBar }
        .navigationTitle("New session")
        .navigationBarTitleDisplayMode(.inline)
        .imkrBar()
    }

    /// The folders in the one shown, while they are read, or why they cannot be.
    @ViewBuilder
    private var folders: some View {
        if let problem = model.foldersProblem {
            Text(problemText(problem)).foregroundStyle(Honey.danger.color)
        } else if let folders = model.folders {
            if folders.isEmpty {
                Text("No folders in here.").foregroundStyle(Honey.muted.color)
            }
            ForEach(folders, id: \.self) { folder in
                Button {
                    Task { await model.into(folder) }
                } label: {
                    Label(folder, systemImage: "folder")
                        .lineLimit(1)
                        .foregroundStyle(Honey.text.color)
                }
                .disabled(model.starting)
                .accessibilityIdentifier("start.folder.\(folder)")
            }
        } else {
            ProgressView().tint(Honey.accent.color)
        }
    }

    /// Start, in the folder shown; while the machine starts it, what it waits for; why it did not.
    private var startBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let problem = model.problem {
                Text(problemText(problem))
                    .foregroundStyle(Honey.danger.color)
                    .accessibilityIdentifier("start.problem")
            }
            if model.starting {
                Text(
                    model.starts == .agent
                        ? "Starting: the machine waits until the agent is ready." : "Starting…"
                )
                .font(.footnote)
                .foregroundStyle(Honey.text.color)
            }
            Button {
                Task { await model.start() }
            } label: {
                Text("Start in \(model.dir)").lineLimit(1).frame(maxWidth: .infinity)
            }
            .buttonStyle(FilledButton())
            .disabled(model.starting || model.foldersProblem != nil || model.machines.isEmpty)
            .accessibilityIdentifier("start.start")
        }
        .padding(16)
        .background(Honey.background.color)
    }
}

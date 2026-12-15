import ImkrCore
import SwiftUI

/// The key bar and the input line under a pane.
struct InputBar: View {
    @Bindable var model: PaneModel

    var body: some View {
        VStack(spacing: 6) {
            ScrollView(.horizontal) {
                HStack(spacing: 6) {
                    ForEach(KeyButton.all, id: \.label) { button in
                        Button(button.label) {
                            Task { await model.type(button.key) }
                        }
                        .buttonStyle(.bordered)
                        .font(.callout.monospaced())
                        .accessibilityLabel(button.spoken)
                    }
                }
            }
            .scrollIndicators(.hidden)
            HStack {
                TextField("Type into the pane", text: $model.draft)
                    .textFieldStyle(.roundedBorder)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.send)
                    .onSubmit(send)
                    .accessibilityIdentifier("pane.input")
                Button("Send", systemImage: "paperplane.fill", action: send)
                    .labelStyle(.iconOnly)
                    .disabled(model.draft.isEmpty || model.sending)
                    .accessibilityIdentifier("pane.send")
            }
        }
        .padding(8)
        .background(.bar)
    }

    private func send() {
        Task { await model.send() }
    }
}

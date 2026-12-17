import ImkrCore
import SwiftUI

/// On or off, a switch per kind, and what the iPhone allows (Android:
/// notify/NoticesDialog.kt; where Android asks to let its connection run in
/// the background, the iPhone says it cannot).
struct NoticesView: View {
    let model: NoticesModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Toggle(
                        "Notify me",
                        isOn: Binding(get: { model.choice.on }, set: { on in Task { await model.turn(on) } })
                    )
                    .accessibilityIdentifier("notices.on")
                    ForEach(switchedKinds, id: \.self) { kind in
                        Toggle(
                            kind.title,
                            isOn: Binding(
                                get: { model.choice.kinds.contains(kind) },
                                set: { model.switchKind(kind, on: $0) })
                        )
                        .disabled(!model.choice.on)
                        .accessibilityIdentifier("notices.\(kind.key)")
                    }
                } footer: {
                    Text(
                        """
                        The iPhone lets imkr notify you only while the app is open, and for a few seconds \
                        after you leave it. For notifications while it is closed, the machine can send them \
                        to the ntfy app: see “Notifications on the iPhone” in imkr’s phone guide.
                        """
                    )
                    .accessibilityIdentifier("notices.only_open")
                }
                if model.permission == .refused {
                    Section {
                        Button("Open the iPhone’s Settings") {
                            if let url = URL(string: UIApplication.openNotificationSettingsURLString) {
                                openURL(url)
                            }
                        }
                        .accessibilityIdentifier("notices.settings")
                    } footer: {
                        Text("Notifications for imkr are off in the iPhone’s Settings: allow them there.")
                            .accessibilityIdentifier("notices.refused")
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(Honey.surface.color)
            .navigationTitle("Notifications")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                        .accessibilityIdentifier("notices.close")
                }
            }
        }
        .task(id: scenePhase) { await model.recheck() }
    }
}

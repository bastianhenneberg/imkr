import SwiftUI

/// What the settings show: the paired `machine`, the name it lists this
/// phone under (`device`) and the app's `version`. All known already: nothing
/// is asked of the machine (Android: settings/SettingsScreen.kt).
struct SettingsFacts: Hashable, Sendable {
    let machine: String
    let device: String
    let version: String
}

/// The app's settings, one row each: notifications, the list's answers
/// button, the symbols' legend;
/// unpairing set apart below them, as what cannot be undone here; under it
/// the app's version and the pairing.
struct SettingsView: View {
    let facts: SettingsFacts
    let notices: NoticesModel
    let onUnpair: () -> Void
    @State private var asking = false
    @State private var legend = false
    @State private var notifying = false
    @AppStorage(AnswersButton.key) private var answersButton = true

    var body: some View {
        List {
            Section {
                Button {
                    notifying = true
                } label: {
                    SettingsRow(
                        title: String(localized: "Notifications"),
                        detail: notices.choice.on ? String(localized: "On") : String(localized: "Off")
                    ) {
                        SymbolText(
                            glyph: notices.choice.on ? Glyphs.notices : Glyphs.noticesOff, color: Honey.text,
                            size: 20)
                    }
                }
                .accessibilityIdentifier("settings.notices")
                Toggle(isOn: $answersButton) {
                    SettingsRow(
                        title: String(localized: "Answers button"),
                        detail: String(
                            localized: """
                                A speech bubble behind every keeper's name. Without it, the answers are in the menu \
                                of its panes.
                                """)
                    ) {
                        Image(systemName: "text.bubble").foregroundStyle(Honey.text.color)
                    }
                }
                .tint(Honey.accent.color)
                .accessibilityIdentifier("settings.answers")
                Button {
                    legend = true
                } label: {
                    SettingsRow(
                        title: String(localized: "Symbols"),
                        detail: String(localized: "What the session list's signs and colours mean")
                    ) {
                        SymbolText(glyph: Glyphs.questions, color: Honey.text, size: 20)
                    }
                }
                .accessibilityIdentifier("settings.legend")
            }
            Section {
                Button {
                    asking = true
                } label: {
                    SettingsRow(
                        title: String(localized: "Unpair from \(facts.machine)"),
                        detail: String(localized: "This phone no longer reaches the machine until it is paired again"),
                        tone: Honey.danger
                    ) {
                        SymbolText(glyph: Glyphs.unpair, color: Honey.danger, size: 20)
                    }
                }
                .accessibilityIdentifier("settings.unpair")
                .alert(String(localized: "Unpair from \(facts.machine)?"), isPresented: $asking) {
                    Button("Unpair", role: .destructive, action: onUnpair)
                        .accessibilityIdentifier("unpair.confirm")
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text(
                        """
                        This phone forgets the pairing and its key. The machine keeps listing this device as \
                        “\(facts.device)” until you run there: imkr remote forget \(shellQuoted(facts.device))
                        """)
                }
            } footer: {
                VStack(alignment: .leading, spacing: 2) {
                    Text("imkr app \(facts.version)")
                    Text("Paired with \(facts.machine) as “\(facts.device)”")
                }
                .font(.footnote)
                .foregroundStyle(Honey.muted.color)
                .padding(.top, 8)
            }
        }
        .scrollContentBackground(.hidden)
        .background(Honey.background.color)
        .navigationTitle("Settings")
        .navigationBarTitleDisplayMode(.inline)
        .imkrBar()
        .sheet(isPresented: $notifying) {
            // Whole: what the iPhone allows stands under the switches.
            NoticesView(model: notices)
        }
        .sheet(isPresented: $legend) {
            NavigationStack {
                ScrollView {
                    SymbolsLegend().padding(16)
                }
                .background(Honey.surface.color)
                .navigationTitle("Symbols")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Close") { legend = false }
                            .accessibilityIdentifier("legend.close")
                    }
                }
            }
            .presentationDetents([.medium, .large])
        }
    }
}

/// A settings row as Android's list item: its symbol, its title, and a line under it.
private struct SettingsRow<Symbol: View>: View {
    let title: String
    let detail: String
    var tone = Honey.text
    @ViewBuilder let symbol: () -> Symbol

    var body: some View {
        HStack(spacing: 16) {
            symbol().frame(width: 24)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).foregroundStyle(tone.color)
                Text(detail).font(.subheadline).foregroundStyle(Honey.muted.color)
            }
        }
        .contentShape(Rectangle())
    }
}

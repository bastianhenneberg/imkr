import ImkrCore
import SwiftUI

/// Pairing, as the Android app lays it out (pairing/PairScreen.kt): the link
/// `imkr remote pair` shows, pasted or scanned, then a confirmation that names
/// the machine, its certificate and this device.
struct PairView: View {
    @Bindable var model: PairModel
    /// Why the device pairs again, if it does.
    var reason: AppModel.PairAgain?
    @State private var scanning = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Pair with a machine")
                    .font(.largeTitle)
                    .foregroundStyle(Honey.text.color)
                if reason == .revoked {
                    Text("The machine does not know this device any more: pair it again.")
                        .foregroundStyle(Honey.danger.color)
                        .accessibilityIdentifier("pair.reason")
                }
                if let link = model.link {
                    confirmation(of: link)
                } else {
                    linkEntry
                }
                if let problem = model.problem {
                    Text(problem)
                        .foregroundStyle(Honey.danger.color)
                        .accessibilityIdentifier("pair.problem")
                }
            }
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(Honey.background.color)
        .sheet(isPresented: $scanning) {
            QRScannerView(
                found: { text in
                    scanning = false
                    model.scanned(text)
                },
                failed: {
                    scanning = false
                    model.scanFailed()
                }
            )
            .ignoresSafeArea()
        }
    }

    @ViewBuilder
    private var linkEntry: some View {
        Text("On the machine, run “imkr remote pair” and scan its QR code, or paste the link it shows here.")
            .foregroundStyle(Honey.text.color)
        OutlinedField(label: "Pairing link", problem: model.linkProblem.map { words(for: $0) }) {
            // The code is a secret: nothing the keyboard learns.
            TextField("", text: $model.linkText, prompt: Text("http://…/pair?code=…"))
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
                .submitLabel(.next)
                .onSubmit(model.readLink)
                .accessibilityIdentifier("pair.link")
        }
        if let linkProblem = model.linkProblem {
            Text(words(for: linkProblem))
                .font(.footnote)
                .foregroundStyle(Honey.danger.color)
                .accessibilityIdentifier("pair.linkProblem")
        }
        Button(action: model.readLink) {
            Text("Continue").frame(maxWidth: .infinity)
        }
        .buttonStyle(FilledButton())
        .disabled(model.linkText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        .accessibilityIdentifier("pair.read")
        if QRScannerView.canScan {
            Button {
                scanning = true
            } label: {
                Label("Scan QR code", systemImage: "qrcode.viewfinder").frame(maxWidth: .infinity)
            }
            .buttonStyle(OutlinedButton())
        }
    }

    @ViewBuilder
    private func confirmation(of link: PairLink) -> some View {
        // As text: a number would be grouped by the locale ("4,658").
        Text("Pair with the machine at \(link.host), port \(String(link.port))?")
            .foregroundStyle(Honey.text.color)
        if let fingerprint = link.fingerprint {
            VStack(alignment: .leading, spacing: 4) {
                Text("Certificate (SHA-256), as imkr remote pair printed it:")
                    .font(.footnote)
                    .foregroundStyle(Honey.muted.color)
                Text(shown(fingerprint))
                    .font(.caption.monospaced())
                    .foregroundStyle(Honey.text.color)
                    .textSelection(.enabled)
            }
        } else {
            Text("No certificate: plain HTTP, only to this device or inside a VPN.")
                .font(.footnote)
                .foregroundStyle(Honey.muted.color)
        }
        OutlinedField(label: "Name for this phone", problem: nil) {
            TextField("", text: $model.deviceName)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .textContentType(nil)
                .disabled(model.pairing)
                .accessibilityIdentifier("pair.name")
        }
        Text("The machine lists this phone under this name: the phone's, not the machine's.")
            .font(.footnote)
            .foregroundStyle(Honey.muted.color)
        HStack(spacing: 12) {
            Button("Other link", action: model.editLink)
                .buttonStyle(OutlinedButton())
                .disabled(model.pairing)
            Button {
                Task { await model.confirm() }
            } label: {
                if model.pairing {
                    ProgressView().tint(Honey.onAccent.color)
                } else {
                    Text("Pair")
                }
            }
            .buttonStyle(FilledButton())
            .disabled(model.pairing || model.deviceName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            .accessibilityIdentifier("pair.confirm")
        }
    }

    private func words(for problem: PairModel.LinkProblem) -> String {
        switch problem {
        case .notAPairLink: String(localized: "This is not an imkr pairing link.")
        case .missingCode: String(localized: "The pairing link has no code.")
        case .badCertificate:
            String(localized: "The pairing link's certificate part is damaged: scan or copy it again.")
        }
    }

    /// As `imkr remote pair` prints it: upper case, in pairs joined by colons.
    private func shown(_ fingerprint: String) -> String {
        var pairs: [Substring] = []
        var rest = fingerprint.uppercased()[...]
        while !rest.isEmpty {
            pairs.append(rest.prefix(2))
            rest = rest.dropFirst(2)
        }
        return pairs.joined(separator: ":")
    }
}

/// A field with its label above and an outline, red while `problem` says what is wrong.
private struct OutlinedField<Field: View>: View {
    let label: LocalizedStringKey
    let problem: String?
    @ViewBuilder let field: Field

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label)
                .font(.footnote)
                .foregroundStyle((problem == nil ? Honey.muted : Honey.danger).color)
            field
                .foregroundStyle(Honey.text.color)
                .padding(.horizontal, 14)
                .padding(.vertical, 14)
                .overlay(
                    RoundedRectangle(cornerRadius: 6)
                        .strokeBorder((problem == nil ? Honey.muted : Honey.danger).color, lineWidth: 1))
        }
    }
}

/// Android's filled button: honey, its text black, rounded ends.
struct FilledButton: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.medium))
            .padding(.horizontal, 24)
            .frame(minHeight: 44)
            .foregroundStyle((enabled ? Honey.onAccent : Honey.muted).color)
            .background(Capsule().fill(enabled ? Honey.accent.color : Honey.subtle.color))
            .opacity(configuration.isPressed ? 0.8 : 1)
    }
}

/// Android's outlined button: an outline, its text in honey.
struct OutlinedButton: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.medium))
            .padding(.horizontal, 24)
            .frame(minHeight: 44)
            .foregroundStyle((enabled ? Honey.accent : Honey.muted).color)
            .overlay(Capsule().strokeBorder(Honey.muted.color, lineWidth: 1))
            .contentShape(Capsule())
            .opacity(configuration.isPressed ? 0.6 : 1)
    }
}

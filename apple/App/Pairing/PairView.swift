import ImkrCore
import SwiftUI

/// Pairing: the link `imkr remote pair` shows, scanned or pasted, then a
/// confirmation that names the machine and its certificate.
struct PairView: View {
    @Bindable var model: PairModel
    @State private var scanning = false

    var body: some View {
        NavigationStack {
            Form {
                if let link = model.link {
                    confirmation(of: link)
                } else {
                    linkSection
                }
                if let problem = model.problem {
                    Section {
                        Text(problem)
                            .foregroundStyle(.red)
                            .accessibilityIdentifier("pair.problem")
                    }
                }
            }
            .navigationTitle("Pair with a machine")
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
    }

    private var linkSection: some View {
        Section {
            TextField("http://…/pair?code=…", text: $model.linkText, axis: .vertical)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
                .accessibilityIdentifier("pair.link")
            Button("Read link", action: model.readLink)
                .disabled(model.linkText.isEmpty)
                .accessibilityIdentifier("pair.read")
            if QRScannerView.canScan {
                Button("Scan QR code", systemImage: "qrcode.viewfinder") {
                    scanning = true
                }
            }
            if let linkProblem = model.linkProblem {
                Text(words(for: linkProblem))
                    .foregroundStyle(.red)
                    .accessibilityIdentifier("pair.linkProblem")
            }
        } header: {
            Text("Pairing link")
        } footer: {
            Text("On your machine, run imkr remote pair: scan its QR code, or paste the link it prints.")
        }
    }

    private func confirmation(of link: PairLink) -> some View {
        Section {
            LabeledContent("Machine", value: "\(link.host):\(link.port)")
            if let fingerprint = link.fingerprint {
                LabeledContent("Certificate (SHA-256)") {
                    Text(shown(fingerprint))
                        .font(.caption.monospaced())
                        .multilineTextAlignment(.trailing)
                }
            } else {
                Text("No certificate: plain HTTP, only to this device or inside a VPN.")
                    .foregroundStyle(.secondary)
            }
            TextField("This device's name", text: $model.deviceName)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .accessibilityIdentifier("pair.name")
            Button {
                Task { await model.confirm() }
            } label: {
                if model.pairing {
                    ProgressView()
                } else {
                    Text("Pair")
                }
            }
            .disabled(model.pairing)
            .accessibilityIdentifier("pair.confirm")
            Button("Other link", role: .cancel, action: model.editLink)
                .disabled(model.pairing)
        } header: {
            Text("Pair with this machine?")
        } footer: {
            Text("The certificate must match what imkr remote pair printed.")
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

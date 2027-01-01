import SwiftUI
import UIKit

extension View {
    /// Links in here ask before they open: an agent wrote them, and a link's
    /// text can say anything. The whole address shows first (Android:
    /// ui/Links.kt).
    func askingLinks() -> some View {
        modifier(AskingLinks())
    }
}

private struct AskingLinks: ViewModifier {
    @State private var asked: URL?
    /// What opens it: the one from outside, not the one set here.
    @Environment(\.openURL) private var openURL

    func body(content: Content) -> some View {
        content
            .environment(
                \.openURL,
                OpenURLAction { url in
                    asked = url
                    return .handled
                }
            )
            .alert(
                "Open this link?", isPresented: Binding(get: { asked != nil }, set: { if !$0 { asked = nil } }),
                presenting: asked
            ) { url in
                Button("Open") { openURL(url) }
                Button("Copy") { UIPasteboard.general.string = url.absoluteString }
                Button("Cancel", role: .cancel) {}
            } message: { url in
                Text(verbatim: url.absoluteString)
            }
    }
}

import ImkrCore
import SwiftUI
import UIKit

/// Typing straight into the pane: the keyboard opens, and every key goes on at
/// once, through `onTyped`, instead of into a draft (Android: pane/Direct.kt).
/// iOS's own way for a view that takes keys and keeps no text: UIKeyInput,
/// whose keyboard sends each insertion and each Backspace, also on nothing.
/// The keyboard is asked for no suggestions and no corrections: nothing it
/// would compose is typed twice.
struct DirectField: UIViewRepresentable {
    let onTyped: ([Typed]) -> Void

    func makeUIView(context: Context) -> KeysView {
        let view = KeysView()
        view.onTyped = onTyped
        view.isAccessibilityElement = true
        view.accessibilityIdentifier = "pane.direct"
        view.accessibilityLabel = String(localized: "Keys go straight to the pane")
        view.accessibilityTraits = .allowsDirectInteraction
        // The keyboard comes up as the field shows.
        Task { @MainActor in view.becomeFirstResponder() }
        return view
    }

    func updateUIView(_ view: KeysView, context: Context) {
        view.onTyped = onTyped
    }

    static func dismantleUIView(_ view: KeysView, coordinator: ()) {
        view.resignFirstResponder()
    }

    /// The view the keyboard types into.
    final class KeysView: UIView, UIKeyInput {
        var onTyped: ([Typed]) -> Void = { _ in }

        override var canBecomeFirstResponder: Bool { true }

        // Something to delete always: the keyboard sends every Backspace on.
        var hasText: Bool { true }

        func insertText(_ text: String) {
            onTyped(Typed.inserted(text))
        }

        func deleteBackward() {
            onTyped([.keys([.backspace])])
        }

        // Commands, not prose: no corrections, capitals, suggestions or smart punctuation.
        var autocorrectionType = UITextAutocorrectionType.no
        var autocapitalizationType = UITextAutocapitalizationType.none
        var spellCheckingType = UITextSpellCheckingType.no
        var smartQuotesType = UITextSmartQuotesType.no
        var smartDashesType = UITextSmartDashesType.no
        var smartInsertDeleteType = UITextSmartInsertDeleteType.no
        var inlinePredictionType = UITextInlinePredictionType.no

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
            // A tap brings the keyboard back after it was folded away.
            becomeFirstResponder()
        }
    }
}

import ImkrCore
import SwiftUI
import UIKit

/// What the notepad asks for.
struct NotesActions {
    /// Adds the draft as a note.
    var add: () -> Void = {}
    /// Hands note `index` to the agent.
    var send: (Int) -> Void = { _ in }
    /// Removes note `index`.
    var remove: (Int) -> Void = { _ in }
}

/// What the notepad shows, from plain values.
struct NotesState {
    var notes: [PaneNote]?
    var busy = false
    /// Why the latest read or edit failed, in words.
    var problem: String?
    /// The machine is too old for the notepad: it takes no note either.
    var tooOld = false
}

/// The pane's notepad, in a sheet over it from the notes button in its bar:
/// the notes `Ctrl+B t` keeps at the computer, those handed over struck
/// through, why something failed, and the field for a new note. The sheet is
/// as high as what it shows (Android: pane/Notepad.kt).
struct NotepadView: View {
    let state: NotesState
    @Binding var draft: String
    var actions = NotesActions()
    @State private var height: CGFloat = 300

    var body: some View {
        ScrollView {
            content
                .onGeometryChange(for: CGFloat.self, of: \.size.height) { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .presentationDetents([.height(height)])
        .presentationDragIndicator(.visible)
        .presentationBackground(Honey.surface.color)
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Notes for the agent")
                .font(.headline)
                .foregroundStyle(Honey.text.color)
            Text(
                """
                A note waits here until you hand it over; then it is typed in once the agent is idle, \
                never into a question.
                """
            )
            .font(.footnote)
            .foregroundStyle(Honey.muted.color)
            if let notes = state.notes {
                if notes.isEmpty {
                    Text("No notes yet.").foregroundStyle(Honey.muted.color)
                } else {
                    VStack(spacing: 0) {
                        ForEach(Array(notes.enumerated()), id: \.offset) { index, note in
                            NoteRow(note: note, busy: state.busy, index: index, actions: actions)
                        }
                    }
                }
            } else if state.problem == nil {
                // Read for the first time; once that failed, the problem below says why.
                ProgressView().tint(Honey.accent.color).frame(maxWidth: .infinity)
            }
            if let problem = state.problem {
                Text(problem)
                    .foregroundStyle(Honey.danger.color)
                    .accessibilityIdentifier("notes.problem")
            }
            if !state.tooOld {
                NewNote(busy: state.busy, draft: $draft, onAdd: actions.add)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 24)
        .padding(.bottom, 16)
    }
}

/// The field for a new note, and its button.
private struct NewNote: View {
    let busy: Bool
    @Binding var draft: String
    let onAdd: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            TextField("", text: $draft, prompt: Text("A note").foregroundStyle(Honey.muted.color), axis: .vertical)
                .lineLimit(1...4)
                .foregroundStyle(Honey.text.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 14)
                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Honey.muted.color, lineWidth: 1))
                .accessibilityIdentifier("notes.field")
            Button("Add", action: onAdd)
                .disabled(busy || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .tint(Honey.accent.color)
                .accessibilityIdentifier("notes.add")
        }
    }
}

/// A note: its text, struck through once handed over, and what can be done with it.
private struct NoteRow: View {
    let note: PaneNote
    let busy: Bool
    let index: Int
    let actions: NotesActions

    var body: some View {
        HStack(spacing: 0) {
            Text(note.text)
                .strikethrough(note.sent)
                .foregroundStyle(note.sent ? Honey.muted.color : Honey.text.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 8)
                .accessibilityIdentifier("notes.text.\(index)")
            if !note.sent {
                icon("paperplane", "Hand to the agent", "notes.send.\(index)", enabled: !busy) {
                    actions.send(index)
                }
            }
            icon("doc.on.doc", "Copy", "notes.copy.\(index)", enabled: true) {
                UIPasteboard.general.string = note.text
            }
            icon("trash", "Remove", "notes.remove.\(index)", enabled: !busy) {
                actions.remove(index)
            }
        }
    }

    private func icon(
        _ symbol: String, _ label: LocalizedStringKey, _ id: String, enabled: Bool, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 18))
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(enabled ? Honey.text.color : Honey.subtle.color)
        .disabled(!enabled)
        .accessibilityLabel(Text(label))
        .accessibilityIdentifier(id)
    }
}

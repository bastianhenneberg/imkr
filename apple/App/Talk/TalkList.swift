import ImkrCore
import SwiftUI

/// The rows, the latest at the bottom. At the end it stays there as new ones
/// come; read further up it keeps its place, also when older ones come in
/// above (Android: TalkList in talk/TalkPane.kt).
struct TalkList: View {
    let talk: Talk
    let loadingOlder: Bool
    let olderProblem: String?
    let actions: TalkActions
    /// The row at the bottom of the screen: SwiftUI sets it while the person
    /// scrolls, and keeps that row where it is when others come or go.
    @State private var place: String? = Self.end
    /// The steps and thoughts unfolded, by row: a row scrolled away forgets what it holds itself.
    @State private var unfolded: Set<String> = []

    /// Below the last row; no row has an id like it.
    static let end = "end"
    private static let beginning = "beginning"

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                TalkBefore(talk: talk, loading: loadingOlder, problem: olderProblem, onOlder: actions.older)
                    .id(Self.beginning)
                ForEach(talk.rows, id: \.id) { row in
                    TalkRowView(row: row, unfolded: unfolds(row.id), onOpen: actions.open)
                }
                TalkNow(talk: talk, onTerminal: actions.terminal)
                    .id(Self.end)
            }
            .scrollTargetLayout()
            .padding(.horizontal, 12)
        }
        .scrollPosition(id: $place, anchor: .bottom)
        // Begins at the end; fewer rows than fill the screen stand at its bottom.
        .defaultScrollAnchor(.bottom)
        .accessibilityIdentifier("talk.rows")
        .overlay(alignment: .bottomTrailing) {
            if place != Self.end {
                ToEnd { place = Self.end }
                    .padding(12)
            }
        }
    }

    private func unfolds(_ id: String) -> Binding<Bool> {
        Binding(
            get: { unfolded.contains(id) },
            set: { open in
                if open { unfolded.insert(id) } else { unfolded.remove(id) }
            })
    }
}

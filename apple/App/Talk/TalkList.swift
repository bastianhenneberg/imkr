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
    @Binding var place: TalkPlace

    var body: some View {
        VStack(spacing: 0) {
            rows
            // The card itself is out of sight.
            if talk.waits && place.spot != .end {
                WaitsBelow(title: talk.asks.map(askTitle) ?? String(localized: "It waits for you")) {
                    place.spot = .end
                }
            }
        }
    }

    private var rows: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 14) {
                TalkBefore(talk: talk, loading: loadingOlder, problem: olderProblem, onOlder: actions.older)
                    .id(TalkSpot.beginning)
                ForEach(talk.rows, id: \.spot) { row in
                    TalkRowView(row: row, unfolded: unfolds(row.id), onOpen: actions.open)
                }
                TalkNow(talk: talk, onTerminal: actions.terminal)
                    .id(TalkSpot.end)
            }
            .scrollTargetLayout()
            .padding(.horizontal, 12)
        }
        .scrollPosition(id: $place.spot, anchor: .bottom)
        // Begins at the end; fewer rows than fill the screen stand at its bottom.
        .defaultScrollAnchor(.bottom)
        .accessibilityIdentifier("talk.rows")
        .overlay(alignment: .bottomTrailing) {
            if place.spot != .end {
                ToEnd { place.spot = .end }
                    .padding(12)
            }
        }
    }

    private func unfolds(_ id: String) -> Binding<Bool> {
        Binding(
            get: { place.unfolded.contains(id) },
            set: { open in
                if open { place.unfolded.insert(id) } else { place.unfolded.remove(id) }
            })
    }
}

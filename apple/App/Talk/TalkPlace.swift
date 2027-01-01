import ImkrCore

/// Where the person reads in a conversation, and what they unfolded in it:
/// kept while the terminal shows (Android: rememberPlace in talk/TalkPane.kt).
struct TalkPlace: Equatable {
    /// What stands at the bottom of the screen: SwiftUI sets it while the
    /// person scrolls, and keeps it where it is when others come or go.
    var spot: TalkSpot? = .end
    /// The steps and thoughts unfolded, by row: a row scrolled away forgets what it holds itself.
    var unfolded: Set<String> = []
}

/// Something in the list of a conversation. An agent can write any id for a
/// row: none is taken for the list's own ends.
enum TalkSpot: Hashable {
    case beginning
    case row(String)
    case end
}

extension TalkRow {
    var spot: TalkSpot { .row(id) }
}

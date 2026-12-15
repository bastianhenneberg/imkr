/// Where a pane is: on the paired machine (`host` nil) or one behind it.
struct PaneAddress: Hashable, Sendable {
    let host: String?
    let session: String
    let pane: UInt64
    /// What the window view's title says: its window and program.
    let label: String
}

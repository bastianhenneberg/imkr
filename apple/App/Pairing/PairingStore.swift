import ImkrCore

/// Where the pairing is kept between launches. Its token opens every pane
/// of the machine: it is a secret.
protocol PairingStore: Sendable {
    /// The stored pairing, nil when there is none or what is stored is none.
    func load() throws -> Paired?
    func save(_ paired: Paired) throws
    func forget() throws
}

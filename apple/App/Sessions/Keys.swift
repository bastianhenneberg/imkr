import ImkrCore

// Identities for the list: a name alone may come twice, from two machines.

extension Machine {
    var key: String { "\(host ?? "")/\(name)" }
}

extension Session {
    var key: String { "\(host ?? "")/\(name)" }
}

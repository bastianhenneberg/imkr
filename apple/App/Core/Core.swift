import ImkrCore

/// What the app asks of the Rust core: a protocol, so that the models are
/// tested with a fake that never touches the network (Android: core/Core.kt).
///
/// `pair` and every call of a client or a watch wait for the network: make
/// them through `Blocking`, never on the main actor.
protocol Core: Sendable {
    /// Reads a pasted or scanned pairing link; throws `PairLinkError`.
    func parsePairLink(_ text: String) throws -> PairLink

    /// Pairs this device with the machine of `link`; throws `ClientError`.
    func pair(_ link: PairLink, deviceName: String) throws -> Paired

    /// A client for the paired machine.
    func client(_ paired: Paired) -> any ImkrClientProtocol

    /// The machine's sessions, watched live; it connects at its first `next()`.
    func watchState(_ paired: Paired) -> any StateWatchProtocol

    /// A pane watched live, at this device's size `fit` if given; it connects
    /// at its first `next()`.
    func watchPane(_ paired: Paired, at address: PaneAddress, fit: PaneFit?) -> any PaneWatchProtocol

    /// The conversation in a pane, followed live; it connects at its first `next()`.
    func watchTalk(_ paired: Paired, at address: PaneAddress) -> any TalkFeed

    /// The live connection for notifications: `kinds` (a test always comes),
    /// from after the event `after` on, or from now; it connects at its first `next()`.
    func listen(_ paired: Paired, kinds: [NoticeKind], after: UInt64?) -> any ListenerProtocol

    /// The longest recording dictation sends, in seconds.
    func dictationLimitSeconds() -> Int
}

/// The real core, through the UniFFI bindings.
struct RustCore: Core {
    func parsePairLink(_ text: String) throws -> PairLink {
        try ImkrCore.parsePairLink(text: text)
    }

    func pair(_ link: PairLink, deviceName: String) throws -> Paired {
        try ImkrCore.pair(link: link, deviceName: deviceName)
    }

    func client(_ paired: Paired) -> any ImkrClientProtocol {
        ImkrClient(paired: paired)
    }

    func watchState(_ paired: Paired) -> any StateWatchProtocol {
        StateWatch(paired: paired)
    }

    func watchPane(_ paired: Paired, at address: PaneAddress, fit: PaneFit?) -> any PaneWatchProtocol {
        PaneWatch(paired: paired, host: address.host, session: address.session, pane: address.pane, fit: fit)
    }

    func watchTalk(_ paired: Paired, at address: PaneAddress) -> any TalkFeed {
        TalkWatch(paired: paired, host: address.host, session: address.session, pane: address.pane)
    }

    func listen(_ paired: Paired, kinds: [NoticeKind], after: UInt64?) -> any ListenerProtocol {
        Listener(paired: paired, kinds: kinds, after: after)
    }

    func dictationLimitSeconds() -> Int {
        Int(ImkrCore.dictationLimitSeconds())
    }
}

import Foundation
import ImkrCore
import Observation

/// One pane, live while it is on screen, and what is typed into it
/// (Android: pane/PaneViewModel.kt).
///
/// With "Phone size" on, the pane is watched at the size the screen fits,
/// which the machine gives it for a while: watching again keeps it. When the
/// screen is left, or the switch is turned off, the pane gets its own size
/// back at once (`release`); should the phone vanish without a word, the
/// machine gives it back when that while is over. A machine too old to watch
/// is read every few seconds, and at once after typing.
@MainActor
@Observable
final class PaneModel {
    let address: PaneAddress
    private(set) var screen: PaneScreen?
    /// The latest read failed: the screen may be old, or there is none. The last screen stays shown under it.
    private(set) var readProblem: String?
    /// The latest send or key failed; the draft is kept.
    private(set) var sendProblem: String?
    /// The machine does not know this device any more.
    private(set) var unpaired = false
    /// The pane takes the phone's size ("Phone size"), kept for the next pane.
    private(set) var phoneSize: Bool
    /// The conversation shows in the terminal's place, kept for this pane. The
    /// terminal is not watched then. What is typed meanwhile says so (`noDialog`)
    /// as it is typed: a dialog of the agent is not seen here, and the machine
    /// refuses while there is one.
    private(set) var talking: Bool
    /// What is typed into the input line, not sent yet; kept in `drafts`, for
    /// when iOS ends the app in the background.
    var draft = "" {
        didSet { drafts.save(draftKey, draft) }
    }
    /// Something is being typed into the pane.
    private(set) var sending = false
    /// The wheel over the pane, for a program that scrolls its own text.
    let wheel: Wheel
    /// The microphone in the input: shown when the machine turns speech into
    /// text, its text put into the draft at the cursor.
    let dictation: Dictation
    /// Where the cursor is in the draft, as offsets of characters; nil: at its end.
    var cursor: Range<Int>?

    @ObservationIgnored private let core: any Core
    @ObservationIgnored private let paired: Paired
    @ObservationIgnored private let client: any ImkrClientProtocol
    @ObservationIgnored private let sizes: any PhoneSizeStore
    @ObservationIgnored private let talks: any TalkChoice
    @ObservationIgnored private let drafts: any DraftStore
    @ObservationIgnored private let draftKey: String
    /// The machine can watch a pane; false once it said it is too old.
    @ObservationIgnored private var live = true
    /// A watch or read gave the pane this phone's size: it must be given back.
    @ObservationIgnored private var held = false
    /// Something was typed: read again now (when reading, not watching).
    @ObservationIgnored private var reread = false
    @ObservationIgnored private var typist: Typist?

    init(
        core: any Core, paired: Paired, address: PaneAddress, sizes: any PhoneSizeStore = DefaultsPhoneSizeStore(),
        talks: any TalkChoice = DefaultsTalkChoice(), drafts: any DraftStore = FileDraftStore.shared,
        microphone: any Microphone = Microphones.microphone, awake: any Awake = PhoneAwake()
    ) {
        self.core = core
        self.paired = paired
        self.address = address
        self.sizes = sizes
        self.talks = talks
        self.drafts = drafts
        draftKey = paneDraftKey(paired, address)
        let client = core.client(paired)
        self.client = client
        phoneSize = sizes.load()
        talking = talks.load(address)
        dictation = Dictation(
            client: client, microphone: microphone,
            limitBytes: core.dictationLimitSeconds() * Recording.bytesPerSecond, awake: awake)
        wheel = Wheel { lines in
            do {
                return .success(
                    try await Blocking.run {
                        try client.scroll(
                            host: address.host, session: address.session, pane: address.pane, lines: Int32(lines))
                    })
            } catch {
                return .failure(error)
            }
        }
        typist = Typist(typed: { [weak self] in self?.reread = true }) { [weak self] run, noDialog in
            await self?.typeStraight(run, noDialog: noDialog) ?? false
        }
        dictation.insert = { [weak self] text in self?.dictated(text) }
        draft = drafts.load(draftKey)
    }

    /// Puts dictated `text` where the cursor is, a space apart from words before and after it.
    private func dictated(_ text: String) {
        let count = draft.count
        let at = cursor.map { range in
            let start = draft.index(draft.startIndex, offsetBy: min(max(range.lowerBound, 0), count))
            let end = draft.index(draft.startIndex, offsetBy: min(max(range.upperBound, range.lowerBound, 0), count))
            return start..<end
        }
        let put = inserting(text, into: draft, at: at)
        draft = put.draft
        let after = put.draft.distance(from: put.draft.startIndex, to: put.cursor)
        cursor = after..<after
    }

    /// The pane's text as it is shown: its blank end cut, what lies past it left out.
    var shown: PaneShown? {
        screen.map(PaneShown.init)
    }

    /// Watches the pane, at this device's size `fit` while "Phone size" is
    /// on, until the calling task is cancelled; not while the conversation shows.
    func watch(fit: PaneFit?, retryAfter: Double = 2) async {
        if talking {
            // Nobody looks at the terminal: the pane has its own size back.
            await release()
            return
        }
        let asked = phoneSize ? fit : nil
        // Asked for even when nothing comes: the machine may have taken it.
        held = held || asked != nil
        if live {
            let watch = core.watchPane(paired, at: address, fit: asked)
            let updates = Blocking.updates(retryAfter: retryAfter, next: { try watch.next() }, stop: { watch.stop() })
            reading: for await update in updates {
                switch update {
                case .success(.screen(let screen)):
                    self.screen = screen
                    readProblem = nil
                case .success(.problem(let detail)):
                    // What /api/read says for the same: the machine's words.
                    readProblem = ClientError.Server(status: 409, detail: detail).shown
                case .failure(let error):
                    switch error as? ClientError {
                    case .NotPaired:
                        unpaired = true
                        break reading
                    case .Server(404, _), .TooOld:
                        // A machine without /api/watch: read instead.
                        live = false
                        break reading
                    default:
                        readProblem = problemText(error)
                    }
                }
            }
        }
        if !live && !unpaired { await poll(fit: asked, every: retryAfter) }
    }

    /// Reads the pane every `every` seconds, and at once after typing, until the calling task is cancelled.
    private func poll(fit: PaneFit?, every: Double) async {
        while !Task.isCancelled && !unpaired {
            do {
                screen = try await Blocking.run { [client, address] in
                    try client.read(host: address.host, session: address.session, pane: address.pane, fit: fit)
                }
                readProblem = nil
            } catch {
                failedReading(error)
            }
            reread = false
            let end = Date.now.addingTimeInterval(every)
            while !Task.isCancelled && !reread && Date.now < end {
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
    }

    /// "Phone size" on or off, kept for the next pane; off gives the pane its own size back.
    func setPhoneSize(_ on: Bool) async {
        guard on != phoneSize else { return }
        phoneSize = on
        sizes.save(on)
        if !on { await release() }
    }

    /// The conversation or the terminal, kept for this pane.
    func setTalking(_ on: Bool) {
        talking = on
        talks.save(address, on)
    }

    /// Types the draft, followed by Enter if `enter`; emptied when it went, unless it changed meanwhile.
    func send(enter: Bool = true) async {
        let text = draft
        guard !text.isEmpty else { return }
        let noDialog = talking
        let sent = await typing { client, at in
            try client.send(
                host: at.host, session: at.session, pane: at.pane, text: text, enter: enter, noDialog: noDialog)
        }
        // Not what was typed meanwhile.
        if sent && draft == text { draft = "" }
    }

    /// Types a key of the key bar.
    func type(_ key: PaneKey) async {
        let noDialog = talking
        await typing { client, at in
            try client.keys(host: at.host, session: at.session, pane: at.pane, keys: [key], noDialog: noDialog)
        }
    }

    /// Types what the keyboard gives straight into the pane, in its order.
    func direct(_ typed: [Typed]) {
        typist?.type(typed, noDialog: talking)
    }

    /// One thing typed at a time: a second tap while the first is under way is dropped.
    @discardableResult
    private func typing(
        _ call: @escaping @Sendable (any ImkrClientProtocol, PaneAddress) throws -> Void
    ) async -> Bool {
        guard !sending else { return false }
        sending = true
        defer {
            sending = false
            reread = true
        }
        do {
            try await Blocking.run { [client, address] in try call(client, address) }
            sendProblem = nil
            return true
        } catch {
            failedTyping(error)
            return false
        }
    }

    /// Typed straight in: its order kept by the `Typist`, not held up by the draft being sent.
    private func typeStraight(_ run: Typed, noDialog: Bool) async -> Bool {
        do {
            try await Blocking.run { [client, address] in
                switch run {
                case .text(let text):
                    try client.send(
                        host: address.host, session: address.session, pane: address.pane, text: text, enter: false,
                        noDialog: noDialog)
                case .keys(let keys):
                    try client.keys(
                        host: address.host, session: address.session, pane: address.pane, keys: keys,
                        noDialog: noDialog)
                }
            }
            sendProblem = nil
            return true
        } catch {
            failedTyping(error)
            return false
        }
    }

    /// Gives the pane its own size back, if this device gave it its size.
    func release() async {
        guard held else { return }
        held = false
        do {
            try await Blocking.run { [client, address] in
                try client.release(host: address.host, session: address.session, pane: address.pane)
            }
        } catch {
            // Nobody looks any more; the machine ends the lease by itself.
            return
        }
    }

    private func failedReading(_ error: any Error) {
        if (error as? ClientError) == .NotPaired {
            unpaired = true
        } else {
            readProblem = problemText(error)
        }
    }

    private func failedTyping(_ error: any Error) {
        if (error as? ClientError) == .NotPaired {
            unpaired = true
        } else {
            sendProblem = problemText(error)
        }
    }
}

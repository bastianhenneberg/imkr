import ImkrCore
import Observation

/// Whether the device is paired, and with which machine: the pairing
/// screen until it is, the sessions after.
@MainActor
@Observable
final class AppModel {
    enum Phase: Equatable {
        case loading
        case unpaired
        case paired(Paired)
        /// The stored pairing could not be read: the store's words.
        case failed(String)
    }

    /// Why the pairing screen is shown again, if it is (Android: PairAgain).
    enum PairAgain: Equatable, Sendable {
        /// The machine does not know this device any more.
        case revoked
    }

    private(set) var phase: Phase = .loading
    /// Why the device has to pair again, said on the pairing screen.
    private(set) var pairAgain: PairAgain?
    /// Forgetting the pairing failed: the store's words.
    private(set) var problem: String?
    /// The window's layout of panes shown over a pane: kept from pane to pane, folded away to begin with.
    var paneLayout = false
    /// The pane or question a tapped notification asks to open, until the list opened it.
    private(set) var tapped: NoticeOpen?
    let core: any Core
    let store: any PairingStore
    let notices: NoticesModel
    /// The sessions being started: they go on whatever screen is shown.
    let launches: Launches
    /// The panes' drafts: forgotten with the pairing.
    private let drafts: any DraftStore
    /// The panes that show their conversation: forgotten with the pairing.
    private let talks: any TalkChoice

    init(
        core: any Core, store: any PairingStore, noticeStore: any NoticeStore = DefaultsNoticeStore(),
        notifications: any Notifications = LocalNotifications(), drafts: any DraftStore = FileDraftStore.shared,
        talks: any TalkChoice = DefaultsTalkChoice()
    ) {
        self.core = core
        self.store = store
        self.drafts = drafts
        self.talks = talks
        let notices = NoticesModel(core: core, store: noticeStore, notifications: notifications)
        self.notices = notices
        launches = Launches { launch in Task { await notices.launched(launch) } }
    }

    /// A notification was tapped: the list opens its pane or question.
    func open(_ open: NoticeOpen) {
        tapped = open
    }

    /// The list opened what was tapped.
    func didOpen() {
        tapped = nil
    }

    func load() async {
        do {
            let stored = try await Blocking.run { [store] in try store.load() }
            phase = stored.map(Phase.paired) ?? .unpaired
        } catch {
            phase = .failed(String(describing: error))
        }
    }

    /// Paired and stored by the pairing screen.
    func didPair(_ paired: Paired) {
        pairAgain = nil
        phase = .paired(paired)
    }

    /// Forgets the pairing on this device: pair again to come back, told
    /// why if `reason` says. The machine keeps its entry until `imkr remote
    /// forget` there.
    func forget(reason: PairAgain? = nil) async {
        do {
            try await Blocking.run { [store] in try store.forget() }
            drafts.forgetAll()
            talks.forgetAll()
            launches.clear()
            problem = nil
            pairAgain = reason
            phase = .unpaired
        } catch {
            problem = String(describing: error)
        }
    }
}

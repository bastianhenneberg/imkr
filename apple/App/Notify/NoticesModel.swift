import ImkrCore
import Observation

/// The notification settings and the live connection that brings them
/// (Android: notify/NoticesViewModel.kt, notify/LiveRun.kt). The iPhone
/// lets the app listen only while it runs: in front, and for the few
/// seconds iOS gives after leaving it.
@MainActor
@Observable
final class NoticesModel {
    private(set) var choice: NoticeChoice
    /// What the person said to the system's question, as last looked at.
    private(set) var permission: NoticePermission = .notAsked

    @ObservationIgnored private let core: any Core
    @ObservationIgnored private let store: any NoticeStore
    @ObservationIgnored private let notifications: any Notifications

    init(core: any Core, store: any NoticeStore, notifications: any Notifications) {
        self.core = core
        self.store = store
        self.notifications = notifications
        choice = store.load()
    }

    /// Looks again at the permission: the Settings app may have changed it meanwhile.
    func recheck() async {
        permission = await notifications.permission()
    }

    /// Notifications on or off as a whole. On asks for the permission first,
    /// at the moment it is needed, as Android does; refused, they stay off.
    func turn(_ on: Bool) async {
        guard on else {
            save(NoticeChoice(on: false, kinds: choice.kinds))
            return
        }
        var now = await notifications.permission()
        if now == .notAsked {
            now = await notifications.ask() ? .allowed : .refused
        }
        permission = now
        if now == .allowed {
            save(NoticeChoice(on: true, kinds: choice.kinds))
        }
    }

    /// Notifications of `kind` on or off; the live connection starts again with them.
    func switchKind(_ kind: NoticeKind, on: Bool) {
        var kinds = choice.kinds
        if on { kinds.insert(kind) } else { kinds.remove(kind) }
        save(NoticeChoice(on: choice.on, kinds: kinds))
    }

    private func save(_ new: NoticeChoice) {
        store.save(new)
        choice = new
    }

    /// Says what came of a session started in the background.
    func launched(_ launch: Launch) async {
        guard choice.on, let shown = shownLaunch(launch) else { return }
        await notifications.post(shown)
    }

    /// Listens to `paired`'s machine while notifications are on, until the
    /// calling task is cancelled or the machine refuses this device: each
    /// notice shown as chosen, the place it got to kept to come back there.
    func listen(_ paired: Paired) async {
        guard choice.on else { return }
        let listener = core.listen(
            paired, kinds: switchedKinds.filter(choice.kinds.contains), after: store.after(paired.machine))
        let events = Blocking.updates(
            retryAfter: 0,
            next: {
                do {
                    return try listener.next()
                } catch LiveError.Stopped {
                    return nil
                }
            },
            stop: { listener.stop() })
        for await event in events {
            // What trying again does not mend (not paired, another certificate): the list says so.
            guard case .success(let event) = event else { return }
            switch event {
            case .connected(let at):
                store.keepAfter(paired.machine, id: at)
            case .notified(let notice):
                if let id = notice.id { store.keepAfter(paired.machine, id: id) }
                await show(notice, paired: paired)
            case .lost:
                break
            }
        }
    }

    /// Shows `notice` if it is wanted and new. A keeper's question is shown
    /// once its text is read from the board: the notice brings only its number.
    private func show(_ notice: Notice, paired: Paired) async {
        guard choice.shows(notice.kind) else { return }
        if let id = notice.id, !store.firstTime(notice.machine, id: id) { return }
        var asked: String?
        if notice.kind == .question, let number = notice.question {
            let client = core.client(paired)
            asked = try? await Blocking.run {
                let board = try client.questions(host: notice.host, session: notice.session)
                return board.open.first { $0.id == number }?.text
            }
        }
        await notifications.post(shownNotice(notice, asked: asked))
    }
}

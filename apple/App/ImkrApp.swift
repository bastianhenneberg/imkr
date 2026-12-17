import SwiftUI
import UserNotifications

@main
struct ImkrApp: App {
    @State private var model: AppModel
    /// The notifications' delegate: the center holds it weakly, the app keeps it.
    private let taps: NoticeTaps

    init() {
        let model = AppModel(core: RustCore(), store: KeychainPairingStore())
        _model = State(initialValue: model)
        taps = NoticeTaps(app: model)
        // Before launching ends, so that a notification that launched the app is told here too.
        UNUserNotificationCenter.current().delegate = taps
    }

    var body: some Scene {
        WindowGroup {
            RootView(model: model)
        }
    }
}

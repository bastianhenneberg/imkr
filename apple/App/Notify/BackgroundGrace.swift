import Observation
import UIKit

/// The seconds iOS gives an app after it left the screen, asked for while
/// notifications listen: the live connection runs on until they end, then
/// iOS suspends the app (Android's service runs on; iOS has no such thing
/// without a push through Apple). The one place that talks to UIKit's
/// background tasks.
@MainActor
@Observable
final class BackgroundGrace {
    /// Whether the app is in its seconds after leaving the screen.
    private(set) var running = false
    @ObservationIgnored private var task = UIBackgroundTaskIdentifier.invalid

    /// The app left the screen: asks iOS for its seconds.
    func begin() {
        guard task == .invalid else { return }
        task = UIApplication.shared.beginBackgroundTask(withName: "imkr notifications") { [weak self] in
            MainActor.assumeIsolated { self?.end() }
        }
        running = task != .invalid
    }

    /// Back on the screen, or the seconds are up.
    func end() {
        running = false
        guard task != .invalid else { return }
        UIApplication.shared.endBackgroundTask(task)
        task = .invalid
    }
}

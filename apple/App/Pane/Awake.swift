import UIKit

/// What dictation asks of the phone: the screen kept on while it records, so
/// that the auto-lock does not end a long dictation mid-sentence, and time to
/// bring the text back when the app leaves the front during a recording
/// (Android: DictationAwake in pane/Dictate.kt).
@MainActor
protocol Awake: AnyObject {
    /// The phone does not lock by itself while `on`.
    func keepScreenOn(_ on: Bool)
    /// Text is on its way back: asks iOS for the seconds to receive it, should the app leave the front.
    func beginFinishing()
    /// The text came back, or did not.
    func endFinishing()
}

/// The one place that switches UIKit's idle timer, and asks for background
/// seconds for a dictation (notifications' own: `BackgroundGrace`).
@MainActor
final class PhoneAwake: Awake {
    private var task = UIBackgroundTaskIdentifier.invalid

    func keepScreenOn(_ on: Bool) {
        UIApplication.shared.isIdleTimerDisabled = on
    }

    func beginFinishing() {
        guard task == .invalid else { return }
        task = UIApplication.shared.beginBackgroundTask(withName: "imkr dictation") { [weak self] in
            MainActor.assumeIsolated { self?.endFinishing() }
        }
    }

    func endFinishing() {
        guard task != .invalid else { return }
        UIApplication.shared.endBackgroundTask(task)
        task = .invalid
    }
}

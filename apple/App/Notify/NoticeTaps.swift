import Foundation
import UserNotifications

/// What the system's notifications ask of the app: a notification shown
/// while the app is in front shows as a banner too, as on Android; a tapped
/// one opens its pane or question (`AppModel.tapped`).
final class NoticeTaps: NSObject, UNUserNotificationCenterDelegate, Sendable {
    private let app: AppModel

    init(app: AppModel) {
        self.app = app
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .list, .sound]
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        guard let open = tapped(response.notification.request.content.userInfo) else { return }
        await app.open(open)
    }
}

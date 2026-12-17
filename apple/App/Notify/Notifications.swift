import UserNotifications

/// Whether the person lets the app notify.
enum NoticePermission: Sendable {
    /// Not asked yet: asking shows the system's question.
    case notAsked
    case allowed
    /// Refused: only the iPhone's Settings app can change it now.
    case refused
}

/// The phone's notifications: the permission, and the way a notice is
/// shown. Local now, from the live connection while the app runs; a push
/// through Apple would be another way in, shown by the same `shownNotice`.
protocol Notifications: Sendable {
    func permission() async -> NoticePermission
    /// Asks the person, once: later calls give the first answer.
    func ask() async -> Bool
    func post(_ shown: ShownNotice) async
}

/// Through `UNUserNotificationCenter`, at once.
struct LocalNotifications: Notifications {
    func permission() async -> NoticePermission {
        switch await UNUserNotificationCenter.current().notificationSettings().authorizationStatus {
        case .notDetermined: .notAsked
        case .denied: .refused
        default: .allowed
        }
    }

    func ask() async -> Bool {
        (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]))
            ?? false
    }

    func post(_ shown: ShownNotice) async {
        let content = UNMutableNotificationContent()
        content.title = shown.title
        if let subtitle = shown.subtitle { content.subtitle = subtitle }
        content.body = shown.body
        content.sound = .default
        // Grouped by kind, as Android's channels are.
        content.threadIdentifier = shown.kind.key
        content.userInfo = tapInfo(shown.open)
        // The same identifier replaces the notification before: one per pane, one per question.
        let request = UNNotificationRequest(identifier: shown.id, content: content, trigger: nil)
        try? await UNUserNotificationCenter.current().add(request)
    }
}

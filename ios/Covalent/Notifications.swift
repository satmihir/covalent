import Observation
import UIKit
import UserNotifications

/// Notifications signs the app up with Apple and says which page a tapped notification is for.
/// The page tells Covalent about the phone, since it is the page that is signed in.
@MainActor @Observable
final class Notifications {
    static let shared = Notifications()

    /// opened is the path of the last tapped notification, until the page has gone there.
    var opened: String?

    @ObservationIgnored private var waiting: [CheckedContinuation<String, Error>] = []

    /// State answers the page: "off" until the owner is asked, "denied", or "on" with the device
    /// token Covalent sends to. Asking shows iOS's own question.
    func state(asking: Bool) async throws -> [String: String] {
        let center = UNUserNotificationCenter.current()
        if asking { _ = try await center.requestAuthorization(options: [.alert, .sound]) }
        switch await center.notificationSettings().authorizationStatus {
        case .notDetermined: return ["state": "off"]
        case .denied: return ["state": "denied"]
        default: break
        }
        // iOS may give the app a new token at any time, so it is asked for each time.
        let token = try await withCheckedThrowingContinuation { continuation in
            waiting.append(continuation)
            UIApplication.shared.registerForRemoteNotifications()
        }
        return ["state": "on", "token": token, "app": Bundle.main.bundleIdentifier ?? ""]
    }

    func registered(_ result: Result<String, Error>) {
        let answered = waiting
        waiting = []
        for continuation in answered { continuation.resume(with: result) }
    }

    /// Open takes only a path on Covalent itself.
    func open(_ url: String?) {
        guard let url, url.hasPrefix("/"), !url.hasPrefix("//") else { return }
        opened = url
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        // Set before launch ends, or the tap that started the app is lost.
        UNUserNotificationCenter.current().delegate = self
        return true
    }

    func application(
        _ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data
    ) {
        Notifications.shared.registered(.success(token.map { String(format: "%02x", $0) }.joined()))
    }

    func application(
        _ application: UIApplication,
        didFailToRegisterForRemoteNotificationsWithError error: Error
    ) {
        Notifications.shared.registered(.failure(error))
    }

    /// Notifications show while the app is in front too: the page may be on another chat.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .list, .sound]
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        let url = response.notification.request.content.userInfo["url"] as? String
        await Notifications.shared.open(url)
    }
}

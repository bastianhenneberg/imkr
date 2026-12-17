import Testing
import UIKit

/// The app has the Android launcher icon (apple/appicon.py, App/Assets.xcassets), not iOS's blank
/// one: on the home screen and in every notification's banner.
struct AppIconTests {
    @Test func theAppCarriesItsIcon() throws {
        // The asset catalogue's icon, compiled into files the home screen and the banners draw.
        let icons = try #require(Bundle.main.object(forInfoDictionaryKey: "CFBundleIcons") as? [String: Any])
        let primary = try #require(icons["CFBundlePrimaryIcon"] as? [String: Any], "\(icons)")
        #expect(primary["CFBundleIconName"] as? String == "AppIcon", "\(primary)")
        let files = try #require(primary["CFBundleIconFiles"] as? [String], "\(primary)")
        #expect(files.contains { UIImage(named: $0) != nil }, "\(files)")
    }
}

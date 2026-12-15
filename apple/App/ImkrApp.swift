import SwiftUI

@main
struct ImkrApp: App {
    @State private var model = AppModel(core: RustCore(), store: KeychainPairingStore())

    var body: some Scene {
        WindowGroup {
            RootView(model: model)
        }
    }
}

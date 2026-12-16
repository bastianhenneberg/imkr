import SwiftUI

/// The pairing screen with its model, which lives as long as the screen.
/// The device is named after its kind ("iPhone") until the user names it;
/// the machine numbers a second one of the same name.
struct PairScreen: View {
    let app: AppModel
    @State private var model: PairModel
    @Environment(\.scenePhase) private var scenePhase

    init(app: AppModel) {
        self.app = app
        _model = State(initialValue: PairModel(core: app.core, store: app.store, deviceName: UIDevice.current.model))
    }

    var body: some View {
        PairView(model: model, reason: app.pairAgain)
            .onChange(of: model.paired) { _, paired in
                if let paired {
                    app.didPair(paired)
                }
            }
            .onChange(of: scenePhase) { _, phase in
                if phase == .background {
                    model.forgetCode()
                }
            }
    }
}

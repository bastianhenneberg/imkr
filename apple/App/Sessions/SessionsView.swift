import ImkrCore
import SwiftUI

/// The sessions as imkr's sidebar groups them: by machine, keepers first,
/// each with its agents' states and its panes. A pane opens its window view.
struct SessionsView: View {
    let app: AppModel
    @State private var model: SessionsModel

    init(app: AppModel, paired: Paired) {
        self.app = app
        _model = State(initialValue: SessionsModel(core: app.core, paired: paired))
    }

    var body: some View {
        List {
            if let problem = model.problem {
                Section {
                    Text(problem)
                        .foregroundStyle(.red)
                        .accessibilityIdentifier("sessions.problem")
                    if model.notPaired {
                        Button("Pair again") {
                            Task { await app.forget() }
                        }
                    }
                }
            }
            if let state = model.state {
                ForEach(state.machines, id: \.key) { machine in
                    MachineSection(machine: machine)
                }
            } else if model.problem == nil {
                ProgressView()
                    .frame(maxWidth: .infinity)
            }
        }
        .accessibilityIdentifier("sessions.list")
        .navigationTitle(model.state?.machine ?? String(localized: "Sessions"))
        .navigationDestination(for: WindowRoute.self) { route in
            WindowView(app: app, route: route)
        }
        .toolbar {
            ToolbarItem(placement: .secondaryAction) {
                Button("Forget this pairing", systemImage: "xmark.circle", role: .destructive) {
                    Task { await app.forget() }
                }
                .accessibilityIdentifier("sessions.forget")
            }
        }
        .task { await model.watch() }
    }
}

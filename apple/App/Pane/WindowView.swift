import ImkrCore
import SwiftUI

/// A session's panes, one at a time, live: a menu switches between them.
struct WindowView: View {
    let app: AppModel
    let route: WindowRoute
    @State private var selected: UInt64

    init(app: AppModel, route: WindowRoute) {
        self.app = app
        self.route = route
        _selected = State(initialValue: route.selected)
    }

    var body: some View {
        if case .paired(let paired) = app.phase,
            let address = route.panes.first(where: { $0.pane == selected }) ?? route.panes.first
        {
            PaneView(core: app.core, paired: paired, address: address)
                // A new pane is a new model: its own watch, its own screen.
                .id(address)
                .navigationTitle(address.label)
                .navigationBarTitleDisplayMode(.inline)
                // A bar of its own over the black screen: the title stays readable.
                .toolbarBackground(.visible, for: .navigationBar)
                .toolbarColorScheme(.dark, for: .navigationBar)
                .toolbar {
                    if route.panes.count > 1 {
                        ToolbarItem(placement: .primaryAction) {
                            Picker("Pane", selection: $selected) {
                                ForEach(route.panes, id: \.pane) { pane in
                                    Text(pane.label).tag(pane.pane)
                                }
                            }
                            .pickerStyle(.menu)
                        }
                    }
                }
        }
    }
}

import ImkrCore
import SwiftUI

/// What the agent in a pane and its user said, in one column, the latest at
/// the bottom; with it what the agent waits for, and a sheet for all of a
/// step (Android: talk/TalkPane.kt).
struct TalkView: View {
    let state: TalkState
    @Binding var place: TalkPlace
    var actions = TalkActions()

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let problem = state.problem {
                Text("Not up to date: \(problem)")
                    .font(.footnote)
                    .foregroundStyle(Honey.danger.color)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 4)
                    .accessibilityIdentifier("talk.problem")
            }
            if state.tooOld {
                ContentUnavailableView {
                    Text("The imkr on this machine is too old to tell a conversation: update it there.")
                        .font(.body)
                        .foregroundStyle(Honey.muted.color)
                } actions: {
                    Button("Show the terminal", action: actions.terminal)
                }
            } else if let talk = state.talk {
                TalkList(
                    talk: talk, loadingOlder: state.loadingOlder, olderProblem: state.olderProblem, actions: actions,
                    place: $place)
            } else if state.problem == nil {
                ProgressView()
                    .tint(Honey.accent.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                // Why nothing came is said above.
                Spacer(minLength: 0)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .sheet(item: Binding(get: { state.opened }, set: { if $0 == nil { actions.shut() } })) { opened in
            TalkSheet(opened: opened)
                .privacyCover()
        }
    }
}

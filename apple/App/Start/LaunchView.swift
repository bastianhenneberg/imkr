import ImkrCore
import SwiftUI

/// While the machine starts a session: which one, where, for how long now,
/// and the way on without waiting (Android: start/LaunchScreen.kt).
struct LaunchView: View {
    let launch: Launch
    let onLeave: () -> Void

    var body: some View {
        ScrollView {
            VStack(spacing: 12) {
                ProgressView()
                    .controlSize(.extraLarge)
                    .tint(Honey.accent.color)
                    .padding(.bottom, 16)
                Text(launch.said)
                    .font(.title2.bold())
                    .accessibilityIdentifier("launch.title")
                Text("\(launch.asked.dir) on \(launch.machine)")
                    .foregroundStyle(Honey.muted.color)
                Text(launch.since, style: .timer)
                    .font(.title.monospacedDigit())
                if launch.asked.starts == .agent {
                    Text("The machine waits until the agent is ready. That can take a minute or two.")
                }
                Button("Continue in the background", action: onLeave)
                    .buttonStyle(OutlinedButton())
                    .padding(.top, 16)
                    .accessibilityIdentifier("launch.leave")
            }
            .multilineTextAlignment(.center)
            .foregroundStyle(Honey.text.color)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 24)
            .padding(.vertical, 72)
        }
        .background(Honey.background.color)
    }
}

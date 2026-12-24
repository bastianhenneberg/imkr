import SwiftUI

/// A session started in the background, over the session list: how long it
/// has been starting, then that it is ready or asks something (a tap opens
/// it), or why it did not start. The cross takes it off.
struct LaunchRow: View {
    let launch: Launch
    let onOpen: () -> Void
    let onDrop: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            if launch.outcome == nil {
                ProgressView().tint(Honey.accent.color)
            }
            if launch.started == nil {
                words
            } else {
                Button(action: onOpen) {
                    words.contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("launch.open.\(launch.name)")
            }
            if launch.outcome != nil {
                Button("Take \(launch.name) off the list", systemImage: "xmark", action: onDrop)
                    .labelStyle(.iconOnly)
                    .frame(minWidth: 44, minHeight: 44)
                    .accessibilityIdentifier("launch.drop.\(launch.name)")
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, 4)
        .padding(.vertical, 8)
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(launch.said)
                .foregroundStyle(failed ? Honey.danger.color : Honey.text.color)
            Group {
                if launch.outcome == nil {
                    Text("on \(launch.machine) · \(Text(launch.since, style: .timer))")
                } else {
                    Text("on \(launch.machine)")
                }
            }
            .font(.footnote)
            .foregroundStyle(Honey.muted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    private var failed: Bool { launch.outcome != nil && launch.started == nil }
}

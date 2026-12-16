import ImkrCore
import SwiftUI

/// Where the pane `current` sits in its `session`, and the way to the others:
/// the session's windows as tabs (a tap opens the window), and under them,
/// while `layout`, the window's layout small, as the computer shows it, the
/// pane on screen highlighted (a tap on another opens it). A swipe sideways
/// over the layout, or its arrows, go to the window's next or previous pane.
/// On a wide screen both share one row (Android: pane/Switcher.kt).
struct Switcher: View {
    let session: Session
    let current: UInt64
    let layout: Bool
    let onSwitch: (Pane) -> Void
    @State private var width: CGFloat = 0

    /// How high the tabs and the layout's row are.
    static let row: CGFloat = 40
    /// The screen width from which the tabs and the layout share a row.
    static let wide: CGFloat = 600

    var body: some View {
        let windows = windowsOf(session)
        let window = windows.first { $0.panes.contains { $0.id == current } }
        let mapped = window.flatMap { layout && $0.panes.count > 1 ? $0 : nil }
        Group {
            if width >= Self.wide {
                HStack(spacing: 0) {
                    WindowTabs(windows: windows, shown: window, onSwitch: onSwitch)
                    if let mapped { PaneMap(window: mapped, current: current, onSwitch: onSwitch) }
                }
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    WindowTabs(windows: windows, shown: window, onSwitch: onSwitch)
                    if let mapped { PaneMap(window: mapped, current: current, onSwitch: onSwitch) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: CGFloat.self, of: \.size.width) { width = $0 }
    }
}

/// Whether the window of `session` that holds pane `current` has more panes than that one.
func splitAt(_ session: Session, _ current: UInt64) -> Bool {
    windowsOf(session).contains { window in window.panes.count > 1 && window.panes.contains { $0.id == current } }
}

extension Window {
    /// The pane a window opens with: its first agent's, else its first.
    var opening: Pane? {
        panes.first { $0.agent != nil } ?? panes.first
    }
}

/// The session's windows, each as its number and name in its colour; the one on screen selected.
private struct WindowTabs: View {
    let windows: [Window]
    let shown: Window?
    let onSwitch: (Pane) -> Void

    var body: some View {
        ScrollViewReader { reader in
            ScrollView(.horizontal) {
                HStack(spacing: 0) {
                    ForEach(windows, id: \.number) { window in
                        let on = window == shown
                        Button {
                            if !on, let pane = window.opening { onSwitch(pane) }
                        } label: {
                            Text("\(String(window.number)) \(window.name)".trimmingCharacters(in: .whitespaces))
                                .font(.subheadline.weight(on ? .bold : .regular))
                                .foregroundStyle(Honey.window(window.number).color)
                                .lineLimit(1)
                                .padding(.horizontal, 12)
                                .frame(minWidth: 72, minHeight: Switcher.row)
                                .overlay(alignment: .bottom) {
                                    if on {
                                        Capsule().fill(Honey.accent.color).frame(height: 3)
                                    }
                                }
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .id(window.number)
                        .accessibilityLabel(Text("Window \(String(window.number)) \(window.name)"))
                        .accessibilityAddTraits(on ? .isSelected : [])
                        .accessibilityIdentifier("pane.window.\(window.number)")
                    }
                }
                .padding(.horizontal, 8)
            }
            .scrollIndicators(.hidden)
            .onAppear { if let shown { reader.scrollTo(shown.number) } }
            .onChange(of: shown?.number) { _, number in
                if let number { withAnimation { reader.scrollTo(number) } }
            }
        }
        .frame(height: Switcher.row)
        .accessibilityIdentifier("pane.windows")
    }
}

/// `window`'s panes where they sit, small, with arrows to its previous and
/// next pane and which of how many is on screen. A swipe sideways goes there too.
private struct PaneMap: View {
    let window: Window
    let current: UInt64
    let onSwitch: (Pane) -> Void

    /// How far a finger moves sideways before it means the next or previous pane.
    static let swipe: CGFloat = 48

    var body: some View {
        let at = window.panes.firstIndex { $0.id == current } ?? 0
        let previous = at > 0 ? window.panes[at - 1] : nil
        let next = at + 1 < window.panes.count ? window.panes[at + 1] : nil
        HStack(spacing: 4) {
            Step(symbol: "chevron.left", said: "Previous pane", to: previous, onSwitch: onSwitch)
                .accessibilityIdentifier("pane.previous")
            PaneLayoutMap(window: window, current: current, onSwitch: onSwitch)
            Step(symbol: "chevron.right", said: "Next pane", to: next, onSwitch: onSwitch)
                .accessibilityIdentifier("pane.next")
            Text("\(String(at + 1)) of \(String(window.panes.count))")
                .font(.caption.weight(.medium))
                .foregroundStyle(Honey.muted.color)
                .accessibilityIdentifier("pane.of")
        }
        .padding(.horizontal, 4)
        .frame(height: Switcher.row)
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 10).onEnded { drag in
                let dragged = drag.translation.width
                guard abs(dragged) > Self.swipe, let to = dragged < 0 ? next : previous else { return }
                onSwitch(to)
            }
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("pane.map")
    }
}

private struct Step: View {
    let symbol: String
    let said: LocalizedStringKey
    let to: Pane?
    let onSwitch: (Pane) -> Void

    var body: some View {
        Button {
            if let to { onSwitch(to) }
        } label: {
            Image(systemName: symbol)
                .font(.system(size: 16, weight: .medium))
                .frame(width: 40, height: Switcher.row)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(to == nil ? Honey.subtle.color : Honey.text.color)
        .disabled(to == nil)
        .accessibilityLabel(Text(said))
    }
}

/// The window's panes as rectangles where the machine lays them out, in its
/// cells (twice as high as wide); a machine that does not say where (an older
/// imkr) gets them side by side. Each shows its agent's state as a dot.
private struct PaneLayoutMap: View {
    let window: Window
    let current: UInt64
    let onSwitch: (Pane) -> Void

    static let height = Switcher.row
    static let widest: CGFloat = 200
    /// How wide a terminal cell is for its height.
    static let cellAspect: CGFloat = 0.5

    var body: some View {
        let rects = placesOf(window.panes)
        let wide = max(rects.map { Int($0.x) + Int($0.w) }.max() ?? 1, 1)
        let high = max(rects.map { Int($0.y) + Int($0.h) }.max() ?? 1, 1)
        // A cell is about twice as high as wide; `placesOf`'s stand-ins are square.
        let aspect = window.panes.allSatisfy { $0.rect != nil } ? Self.cellAspect : 1
        let width = min(max(Self.height * (CGFloat(wide) * aspect / CGFloat(high)), Self.height), Self.widest)
        ZStack(alignment: .topLeading) {
            ForEach(Array(zip(window.panes, rects).enumerated()), id: \.element.0.id) { index, placed in
                let (pane, rect) = placed
                let spot = CGRect(
                    x: width * CGFloat(rect.x) / CGFloat(wide),
                    y: Self.height * CGFloat(rect.y) / CGFloat(high),
                    width: width * CGFloat(rect.w) / CGFloat(wide),
                    height: Self.height * CGFloat(rect.h) / CGFloat(high))
                PaneBox(pane: pane, number: index + 1, on: pane.id == current) {
                    if pane.id != current { onSwitch(pane) }
                }
                .frame(width: spot.width, height: spot.height)
                .offset(x: spot.minX, y: spot.minY)
            }
        }
        .frame(width: width, height: Self.height, alignment: .topLeading)
    }
}

/// One pane of the layout: highlighted when on screen, its agent's state as a dot.
private struct PaneBox: View {
    let pane: Pane
    let number: Int
    let on: Bool
    let onTap: () -> Void

    private var agentSaid: String {
        pane.agent?.said ?? String(localized: "no agent")
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 3)
        Button(action: onTap) {
            shape
                .fill(on ? Honey.accent.opacity(0.35).color : Honey.subtle.color)
                .overlay(shape.strokeBorder(on ? Honey.accent.color : Honey.muted.color, lineWidth: on ? 2 : 1))
                .overlay(alignment: .topTrailing) {
                    if let agent = pane.agent {
                        Circle().fill(Glyphs.look(agent).color.color).frame(width: 8, height: 8).padding(3)
                    }
                }
                .padding(1)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("Pane \(String(number)), \(pane.program), \(agentSaid)"))
        .accessibilityAddTraits(on ? [.isSelected] : [])
        .accessibilityIdentifier("pane.map.\(number)")
    }
}

/// Where `panes` sit: as the machine said, or side by side when it did not say for each.
func placesOf(_ panes: [Pane]) -> [PaneRect] {
    let said = panes.compactMap(\.rect)
    if said.count == panes.count && !said.isEmpty { return said }
    return panes.indices.map { PaneRect(x: UInt16($0), y: 0, w: 1, h: 1) }
}

extension AgentState {
    /// What VoiceOver says of an agent in this state (Android `AgentState.label`).
    var said: String {
        switch self {
        case .working: String(localized: "working")
        case .background: String(localized: "waiting in the background")
        case .blocked: String(localized: "waiting")
        case .idle: String(localized: "idle")
        case .done: String(localized: "done")
        case .failed: String(localized: "failed")
        }
    }
}

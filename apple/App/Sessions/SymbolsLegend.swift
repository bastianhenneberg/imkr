import ImkrCore
import SwiftUI

/// What the session list's symbols mean, a line each, drawn as the list draws
/// them (Android: sessions/Legend.kt), the same as the sidebar's legend in
/// `Ctrl+B ?`: an agent's circle in each state's colour, the keeper, the bee
/// before a name, the bee with a number for the sessions under a row, the
/// questions button and the tree's lines.
struct SymbolsLegend: View {
    @ScaledMetric(relativeTo: .body) private var textSize = TreeLook.textSize

    /// Each state an agent's circle shows, and what it means.
    static let states: [(AgentState, String)] = [
        (.working, String(localized: "An agent at work, in window 1")),
        (.background, String(localized: "Its turn is over, a job of its own still runs")),
        (.blocked, String(localized: "Waits for you: a question or a permission")),
        (.failed, String(localized: "Failed")),
        (.done, String(localized: "Done, not looked at yet")),
        (.idle, String(localized: "Idle")),
    ]

    var body: some View {
        let look = TreeLook(textSize: textSize)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Self.states, id: \.0) { state, meaning in
                LegendEntry(meaning: meaning) {
                    let dot = Glyphs.dot(state, window: 1)
                    Text(dot.glyph)
                        .font(.custom(Fonts.symbols, fixedSize: look.textSize))
                        .fontWeight(dot.bold ? .bold : .regular)
                        .foregroundStyle(dot.color.color)
                }
            }
            LegendEntry(
                meaning: String(localized: "A keeper, in the keeper's colour: it starts bees and hands them work")
            ) {
                SymbolText(glyph: Glyphs.keeper, color: Honey.keeper, size: look.textSize).frame(width: look.icon)
                Text(" name").font(look.font.bold()).foregroundStyle(Honey.keeper.color)
            }
            LegendEntry(
                meaning: String(localized: "A bee, its symbol in the keeper's colour: a session a keeper started")
            ) {
                SymbolText(glyph: Glyphs.bee, color: Honey.keeper, size: look.textSize).frame(width: look.icon)
                Text(" name").font(look.font.bold()).foregroundStyle(Honey.text.color)
            }
            LegendEntry(
                meaning: String(
                    localized: """
                        After the circles: the sessions under it, in the colour of the most urgent state among \
                        them, and how many are in it (3 at work, 1 waits)
                        """)
            ) {
                HiddenMarks(summary: Summary(hive: Hive(state: .working, count: 3)), look: look)
                Text(" ")
                HiddenMarks(summary: Summary(hive: Hive(state: .blocked, count: 1)), look: look)
            }
            LegendEntry(meaning: String(localized: "Open questions: a tap opens them")) {
                QuestionsChip(count: 2, look: look)
            }
            LegendEntry(meaning: String(localized: "A line has the colour of what it comes from")) {
                let keeper = Text("├ ").foregroundStyle(Tint.keeper.rgb.color)
                let window = Text("└ ").foregroundStyle(Tint.window(1).rgb.color)
                Text("\(keeper)\(window)").font(look.font)
            }
        }
        .accessibilityIdentifier("legend")
    }
}

/// A symbol in its column, then what it means; said as the meaning alone.
private struct LegendEntry<Symbol: View>: View {
    let meaning: String
    @ViewBuilder let symbol: () -> Symbol

    /// How wide the symbols' column is; the meanings start after it.
    private let symbolWidth: CGFloat = 72

    var body: some View {
        HStack(alignment: .center, spacing: 0) {
            HStack(spacing: 0) { symbol() }
                .frame(width: symbolWidth, alignment: .leading)
            Text(meaning)
                .foregroundStyle(Honey.text.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(meaning))
    }
}

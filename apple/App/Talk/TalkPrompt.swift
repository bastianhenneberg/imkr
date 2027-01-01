import ImkrCore
import SwiftUI

/// What the agent was told: an edge in the colour of who said it.
struct TalkPrompt: View {
    let by: TalkBy
    let address: String?
    let text: String
    let images: UInt32
    let queued: Bool
    /// Seconds since 1970, 0 when not known.
    let at: UInt64
    let goesOn: Bool

    var body: some View {
        Edged(color: color) {
            if !goesOn {
                Text(facts).font(.caption.weight(.medium)).foregroundStyle(Honey.muted.color)
            }
            if !text.isEmpty {
                Text(text).foregroundStyle(Honey.text.color).textSelection(.enabled)
            }
            if images > 0 {
                Text(images == 1 ? "1 image" : "\(String(images)) images")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(Honey.muted.color)
            }
        }
    }

    private var color: Color {
        switch by {
        case .user: Honey.accent.color
        case .agent: Honey.cyan.color
        case .job, .imkr, .other: Honey.subtle.color
        }
    }

    /// `You · 14:02 · sent while it worked`.
    private var facts: String {
        var facts = [from]
        if at > 0 {
            facts.append(Date(timeIntervalSince1970: Double(at)).formatted(date: .omitted, time: .shortened))
        }
        if queued { facts.append(String(localized: "sent while it worked")) }
        return facts.joined(separator: " · ")
    }

    /// An address is what the sender calls itself, so it never stands there
    /// alone: one could be "You".
    private var from: String {
        address.map { String(localized: "Message from \($0)") } ?? name
    }

    private var name: String {
        switch by {
        case .user: String(localized: "You")
        case .agent: String(localized: "Another agent")
        case .job: String(localized: "A background job ended")
        case .imkr: "imkr"
        case .other: String(localized: "The agent's program")
        }
    }
}

import Foundation
import ImkrCore
import Testing

@testable import Imkr

/// The conversation's words and where its choice is kept (Android: TalkPaneTest, TalkChoiceTest).
struct TalkWordsTests {
    private func line(_ steps: Int, _ files: Int, _ failed: Int) -> String {
        String(stepsLine(steps: steps, files: files, added: 84, removed: 12, failed: failed).characters)
    }

    @Test func theStepsInOneLine() {
        #expect(line(12, 3, 1) == "12 steps · 3 files +84 \u{2212}12 · 1 failed")
        #expect(line(2, 1, 0) == "2 steps · 1 file +84 \u{2212}12")
        #expect(line(1, 0, 0) == "1 step")
    }

    @Test func howLongAStepTook() {
        #expect(took(step(1, "a")) == nil)
        #expect(took(step(1, "a", seconds: 0)) == nil)
        #expect(took(step(1, "a", seconds: 59)) == "59 s")
        #expect(took(step(1, "a", seconds: 3725)) == "62 min 5 s")
    }

    @Test func whatAProgramPrintedIsLaidOutInParts() {
        #expect(printedParts("") == [])
        #expect(printedParts(" \n\n") == [])
        #expect(printedParts("one\n\n  two\n\n") == ["one", "", "  two"])
        #expect(printedParts("abcdefg\nhi", part: 3) == ["abc", "def", "g", "hi"])
        #expect(printedParts("abcdef", part: 3) == ["abc", "def"])
    }

    /// Hebrew at a line's start must not turn the line around: `rm` stays left of what it removes.
    @Test func aCommandReadsFromLeftToRight() {
        #expect(leftToRight("\u{5D0} ; rm\nls") == "\u{200E}\u{5D0} ; rm\n\u{200E}ls")
    }

    @Test func thePanesThatShowTheirConversationAreKept() {
        let choice = DefaultsTalkChoice()
        defer { choice.forgetAll() }
        let other = PaneAddress(host: "laptop", session: "work", pane: 3, label: "")
        choice.forgetAll()
        choice.save(address, true)
        choice.save(address, true)
        #expect(choice.load(address))
        #expect(!choice.load(other), "the same pane number on another machine")
        choice.save(other, true)
        choice.save(address, false)
        #expect(!choice.load(address))
        #expect(choice.load(other))
        choice.forgetAll()
        #expect(!choice.load(other))
    }
}

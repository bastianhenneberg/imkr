import XCTest

extension XCUIElement {
    /// Taps the field until it has the keyboard, then types `text`: a tap
    /// right after a screen changed can land before the field takes focus.
    func focusAndType(_ text: String) {
        for _ in 0..<5 where !hasFocus {
            tap()
            _ = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: focused, object: self)], timeout: 2)
        }
        typeText(text)
    }

    /// Replaces the field's text with `text`.
    func clearAndType(_ text: String) {
        let old = value as? String ?? ""
        focusAndType(String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count) + text)
    }

    private var hasFocus: Bool {
        (value(forKey: "hasKeyboardFocus") as? Bool) == true
    }

    private var focused: NSPredicate {
        NSPredicate(format: "hasKeyboardFocus == true")
    }
}

/// Waits until `element` is gone, at most `timeout` seconds.
@MainActor
func waitUntilGone(_ element: XCUIElement, timeout: TimeInterval = 10) -> Bool {
    let gone = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: element)
    return XCTWaiter.wait(for: [gone], timeout: timeout) == .completed
}

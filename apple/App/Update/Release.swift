import Foundation

/// An imkr release: MAJOR.MINOR.PATCH, as the tag and the app's version say
/// it (Android: update/Release.kt).
struct Release: Comparable, Hashable, Sendable, CustomStringConvertible {
    let major: Int
    let minor: Int
    let patch: Int

    static func < (lhs: Release, rhs: Release) -> Bool {
        (lhs.major, lhs.minor, lhs.patch) < (rhs.major, rhs.minor, rhs.patch)
    }

    var description: String { "\(major).\(minor).\(patch)" }

    /// This release's page, next to imkr's binaries: there is no iPhone app
    /// to download, so the hint opens what the release brings.
    var page: URL? {
        URL(string: "https://github.com/bastianhenneberg/imkr/releases/tag/v\(self)")
    }

    /// Nil for anything else: a suffix, a "v", a missing part, a number too long.
    static func parse(_ text: String) -> Release? {
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 3 else { return nil }
        var numbers: [Int] = []
        for part in parts {
            // 0, or up to nine digits without a leading 0.
            guard (1...9).contains(part.count), part.allSatisfy({ ("0"..."9").contains($0) }),
                part == "0" || part.first != "0", let number = Int(part)
            else { return nil }
            numbers.append(number)
        }
        return Release(major: numbers[0], minor: numbers[1], patch: numbers[2])
    }
}

/// The release to update the app to: the `machine`'s imkr when it is newer
/// than the `app`. Nil when it is the same or older, or either can't be read
/// — then there is nothing sure to offer.
func updateFor(app: String, machine: String) -> Release? {
    guard let mine = Release.parse(app), let theirs = Release.parse(machine), theirs > mine else { return nil }
    return theirs
}

import Foundation

/// `word` as one word for a POSIX shell, for a command the person types on
/// the machine: device names may hold spaces, quotes or `$` (Android:
/// settings/ShellQuoted.kt).
func shellQuoted(_ word: String) -> String {
    let plain =
        !word.isEmpty
        && word.unicodeScalars.allSatisfy { scalar in
            scalar.isASCII && (CharacterSet.alphanumerics.contains(scalar) || "._+-".unicodeScalars.contains(scalar))
        }
    return plain ? word : "'" + word.replacing("'", with: "'\\''") + "'"
}

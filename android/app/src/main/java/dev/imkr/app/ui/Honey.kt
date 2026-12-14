package dev.imkr.app.ui

import androidx.compose.ui.graphics.Color

/**
 * imkr's built-in theme `imkr` ("honey on the terminal's own colours",
 * `HONEY` in src/theme.rs). Where it gives RGB, these are its values; where
 * it names one of the terminal's own colours (`LightRed`, `LightGreen`,
 * `Gray`, the background), they are One Dark's, the palette its own RGB
 * hues come from: a phone has no terminal palette to take them from.
 */
object Honey {
    /** `accent`, and `warning` (working agents): focused borders. */
    val accent = Color(0xFFFABE00)

    /** `keeper`: a keeper's hive and name and the bee before a bee's name, not the text's colour. */
    val keeper = accent

    /** `warning` dim, as a terminal draws it: agents waiting for a job in the background. */
    val accentDim = accent.copy(alpha = 0.55f)

    /** `on_accent`: `Color::Black`. */
    val onAccent = Color(0xFF000000)

    /** `danger` (`LightRed`): blocked agents. */
    val danger = Color(0xFFE06C75)

    /** `success` (`LightGreen`): idle and finished agents. */
    val success = Color(0xFF98C379)
    val blue = Color(0xFF61AFEF)

    /** Machines and the sessions heading. */
    val cyan = Color(0xFF56B6C2)

    /** Failed agents. */
    val magenta = Color(0xFFC678DD)
    val orange = Color(0xFFE8914A)

    /** `muted` (`Gray`): hints, directories, times, what does not run. */
    val muted = Color(0xFF8B929E)

    /** `subtle` (`DarkGray`): unfocused borders. */
    val subtle = Color(0xFF3E4451)

    /** The terminal's own background and text. */
    val background = Color(0xFF1E2127)
    val surface = Color(0xFF282C34)
    val text = Color(0xFFDCDFE4)

    /**
     * The colour of window [n]: the app keeps its own, as it was (the TUI's `Theme::workspace` before a
     * keeper's colour left the windows); window 6 shares the keeper's honey here.
     */
    fun window(n: Int): Color {
        val palette = listOf(blue, magenta, cyan, success, orange, accent)
        return palette[(maxOf(n, 1) - 1) % palette.size]
    }
}

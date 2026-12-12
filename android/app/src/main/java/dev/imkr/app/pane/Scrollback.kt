package dev.imkr.app.pane

/**
 * How many lines further down than in [before] the lines being read are in
 * [after]: read [fromBottom] lines above the bottom line, the [window]
 * lines that end there are looked for in [after], from where they were
 * upwards (new lines come in at the bottom, old ones leave at the top).
 * `0` when nothing moved, `null` when they are not there any more.
 */
fun linesAdded(
    before: List<String>,
    after: List<String>,
    fromBottom: Int,
    window: Int,
): Int? {
    val end = before.size - 1 - fromBottom
    if (end < 0) return null
    val read = before.subList(maxOf(0, end - window + 1), end + 1)
    // Where the lines being read end in [after] if nothing moved.
    val last = after.size - 1 - fromBottom
    return (0..last - read.size + 1).firstOrNull { added ->
        after.subList(last - added - read.size + 1, last - added + 1) == read
    }
}

/**
 * A drag past the text's edge as turns of a mouse wheel: one notch for
 * every [step] pixels, positive up to older lines. What is left over waits
 * for the rest of the drag; a turn the other way starts afresh.
 */
class Notches(
    private val step: () -> Float,
) {
    private var left = 0f

    /** The whole notches [pixels] more past the edge make, the rest kept. */
    fun take(pixels: Float): Int {
        if (pixels == 0f) return 0
        if (left != 0f && (left > 0f) != (pixels > 0f)) left = 0f
        left += pixels
        val size = step().coerceAtLeast(1f)
        val notches = (left / size).toInt()
        left -= notches * size
        return notches
    }
}

package dev.imkr.app.sessions

import androidx.compose.animation.core.withInfiniteAnimationFrameMillis
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.DpSize
import dev.imkr.app.ui.Glyphs

/**
 * The frame every spinner of the screen shows: one clock for all, running on
 * the phone's own frames while [running], not with the poll. It changes only
 * when the frame does.
 */
@Composable
fun rememberSpinnerFrame(running: Boolean): State<Int> {
    val frame = remember { mutableIntStateOf(0) }
    if (running) {
        LaunchedEffect(Unit) {
            val start = withInfiniteAnimationFrameMillis { it }
            while (true) {
                withInfiniteAnimationFrameMillis { frame.intValue = Glyphs.spinnerFrame(it - start) }
            }
        }
    }
    return frame
}

/**
 * A working agent's mark, turning: the frame is read while drawing, so a new
 * frame redraws this glyph and recomposes nothing.
 */
@Composable
fun Spinner(
    frame: () -> Int,
    style: TextStyle,
) {
    val measurer = rememberTextMeasurer()
    val layouts = remember(style) { Glyphs.SPINNER.map { measurer.measure(it, style) } }
    val box =
        with(LocalDensity.current) {
            DpSize(layouts.maxOf { it.size.width }.toDp(), layouts.maxOf { it.size.height }.toDp())
        }
    Canvas(Modifier.size(box)) {
        val layout = layouts[frame()]
        drawText(layout, topLeft = Offset((size.width - layout.size.width) / 2, 0f))
    }
}

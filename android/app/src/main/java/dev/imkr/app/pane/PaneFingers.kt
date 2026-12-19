package dev.imkr.app.pane

import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.toSize

/**
 * What fingers do on the text of [view], [content] pixels at the readable
 * size: a drag moves it, a pinch zooms, a double tap goes to the overview
 * and back; a drag past its top or bottom goes to [onWheel] (pixels on
 * screen), a long press to [onLongPress] (where, on a screen of what size),
 * a tap to [onTap] (where, on a screen of what size). The fingers are taken
 * over the whole width; where and what size are the text's box, inside the
 * margins ([inMargins]): a finger on a margin is left of or right of it.
 */
internal fun Modifier.gestures(
    view: PaneView,
    content: () -> Size,
    onWheel: (Float) -> Unit,
    onLongPress: (Offset, Size) -> Unit,
    onTap: (Offset, Size) -> Unit,
): Modifier =
    pointerInput(view) {
        detectTransformGestures { centroid, pan, zoomBy, _ ->
            val (at, box) = inMargins(centroid, size.toSize(), PaneMargin.toPx())
            onWheel(view.transform(at, pan, zoomBy, content(), box))
        }
    }.pointerInput(view) {
        detectTapGestures(
            onDoubleTap = { view.toggle(content(), inMargins(it, size.toSize(), PaneMargin.toPx()).second) },
            onLongPress = { inMargins(it, size.toSize(), PaneMargin.toPx()).let { (at, box) -> onLongPress(at, box) } },
            onTap = { inMargins(it, size.toSize(), PaneMargin.toPx()).let { (at, box) -> onTap(at, box) } },
        )
    }

/** [point] on a screen of [screen] as a point in the text's box [margin] in from its left and right, and that box. */
internal fun inMargins(
    point: Offset,
    screen: Size,
    margin: Float,
): Pair<Offset, Size> {
    val box = Size((screen.width - 2 * margin).coerceAtLeast(0f), screen.height)
    return Offset(point.x - margin, point.y) to box
}

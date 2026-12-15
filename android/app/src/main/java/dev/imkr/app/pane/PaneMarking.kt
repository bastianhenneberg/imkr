package dev.imkr.app.pane

import android.content.ClipData
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitTouchSlopOrCancellation
import androidx.compose.foundation.gestures.drag
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalTextToolbar
import androidx.compose.ui.platform.TextToolbar
import androidx.compose.ui.platform.TextToolbarStatus
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import dev.imkr.app.ui.Honey
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** One end of [Marked]: the handle that moves it. Moved, the marking is lines as they are, joined no more. */
internal enum class MarkEnd {
    Anchor,
    Focus,
    ;

    fun of(marked: Marked) = if (this == Anchor) marked.anchor else marked.focus

    fun moved(
        marked: Marked,
        to: Int,
    ) = if (this == Anchor) Marked(to, marked.focus) else Marked(marked.anchor, to)
}

/**
 * Text marked in a pane shown as [view] says, in cells of [cell] ([marking]), and the phone's
 * menu over it, as over marked text in a text field: Copy, and Select all
 * while not all is marked. The menu follows the marking as the text moves
 * and is away while a handle is dragged. Copying puts the text on the
 * clipboard ([copy]) and ends the marking.
 */
@Stable
internal class PaneMarker(
    private val toolbar: TextToolbar,
    private val view: PaneView,
    private val cell: Size,
    private val copy: (String) -> Unit,
) {
    var marking by mutableStateOf<Marking?>(null)
        private set

    private var dragged by mutableStateOf(false)

    /** Whether the menu shown is this one: the phone has one menu, a text field's too. */
    private var showing = false

    /** Marks [marked]: in the text held, or in [shown], held from now on. */
    fun mark(
        marked: Marked,
        shown: PaneShown,
    ) {
        marking = Marking(marking?.shown ?: shown, marked)
    }

    /**
     * A long press at [point] on [pane], laid out from [onScreen], on a
     * screen of [viewport]: marks the word there
     * ([Marked.wordAt]), as wide as the pane at the phone's size or wider.
     */
    fun markWord(
        point: Offset,
        pane: PaneLayout,
        onScreen: String,
        shown: PaneShown,
        viewport: Size,
    ) {
        val offset = pane.offsetAt(point, view, viewport)
        val width = phoneFit(viewport, cell).cols.toInt()
        mark(Marked.wordAt(onScreen, offset, width) { from, to -> pane.laidOut(to) - pane.laidOut(from) }, shown)
    }

    /** Marks nothing any more, the menu away: the text moves on. */
    fun end() {
        hide()
        marking = null
    }

    private fun hide() {
        if (showing && toolbar.status == TextToolbarStatus.Shown) toolbar.hide()
        showing = false
    }

    /** The menu over the marking in [pane], laid out in [seen], while there is one; Back ends it. */
    @Composable
    fun Menu(
        pane: PaneLayout,
        seen: Seen,
    ) {
        val marking = marking
        val drag = dragged
        BackHandler(enabled = marking != null, onBack = ::end)
        LaunchedEffect(marking, pane, drag) {
            if (marking == null) return@LaunchedEffect
            if (drag) {
                hide()
                return@LaunchedEffect
            }
            val (shown, marked) = marking
            val all = Marked.all(shown.text)
            val copyIt = { copy(copied(shown.text, marked)).also { end() } }
            val allMarked = marked.start <= 0 && marked.end >= all.end
            snapshotFlow { pane.menuPlace(marked, view, seen) }.collect { place ->
                showing = true
                toolbar.showMenu(
                    rect = place,
                    onCopyRequested = copyIt.takeUnless { marked.empty },
                    onSelectAllRequested = { mark(all, shown) }.takeUnless { allMarked },
                )
            }
        }
        DisposableEffect(Unit) { onDispose { hide() } }
    }

    /**
     * The handles of the marking's ends on [pane], laid out in [seen] at
     * lines [lineHeight] pixels high: dragged, they move their end.
     */
    @Composable
    fun Handles(
        pane: PaneLayout,
        seen: Seen,
        lineHeight: Float,
    ) {
        val marked = marking?.marked ?: return
        val first = marked.anchor <= marked.focus
        for (end in MarkEnd.entries) {
            MarkHandle(
                at = { pane.onScreenAt(end.of(marking?.marked ?: marked), view, seen.viewport) },
                before = (end == MarkEnd.Anchor) == first,
                inPane = { handle, point ->
                    seen.coordinates?.takeIf { it.isAttached }?.localPositionOf(handle, point)
                },
                onDragging = { dragged = it },
                onMove = { point ->
                    val now = marking ?: return@MarkHandle
                    val lifted = point - Offset(0f, lineHeight * view.zoom / 2)
                    mark(end.moved(now.marked, pane.offsetAt(lifted, view, seen.viewport)), now.shown)
                },
            )
        }
    }
}

/** The [PaneMarker] of a pane shown as [view] says in cells of [cell], its text copied to the phone's clipboard. */
@Composable
internal fun rememberPaneMarker(
    view: PaneView,
    cell: Size,
): PaneMarker {
    val toolbar = LocalTextToolbar.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    return remember(toolbar, clipboard, view, cell) {
        PaneMarker(toolbar, view, cell) { text ->
            scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(CLIP_LABEL, text))) }
        }
    }
}

/**
 * Where the menu goes over [marked], in the window: around its lines, on
 * screen, the whole width once it takes more than one.
 */
private fun PaneLayout.menuPlace(
    marked: Marked,
    view: PaneView,
    seen: Seen,
): Rect {
    val viewport = seen.viewport
    val start = onScreenAt(marked.start, view, viewport)
    val end = onScreenAt(marked.end, view, viewport)
    val line = text.getLineForOffset(laidOut(marked.start).coerceIn(0, text.layoutInput.text.length))
    val top = start.y - (text.getLineBottom(line) - text.getLineTop(line)) * view.zoom
    val oneLine = start.y == end.y
    val onScreen =
        Rect(
            if (oneLine) start.x else 0f,
            top,
            if (oneLine) end.x else viewport.width,
            end.y,
        ).intersect(Rect(Offset.Zero, viewport))
    val coordinates = seen.coordinates?.takeIf { it.isAttached } ?: return onScreen
    return Rect(coordinates.localToRoot(onScreen.topLeft), coordinates.localToRoot(onScreen.bottomRight))
}

/**
 * The handle of one end of marked text, a honey drop whose corner points
 * at the end, [at] on screen: left of it for the end that comes [before],
 * right of it for the other. Dragged, it tells where the finger took the
 * end ([onMove], a point in the pane: [inPane] turns the handle's own
 * points into those) and when it is dragged and let go ([onDragging]).
 */
@Composable
internal fun MarkHandle(
    at: () -> Offset,
    before: Boolean,
    inPane: (LayoutCoordinates, Offset) -> Offset?,
    onDragging: (Boolean) -> Unit,
    onMove: (Offset) -> Unit,
) {
    val place by rememberUpdatedState(at)
    val toPane by rememberUpdatedState(inPane)
    val move by rememberUpdatedState(onMove)
    val dragging by rememberUpdatedState(onDragging)
    // Where the handle is now: it moves while the finger drags it, the finger's points are its own.
    val placed = remember { Placed() }
    Box(
        Modifier
            .offset {
                val point = place()
                val left = if (before) point.x - HANDLE_TOUCH.toPx() else point.x
                IntOffset(left.roundToInt(), point.y.roundToInt())
            }.size(HANDLE_TOUCH)
            .testTag(if (before) MARK_START_TAG else MARK_END_TAG)
            .onGloballyPositioned { placed.coordinates = it }
            .pointerInput(Unit) {
                fun finger(point: Offset) = placed.coordinates?.let { toPane(it, point) }
                awaitEachGesture {
                    val down = awaitFirstDown()
                    // From the finger to the end it drags, as when it took the handle.
                    val grip = finger(down.position)?.minus(place()) ?: Offset.Zero

                    fun moved(change: PointerInputChange) {
                        change.consume()
                        finger(change.position)?.let { move(it - grip) }
                    }
                    val first = awaitTouchSlopOrCancellation(down.id) { change, _ -> change.consume() }
                    if (first != null) {
                        dragging(true)
                        moved(first)
                        drag(first.id, ::moved)
                        dragging(false)
                    }
                }
            }.drawBehind {
                val radius = HANDLE_DROP.toPx() / 2
                val corner = if (before) size.width - radius else 0f
                drawRect(Honey.accent, Offset(corner, 0f), Size(radius, radius))
                drawCircle(Honey.accent, radius, Offset(if (before) size.width - radius else radius, radius))
            },
    )
}

/** Where a handle was laid out last. */
private class Placed {
    var coordinates: LayoutCoordinates? = null
}

/** The handles' tags, by the end of the marking they hold. */
const val MARK_START_TAG = "mark start"
const val MARK_END_TAG = "mark end"

/** The clipboard's label for text copied from a pane. */
private const val CLIP_LABEL = "imkr pane"

/** A handle's drop, and the room around it a finger takes it by. */
private val HANDLE_DROP = 22.dp
private val HANDLE_TOUCH = 44.dp

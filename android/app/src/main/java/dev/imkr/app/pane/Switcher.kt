package dev.imkr.app.pane

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalMinimumInteractiveComponentSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SecondaryScrollableTabRow
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.imkr.app.R
import dev.imkr.app.sessions.Window
import dev.imkr.app.sessions.label
import dev.imkr.app.sessions.windowsOf
import dev.imkr.app.ui.Glyphs
import dev.imkr.app.ui.Honey
import uniffi.imkr_mobile.Pane
import uniffi.imkr_mobile.PaneRect
import uniffi.imkr_mobile.Session

/**
 * Where the pane [current] sits in its [session], and the way to the others:
 * the session's windows as tabs (a tap opens the window), and under them,
 * while [layout], the window's layout small, as the computer shows it, the
 * pane on screen highlighted (a tap on another opens it). A swipe sideways
 * over the layout, or its arrows, go to the window's next or previous pane.
 * On a wide screen both share one row.
 */
@Composable
fun Switcher(
    session: Session,
    current: ULong,
    layout: Boolean,
    onSwitch: (Pane) -> Unit,
    modifier: Modifier = Modifier,
) {
    val windows = remember(session) { windowsOf(session) }
    val window = windows.firstOrNull { w -> w.panes.any { it.id == current } }
    val mapped = window?.takeIf { layout && it.panes.size > 1 }
    // Arrows as low as the tabs: see [SWITCHER_ROW].
    CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides SWITCHER_ROW) {
        BoxWithConstraints(modifier) {
            if (maxWidth >= WIDE) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    WindowTabs(windows, window, onSwitch, Modifier.weight(1f))
                    mapped?.let { PaneMap(it, current, onSwitch) }
                }
            } else {
                Column {
                    WindowTabs(windows, window, onSwitch)
                    mapped?.let { PaneMap(it, current, onSwitch) }
                }
            }
        }
    }
}

/**
 * How high the tabs and the layout's row are: 8 dp under the 48 dp touch
 * target, so the pane keeps more rows. Compose still takes a tap up to 24 dp
 * from a small target's middle where no other target is nearer, so the arrows
 * keep a 48 dp target.
 */
internal val SWITCHER_ROW = 40.dp

/** Whether the window of [session] that holds pane [current] has more panes than that one. */
internal fun splitAt(
    session: Session,
    current: ULong,
): Boolean = windowsOf(session).any { w -> w.panes.size > 1 && w.panes.any { it.id == current } }

/** The screen width from which the tabs and the layout share a row: Material's medium width. */
private val WIDE = 600.dp

/** The pane a window opens with: its first agent's, else its first. */
fun Window.opening(): Pane = panes.firstOrNull { it.agent != null } ?: panes.first()

/** The session's windows, each as its number and name in its colour; the one on screen selected. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WindowTabs(
    windows: List<Window>,
    shown: Window?,
    onSwitch: (Pane) -> Unit,
    modifier: Modifier = Modifier,
) {
    val selected = windows.indexOf(shown).coerceAtLeast(0)
    SecondaryScrollableTabRow(
        selectedTabIndex = selected,
        modifier = modifier.testTag(TABS_TAG),
        edgePadding = 8.dp,
        minTabWidth = TAB_MIN,
    ) {
        windows.forEach { window ->
            val said = stringResource(R.string.pane_window_said, window.number, window.name)
            Tab(
                selected = window == shown,
                onClick = { if (window != shown) onSwitch(window.opening()) },
                modifier = Modifier.height(SWITCHER_ROW).semantics { contentDescription = said },
                text = {
                    Text(
                        "${window.number} ${window.name}".trim(),
                        color = Honey.window(window.number),
                        fontWeight = if (window == shown) FontWeight.Bold else null,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
            )
        }
    }
}

/** A tab is at least this wide: a number and a short name. */
private val TAB_MIN = 72.dp

/**
 * [window]'s panes where they sit, small, with arrows to its previous and next
 * pane and which of how many is on screen. A swipe sideways goes there too.
 */
@Composable
private fun PaneMap(
    window: Window,
    current: ULong,
    onSwitch: (Pane) -> Unit,
) {
    val at = window.panes.indexOfFirst { it.id == current }
    val previous = window.panes.getOrNull(at - 1)
    val next = window.panes.getOrNull(at + 1)
    val toPrevious by rememberUpdatedState(previous)
    val toNext by rememberUpdatedState(next)
    val switch by rememberUpdatedState(onSwitch)
    Row(
        Modifier
            .padding(horizontal = 4.dp)
            .testTag(MAP_TAG)
            .pointerInput(Unit) {
                var dragged = 0f
                detectHorizontalDragGestures(
                    onDragStart = { dragged = 0f },
                    onDragEnd = {
                        val to = if (dragged < 0) toNext else toPrevious
                        if (kotlin.math.abs(dragged) > SWIPE.toPx()) to?.let(switch)
                    },
                ) { change, by ->
                    change.consume()
                    dragged += by
                }
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Step(R.drawable.ic_pane_previous, R.string.pane_previous, previous, onSwitch)
        Layout(window, current, onSwitch)
        Step(R.drawable.ic_pane_next, R.string.pane_next, next, onSwitch)
        Text(
            stringResource(R.string.pane_of, at + 1, window.panes.size),
            style = MaterialTheme.typography.labelMedium,
            color = Honey.muted,
        )
    }
}

/** How far a finger moves sideways before it means the next or previous pane. */
private val SWIPE = 48.dp

@Composable
private fun Step(
    icon: Int,
    said: Int,
    to: Pane?,
    onSwitch: (Pane) -> Unit,
) {
    IconButton(onClick = { to?.let(onSwitch) }, enabled = to != null) {
        Icon(painterResource(icon), contentDescription = stringResource(said))
    }
}

/**
 * The window's panes as rectangles where the machine lays them out, in its
 * cells (twice as high as wide); a machine that does not say where (an
 * older imkr) gets them side by side. Each shows its agent's state as a dot.
 */
@Composable
private fun Layout(
    window: Window,
    current: ULong,
    onSwitch: (Pane) -> Unit,
) {
    val rects = remember(window) { placesOf(window.panes) }
    val wide = rects.maxOf { it.x.toInt() + it.w.toInt() }.coerceAtLeast(1)
    val high = rects.maxOf { it.y.toInt() + it.h.toInt() }.coerceAtLeast(1)
    // A cell is about twice as high as wide; [placesOf]'s stand-ins are square.
    val cellAspect = if (window.panes.all { it.rect != null }) CELL_ASPECT else 1f
    val width = (MAP_HEIGHT * (wide * cellAspect / high)).coerceIn(MAP_HEIGHT, MAP_WIDEST)
    Box(Modifier.size(width, MAP_HEIGHT)) {
        window.panes.zip(rects).forEachIndexed { i, (pane, rect) ->
            PaneBox(
                pane,
                Spot(
                    x = width * (rect.x.toFloat() / wide),
                    y = MAP_HEIGHT * (rect.y.toFloat() / high),
                    w = width * (rect.w.toFloat() / wide),
                    h = MAP_HEIGHT * (rect.h.toFloat() / high),
                ),
                number = i + 1,
                on = pane.id == current,
            ) { if (pane.id != current) onSwitch(pane) }
        }
    }
}

/** Where a pane's rectangle sits in the layout, in dp. */
private data class Spot(
    val x: Dp,
    val y: Dp,
    val w: Dp,
    val h: Dp,
)

/** One pane of the layout: highlighted when on screen, its agent's state as a dot. */
@Composable
private fun PaneBox(
    pane: Pane,
    spot: Spot,
    number: Int,
    on: Boolean,
    onClick: () -> Unit,
) {
    val state = pane.agent?.let { Glyphs.look(it) }
    val said =
        stringResource(
            R.string.pane_map_said,
            number,
            pane.program,
            pane.agent?.let { stringResource(it.label) } ?: stringResource(R.string.pane_no_agent),
        )
    val shape = RoundedCornerShape(3.dp)
    Box(
        Modifier
            .offset(spot.x, spot.y)
            .size(spot.w, spot.h)
            .padding(1.dp)
            .clip(shape)
            .background(if (on) Honey.accent.copy(alpha = 0.35f) else MaterialTheme.colorScheme.surfaceVariant)
            .border(if (on) 2.dp else 1.dp, if (on) Honey.accent else Honey.muted, shape)
            .clickable(role = Role.Tab, onClick = onClick)
            .semantics {
                contentDescription = said
                selected = on
            },
    ) {
        state?.let {
            Box(
                Modifier
                    .align(Alignment.TopEnd)
                    .padding(3.dp)
                    .size(DOT)
                    .clip(CircleShape)
                    .background(it.color),
            )
        }
    }
}

/** Where [panes] sit: as the machine said, or side by side when it did not say for each. */
internal fun placesOf(panes: List<Pane>): List<PaneRect> {
    val said = panes.mapNotNull { it.rect }
    if (said.size == panes.size && said.isNotEmpty()) return said
    return panes.indices.map { PaneRect(it.toUShort(), 0u, 1u, 1u) }
}

/** How wide a terminal cell is for its height. */
private const val CELL_ASPECT = 0.5f

private val MAP_HEIGHT = SWITCHER_ROW
private val MAP_WIDEST = 200.dp
private val DOT = 8.dp

/** The window tabs and the layout, for tests. */
const val TABS_TAG = "window-tabs"
const val MAP_TAG = "pane-map"

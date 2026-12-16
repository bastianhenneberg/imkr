package dev.imkr.app.pane

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.widget.Toast
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import dev.imkr.app.R
import kotlinx.coroutines.launch
import uniffi.imkr_mobile.PaneLink
import kotlin.math.roundToInt

/** A link tapped in a pane: where it leads, and where its text is on the screen, the menu's place. */
@Immutable
internal data class TappedLink(
    val url: String,
    val at: Rect,
)

/** The link tapped last in a pane, while its menu is open ([Menu]). */
@Stable
internal class PaneLinks {
    private var tapped by mutableStateOf<TappedLink?>(null)

    /**
     * A tap at [point] on [pane], laid out and shown as [view] says on a screen of [viewport]: on one of
     * [links], its menu opens.
     */
    fun tap(
        point: Offset,
        pane: PaneLayout,
        view: PaneView,
        viewport: Size,
        links: List<PaneLink>,
    ) {
        tapped = pane.linkAt(point, view, viewport, links)
    }

    /** The menu of the link tapped, at it. */
    @Composable
    fun Menu() = LinkMenu(tapped) { tapped = null }
}

/**
 * The link of [links] whose text is under [point] on a screen of [viewport], the pane laid out here and
 * shown as [view] says; `null` beside every link, also on the blanks after a line's text. A link the
 * program wrapped over lines is one per line: each leads to the whole URL.
 */
internal fun PaneLayout.linkAt(
    point: Offset,
    view: PaneView,
    viewport: Size,
    links: List<PaneLink>,
): TappedLink? {
    val top = textTop(text.size.height.toFloat(), view, viewport.height)
    val at = Offset((point.x + view.x) / view.zoom, (point.y - top) / view.zoom)
    val length = text.layoutInput.text.length
    for (link in links) {
        val start = laidOut(link.start.toInt()).coerceIn(0, length)
        val end = laidOut(link.end.toInt()).coerceIn(0, length)
        if (start >= end) continue
        val line = text.getLineForOffset(start)
        val box =
            Rect(
                text.getHorizontalPosition(start, usePrimaryDirection = true),
                text.getLineTop(line),
                text.getHorizontalPosition(end, usePrimaryDirection = true),
                text.getLineBottom(line),
            )
        if (box.contains(at)) {
            val onScreen =
                Rect(
                    box.left * view.zoom - view.x,
                    box.top * view.zoom + top,
                    box.right * view.zoom - view.x,
                    box.bottom * view.zoom + top,
                )
            return TappedLink(link.url, onScreen)
        }
    }
    return null
}

/**
 * What a tap on a link offers, at the link ([tapped]) in the pane: its URL, as it may lead elsewhere than
 * the text shown says, then Open (in the app the phone opens web pages or mail with) and Copy. A tap
 * elsewhere or Back closes it ([onDismiss]). Kept in the composition, so a copy in flight finishes.
 */
@Composable
private fun LinkMenu(
    tapped: TappedLink?,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    // The last link tapped stays while the menu closes.
    var shown by remember { mutableStateOf(tapped) }
    if (tapped != null) shown = tapped
    val link = shown ?: return
    val size = with(LocalDensity.current) { DpSize(link.at.width.toDp(), link.at.height.toDp()) }
    Box(
        Modifier
            .offset { IntOffset(link.at.left.roundToInt(), link.at.top.roundToInt()) }
            .size(size),
    ) {
        DropdownMenu(expanded = tapped != null, onDismissRequest = onDismiss) {
            Text(
                link.url,
                Modifier
                    .padding(horizontal = 16.dp, vertical = 8.dp)
                    .widthIn(max = URL_WIDTH)
                    .testTag(LINK_URL_TAG),
                style = MaterialTheme.typography.bodySmall,
                maxLines = URL_LINES,
                overflow = TextOverflow.Ellipsis,
            )
            HorizontalDivider()
            DropdownMenuItem(
                text = { Text(stringResource(R.string.link_open)) },
                onClick = {
                    onDismiss()
                    open(context, link.url)
                },
                modifier = Modifier.testTag(LINK_OPEN_TAG),
            )
            DropdownMenuItem(
                text = { Text(stringResource(R.string.link_copy)) },
                onClick = {
                    onDismiss()
                    scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(LINK_CLIP_LABEL, link.url))) }
                },
                modifier = Modifier.testTag(LINK_COPY_TAG),
            )
        }
    }
}

/**
 * Opens [url] in the app the phone opens such links with: a plain view of it, only among apps that open
 * links from a browser. The core gives only web and mail links ([PaneLink]).
 */
private fun open(
    context: Context,
    url: String,
) {
    val view = Intent(Intent.ACTION_VIEW, url.toUri()).addCategory(Intent.CATEGORY_BROWSABLE)
    try {
        context.startActivity(view)
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(context, R.string.link_no_app, Toast.LENGTH_SHORT).show()
    }
}

/** The menu's parts, by what they are. */
const val LINK_URL_TAG = "link url"
const val LINK_OPEN_TAG = "link open"
const val LINK_COPY_TAG = "link copy"

/** The clipboard's label for a link copied from a pane. */
private const val LINK_CLIP_LABEL = "imkr link"

/** A long URL in the menu: as wide as a menu gets, a few lines, then cut. */
private val URL_WIDTH = 280.dp
private const val URL_LINES = 6

package dev.imkr.app.pane

import android.content.ClipboardManager
import android.content.Intent
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.LocalTextToolbar
import androidx.compose.ui.platform.TextToolbar
import androidx.compose.ui.platform.TextToolbarStatus
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.click
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.swipe
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.GraphicsMode
import uniffi.imkr_mobile.PaneLink

/**
 * A tap on a link in a pane opens a small menu at it: the URL it leads to, Open and Copy. A link the
 * program wrapped over three lines leads to the same URL from each; a tap beside it, a drag over it and a
 * long press on it open no menu. Native graphics: only they measure text.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PaneLinkTest {
    @get:Rule val compose = createComposeRule()

    private val toolbar = Toolbar()

    private fun show() =
        compose.setContent {
            CompositionLocalProvider(LocalTextToolbar provides toolbar) {
                PaneText(SHOWN, PaneView(), {}, {}, Modifier.size(300.dp, 400.dp))
            }
        }

    /** A line's height and, near enough, a cell's width on screen, in pixels (12 sp, lines 1.2 high). */
    private val line get() = with(compose.density) { (12 * 1.2).sp.toPx() }
    private val cell get() = with(compose.density) { (12 * 0.6).sp.toPx() }

    /** The pane's margin left of its text, in pixels. */
    private val margin get() = with(compose.density) { PaneMargin.toPx() }

    /** The middle of column [column] on line [index]: the columns begin at the margin. */
    private fun at(
        index: Int,
        column: Float,
    ) = Offset(margin + cell * column, line * (index + 0.5f))

    private fun tap(point: Offset) {
        compose.onRoot().performTouchInput { click(point) }
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()
    }

    private fun menuShows(url: String) = compose.onNodeWithTag(LINK_URL_TAG).assertTextEquals(url)

    private fun noMenu() = compose.onNodeWithTag(LINK_URL_TAG).assertDoesNotExist()

    @Test
    fun `a tap on each line of a wrapped link shows and copies the same URL, not the text shown`() {
        show()
        for (index in 0..2) {
            noMenu()
            tap(at(index, if (index == 0) 7f else 3.5f))
            menuShows(URL)
            copy()
            assertEquals("line $index", URL, clipboard())
            clear()
        }
    }

    @Test
    fun `Open views the URL in an app that opens links from a browser`() {
        show()
        tap(at(1, 5f))
        compose.onNodeWithTag(LINK_OPEN_TAG).performClick()
        compose.waitForIdle()
        val started = shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity
        assertEquals(Intent.ACTION_VIEW, started.action)
        assertEquals(URL, started.dataString)
        assertEquals(setOf(Intent.CATEGORY_BROWSABLE), started.categories)
        noMenu()
    }

    @Test
    fun `Copy puts the URL on the clipboard and closes the menu`() {
        show()
        tap(at(2, 2f))
        copy()
        assertEquals(URL, clipboard())
        noMenu()
    }

    private val clipboardManager
        get() = RuntimeEnvironment.getApplication().getSystemService(ClipboardManager::class.java)

    private fun clipboard() =
        clipboardManager.primaryClip
            ?.getItemAt(0)
            ?.text
            ?.toString()

    private fun clear() = clipboardManager.clearPrimaryClip()

    private fun copy() {
        compose.onNodeWithTag(LINK_COPY_TAG).performClick()
        compose.waitForIdle()
    }

    @Test
    fun `a tap beside the link, past a line's text or on plain text opens nothing`() {
        show()
        // "se" before the link, the blanks after its first line, the end of its last line, a plain line.
        for (point in listOf(at(0, 1.5f), at(0, 25f), at(2, 9.5f), at(3, 4f))) {
            tap(point)
            noMenu()
        }
        assertNull(shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity)
    }

    @Test
    fun `a tap is counted in columns from the margin, not from the screen's edge`() {
        show()
        // "see the do": the blank before the link is column 3, the link begins at column 4.
        tap(at(0, 3.5f))
        noMenu()
        tap(at(0, 4.5f))
        menuShows(URL)
    }

    @Test
    fun `a drag over the link opens no menu`() {
        show()
        compose.onRoot().performTouchInput { swipe(at(1, 1f), at(1, 1f) + Offset(0f, line * 4), 200) }
        compose.mainClock.advanceTimeBy(1_000)
        compose.waitForIdle()
        noMenu()
    }

    @Test
    fun `a long press on the link marks it, as text, and opens no link menu`() {
        show()
        compose.onRoot().performTouchInput { longClick(at(1, 5f)) }
        compose.waitForIdle()
        noMenu()
        assertEquals(TextToolbarStatus.Shown, toolbar.status)
        compose.onNodeWithTag(MARK_START_TAG).assertExists()
    }

    /** The phone's menu over marked text: only whether it shows. */
    private class Toolbar : TextToolbar {
        override var status = TextToolbarStatus.Hidden

        override fun showMenu(
            rect: Rect,
            onCopyRequested: (() -> Unit)?,
            onPasteRequested: (() -> Unit)?,
            onCutRequested: (() -> Unit)?,
            onSelectAllRequested: (() -> Unit)?,
        ) {
            status = TextToolbarStatus.Shown
        }

        override fun hide() {
            status = TextToolbarStatus.Hidden
        }
    }
}

private const val URL = "https://example.com/docs?q=1&r=%20#x"

/** "the documentation pages", marked as a link to [URL] and wrapped over three lines of ten columns. */
private val SHOWN =
    PaneShown(
        listOf("see the do", "cumentatio", "n pages end", "plain text").joinToString("\n"),
        links =
            listOf(
                PaneLink(4u, 10u, URL),
                PaneLink(11u, 21u, URL),
                PaneLink(22u, 29u, URL),
            ),
    )

package dev.imkr.app.sessions

import androidx.compose.ui.graphics.Color
import dev.imkr.app.ui.Honey
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Every title's colour in the app as in 0.21.188 (`git show v0.21.188:android/app/src/main/java/dev/imkr/app/`
 * `ui/Honey.kt`, `sessions/SessionRow.kt`, `sessions/SessionTree.kt`): Bastian's rule (14.12.2026) is that the
 * app's titles keep their colours. The values are written out, not taken from [Honey], so a change there shows.
 */
class TitleColoursTest {
    @Test
    fun `a keeper's hive and a bee's bee are honey, a session's terminal the text's colour`() {
        assertEquals(HONEY, kindTone(Kind.Keeper))
        assertEquals(HONEY, kindTone(Kind.Bee))
        assertEquals(TEXT, kindTone(Kind.Session))
    }

    @Test
    fun `windows take their colours as in 0_21_188, the sixth honey`() {
        val old = listOf(0xFF61AFEF, 0xFFC678DD, 0xFF56B6C2, 0xFF98C379, 0xFFE8914A, 0xFFFABE00).map { Color(it) }
        assertEquals(old, (1..6).map(Honey::window))
        assertEquals(old[0], Honey.window(7))
    }

    @Test
    fun `later is cyan, a shell muted`() {
        assertEquals(Color(0xFF56B6C2), Honey.cyan)
        assertEquals(Color(0xFF8B929E), Honey.muted)
    }

    private companion object {
        val HONEY = Color(0xFFFABE00)
        val TEXT = Color(0xFFDCDFE4)
    }
}

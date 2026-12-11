package dev.imkr.app.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ReleaseTest {
    @Test
    fun `a newer machine offers its release`() {
        assertEquals(Release(0, 21, 156), updateFor(app = "0.21.155", machine = "0.21.156"))
        assertEquals(Release(0, 22, 0), updateFor(app = "0.21.155", machine = "0.22.0"))
        assertEquals(Release(1, 0, 0), updateFor(app = "0.21.155", machine = "1.0.0"))
    }

    @Test
    fun `numbers compare as numbers, not as text`() {
        assertEquals(Release(0, 21, 10), updateFor(app = "0.21.9", machine = "0.21.10"))
        assertNull(updateFor(app = "0.21.10", machine = "0.21.9"))
    }

    @Test
    fun `the same or an older machine offers nothing`() {
        assertNull(updateFor(app = "0.21.155", machine = "0.21.155"))
        assertNull(updateFor(app = "0.21.155", machine = "0.21.154"))
        assertNull(updateFor(app = "0.21.155", machine = "0.20.999"))
        assertNull(updateFor(app = "1.0.0", machine = "0.99.99"))
    }

    @Test
    fun `what cannot be read offers nothing`() {
        val unreadable =
            listOf("", "0.21", "0.21.156.1", "v0.21.156", "0.21.156-rc1") +
                listOf(" 0.21.156", "0.21.x", "0.021.156", "0.21.9999999999")
        for (machine in unreadable) {
            assertNull(machine, updateFor(app = "0.21.155", machine = machine))
        }
        assertNull(updateFor(app = "dev", machine = "0.21.156"))
    }

    @Test
    fun `the link is the release's APK`() {
        assertEquals(
            "https://github.com/bastianhenneberg/imkr/releases/download/v0.21.156/imkr-android.apk",
            Release(0, 21, 156).apk,
        )
    }
}

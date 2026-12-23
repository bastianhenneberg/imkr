package dev.imkr.app.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.URL

class SourceTest {
    @Test
    fun `a release's files are its GitHub assets`() {
        val base = "https://github.com/bastianhenneberg/imkr/releases/download/v0.21.156"
        assertEquals("$base/imkr-android.apk", Source.GITHUB.apk(Release(0, 21, 156)))
        assertEquals("$base/imkr-android.apk.sha256", Source.GITHUB.checksum(Release(0, 21, 156)))
    }

    @Test
    fun `only GitHub's hosts over https`() {
        assertTrue(Source.GITHUB.allows(URL("https://github.com/x")))
        assertTrue(Source.GITHUB.allows(URL("https://release-assets.githubusercontent.com/x")))
        assertFalse(Source.GITHUB.allows(URL("http://github.com/x")))
        assertFalse(Source.GITHUB.allows(URL("https://github.com.evil.example/x")))
        assertFalse(Source.GITHUB.allows(URL("https://example.com/x")))
    }
}

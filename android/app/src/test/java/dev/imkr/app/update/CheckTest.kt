package dev.imkr.app.update

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.security.MessageDigest

class CheckTest {
    private val apk = "the new app".toByteArray()
    private val digest = MessageDigest.getInstance("SHA-256").digest(apk)
    private val hex = digest.joinToString("") { "%02x".format(it) }

    @Test
    fun `the checksum is read as sha256sum writes it`() {
        assertArrayEquals(digest, checksumOf("$hex  imkr-android.apk\n"))
        assertArrayEquals(digest, checksumOf("$hex *imkr-android.apk"))
    }

    @Test
    fun `anything else is no checksum`() {
        val name = "imkr-android.apk"
        val wrong =
            listOf("", hex, "$hex  other.apk\n", "${hex.uppercase()}  $name\n", "${hex.drop(1)}  $name") +
                listOf("$hex  $name\n\n", " $hex  $name", "$hex  $name\n$hex  $name")
        for (text in wrong) assertNull(text, checksumOf(text))
    }

    @Test
    fun `the APK must have the bytes the checksum names`() {
        assertNull(checksumRefusal("$hex  imkr-android.apk\n", digest))
        val other = MessageDigest.getInstance("SHA-256").digest("someone else's app".toByteArray())
        assertEquals(Refusal.ChecksumMismatch, checksumRefusal("$hex  imkr-android.apk\n", other))
        assertEquals(Refusal.NoChecksum, checksumRefusal("<html>not found</html>", digest))
    }

    private val installed = Package("dev.imkr.app", 21_217, "0.21.217", setOf("9184217a"))
    private val next = Release(0, 21, 218)
    private val downloaded = Package("dev.imkr.app", 21_218, "0.21.218", setOf("9184217a"))

    @Test
    fun `the next release of this app, signed alike, goes to Android`() {
        assertNull(packageRefusal(downloaded, installed, next))
    }

    @Test
    fun `another app, signer or version is refused`() {
        assertEquals(Refusal.Unreadable, packageRefusal(null, installed, next))
        assertEquals(Refusal.OtherApp, packageRefusal(downloaded.copy(name = "dev.imkr.evil"), installed, next))
        assertEquals(Refusal.OtherSigner, packageRefusal(downloaded.copy(signers = setOf("0bad")), installed, next))
        assertEquals(Refusal.OtherSigner, packageRefusal(downloaded.copy(signers = emptySet()), installed, next))
        val added = downloaded.copy(signers = setOf("9184217a", "0bad"))
        assertEquals(Refusal.OtherSigner, packageRefusal(added, installed, next))
        assertEquals(Refusal.OtherVersion, packageRefusal(downloaded.copy(version = "0.21.219"), installed, next))
        val same = downloaded.copy(code = 21_217, version = "0.21.217")
        assertEquals(Refusal.NotNewer, packageRefusal(same, installed, Release(0, 21, 217)))
    }
}

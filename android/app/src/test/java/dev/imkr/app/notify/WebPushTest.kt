package dev.imkr.app.notify

import com.google.crypto.tink.apps.fixed_webpush.WebPushHybridDecrypt
import org.junit.Assert.assertEquals
import org.junit.Test
import java.util.Base64

/**
 * What the machine encrypts (src/webpush.rs) opens with the decryption the
 * `UnifiedPush` connector uses itself: the fixture is a notice the machine
 * encrypted for the device of RFC 8291 Appendix A, whose keys are public.
 */
class WebPushTest {
    private fun b64(text: String) = Base64.getUrlDecoder().decode(text.trim())

    @Test
    fun `a notice the machine encrypted opens with this phone's keys`() {
        val sealed = b64(resource("push_encrypted.txt").decodeToString())
        val opened =
            WebPushHybridDecrypt
                .Builder()
                .withAuthSecret(b64("BTBZMqHH6r4Tts7J_aSIgg"))
                .withRecipientPublicKey(
                    b64("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
                ).withRecipientPrivateKey(b64("q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94"))
                .build()
                .decrypt(sealed, null)
        // mobile/core/src/notice_pushed.json, byte for byte.
        val notice =
            """
            {
              "v": 1,
              "kind": "blocked",
              "machine": "workstation",
              "session": "php",
              "pane": 7,
              "window": 2,
              "agent": "claude",
              "text": "needs you",
              "id": 1765432100000
            }
            """.trimIndent() + "\n"
        assertEquals(notice, opened.decodeToString())
    }

    private fun resource(name: String): ByteArray =
        checkNotNull(javaClass.classLoader?.getResourceAsStream(name)) { name }.use { it.readBytes() }
}

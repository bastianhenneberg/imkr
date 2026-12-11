package dev.imkr.app.pairing

import dev.imkr.app.paired
import dev.imkr.app.pairedOverTls
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream

class PairingCodecTest {
    @Test
    fun `a pairing reads back as it was written`() {
        val pairing = paired().copy(machine = "büro-ä", port = 65535u)
        assertEquals(pairing, PairingCodec.decode(PairingCodec.encode(pairing)))
    }

    @Test
    fun `a pairing over TLS keeps its certificate`() {
        assertEquals(pairedOverTls(), PairingCodec.decode(PairingCodec.encode(pairedOverTls())))
    }

    @Test
    fun `a pairing stored before TLS still reads, without a certificate`() {
        // Layout 1, as the app wrote it before TLS: no fingerprint after the port.
        val bytes = ByteArrayOutputStream()
        DataOutputStream(bytes).use { out ->
            out.writeByte(1)
            listOf("secret-token", "Pixel", "proofbox", "100.64.1.2").forEach(out::writeUTF)
            out.writeShort(7681)
        }
        assertEquals(paired(), PairingCodec.decode(bytes.toByteArray()))
    }

    @Test
    fun `another layout reads as no pairing`() {
        val bytes = PairingCodec.encode(paired())
        bytes[0] = 3
        assertNull(PairingCodec.decode(bytes))
    }

    @Test
    fun `cut or padded bytes read as no pairing`() {
        val bytes = PairingCodec.encode(paired())
        assertNull(PairingCodec.decode(bytes.copyOf(bytes.size - 1)))
        assertNull(PairingCodec.decode(bytes + 0))
        assertNull(PairingCodec.decode(ByteArray(0)))
    }
}

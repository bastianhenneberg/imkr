package dev.imkr.app.pairing

import dev.imkr.app.paired
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PairingCodecTest {
    @Test
    fun `a pairing reads back as it was written`() {
        val pairing = paired().copy(machine = "büro-ä", port = 65535u)
        assertEquals(pairing, PairingCodec.decode(PairingCodec.encode(pairing)))
    }

    @Test
    fun `another layout reads as no pairing`() {
        val bytes = PairingCodec.encode(paired())
        bytes[0] = 2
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

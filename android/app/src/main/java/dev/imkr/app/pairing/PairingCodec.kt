package dev.imkr.app.pairing

import uniffi.imkr_mobile.Paired
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException

/** A pairing as bytes, before encryption and after decryption. */
internal object PairingCodec {
    /** Bumped when the layout changes: an older layout reads as damaged. */
    private const val VERSION = 1

    fun encode(paired: Paired): ByteArray {
        val bytes = ByteArrayOutputStream()
        DataOutputStream(bytes).use { out ->
            out.writeByte(VERSION)
            out.writeUTF(paired.token)
            out.writeUTF(paired.name)
            out.writeUTF(paired.machine)
            out.writeUTF(paired.host)
            out.writeShort(paired.port.toInt())
        }
        return bytes.toByteArray()
    }

    /** The pairing in [bytes], or `null` if they are not one. */
    fun decode(bytes: ByteArray): Paired? =
        try {
            DataInputStream(ByteArrayInputStream(bytes)).use { input ->
                if (input.readByte().toInt() != VERSION) return null
                val paired =
                    Paired(
                        token = input.readUTF(),
                        name = input.readUTF(),
                        machine = input.readUTF(),
                        host = input.readUTF(),
                        port = input.readShort().toUShort(),
                    )
                paired.takeIf { input.read() == -1 }
            }
        } catch (_: IOException) {
            null
        }
}

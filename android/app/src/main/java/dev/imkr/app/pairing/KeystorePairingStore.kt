package dev.imkr.app.pairing

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import uniffi.imkr_mobile.Paired
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.time.Instant
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Keeps the pairing, token included, encrypted with an AES-GCM key that never
 * leaves the Android Keystore; only `iv || ciphertext` is written, to [file].
 *
 * [file] belongs in `noBackupFilesDir`, and the manifest keeps it out of
 * backups and device transfers too: the key cannot travel, so a copied file
 * could only ever read as [Stored.Lost].
 *
 * Each pairing gets a key of its own, under the one of two aliases the file
 * on disk does not use; the old key goes only once the new file is in place.
 * So no moment — a reader, a crash, a full disk — finds a file whose key is
 * gone. Why a read fails, and where a key lives, go to [log].
 */
class KeystorePairingStore(
    private val file: File,
    private val log: PairingLog,
) : PairingStore {
    /** The last read failed: the next one that succeeds is noted too. */
    @Volatile private var failed = false

    override fun load(): Stored {
        if (!file.exists()) return Stored.Nothing
        val read =
            try {
                read(file.readBytes())
            } catch (e: IOException) {
                Read.Not(described(e))
            }
        when (read) {
            is Read.Paired -> {
                if (failed) log.note("read again by ${Thread.currentThread().name}")
                failed = false
            }

            is Read.Not -> {
                failed = true
                log.note("unreadable: ${read.why}; ${facts()}")
            }
        }
        return (read as? Read.Paired)?.let { Stored.Found(it.paired) } ?: Stored.Lost
    }

    private sealed interface Read {
        data class Paired(
            val paired: uniffi.imkr_mobile.Paired,
            val alias: String,
        ) : Read

        data class Not(
            val why: String,
        ) : Read
    }

    /**
     * The pairing in `iv || ciphertext`, by the first key that opens it, or why
     * none does. GCM's tag tells a wrong key from the right one.
     */
    private fun read(sealed: ByteArray): Read {
        if (sealed.size <= IV_BYTES) return Read.Not("only ${sealed.size} bytes")
        val failures = mutableListOf<String>()
        val found =
            ALIASES.asSequence().map { alias -> readWith(alias, sealed) }.firstOrNull { read ->
                if (read is Read.Not) failures += read.why
                read is Read.Paired
            }
        return found ?: Read.Not(failures.joinToString("; "))
    }

    /** The pairing in [sealed], read with the key under [alias]. */
    private fun readWith(
        alias: String,
        sealed: ByteArray,
    ): Read =
        try {
            val key = key(alias)
            val plain = key?.let { opened(it, sealed) }
            val paired = plain?.let(PairingCodec::decode)
            when {
                key == null -> Read.Not("$alias: no key")
                paired == null -> Read.Not("$alias: decrypted, but no pairing layout")
                else -> Read.Paired(paired, alias)
            }
        } catch (e: GeneralSecurityException) {
            // A key gone unusable (a new lock screen), a key that is not this
            // file's (AEADBadTagException), or a Keystore that failed.
            Read.Not("$alias: ${described(e)}")
        }

    private fun opened(
        key: SecretKey,
        sealed: ByteArray,
    ): ByteArray {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
        return cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
    }

    /** The file's size and age and the keys' places: what tells a missing key from a damaged file. */
    private fun facts(): String {
        val written = Instant.ofEpochMilli(file.lastModified())
        val keys =
            ALIASES.joinToString(", ") { alias ->
                val place =
                    try {
                        key(alias)?.let(::place) ?: "none"
                    } catch (e: GeneralSecurityException) {
                        described(e)
                    }
                "$alias $place"
            }
        return "file ${file.length()} bytes, written $written; keys: $keys"
    }

    /**
     * A new pairing gets a new key, under the alias the file on disk does not
     * use; the other key goes once the new file has replaced the old.
     */
    override fun save(paired: Paired) {
        val inUse = if (file.exists()) (read(file.readBytes()) as? Read.Paired)?.alias else null
        val alias = ALIASES.first { it != inUse }
        val keys = keyStore()
        // A leftover of a save that did not finish: never this file's key.
        keys.deleteEntry(alias)
        val key = newKey(alias)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        // The IV comes from the Keystore, fresh for this encryption.
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val sealed = cipher.iv + cipher.doFinal(PairingCodec.encode(paired))
        val next = File(file.parentFile, file.name + ".new")
        next.writeBytes(sealed)
        if (!next.renameTo(file)) throw IOException("cannot replace $file")
        ALIASES.filter { it != alias }.forEach(keys::deleteEntry)
        log.note("saved under $alias, key in ${place(key)}")
    }

    override fun clear() {
        log.note("cleared")
        file.delete()
        val keys = keyStore()
        ALIASES.forEach(keys::deleteEntry)
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    private fun key(alias: String): SecretKey? = keyStore().getKey(alias, null) as? SecretKey

    private fun newKey(alias: String): SecretKey =
        try {
            generateKey(alias, strongBox = true)
        } catch (_: StrongBoxUnavailableException) {
            generateKey(alias, strongBox = false)
        }

    private fun generateKey(
        alias: String,
        strongBox: Boolean,
    ): SecretKey {
        val spec =
            KeyGenParameterSpec
                .Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(KEY_BITS)
                .setIsStrongBoxBacked(strongBox)
                .build()
        return KeyGenerator
            .getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
            .apply { init(spec) }
            .generateKey()
    }

    private companion object {
        const val KEYSTORE = "AndroidKeyStore"

        /** The first is the alias of every pairing stored before there were two. */
        val ALIASES = listOf("imkr-pairing", "imkr-pairing-2")
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val KEY_BITS = 256
        const val IV_BYTES = 12
        const val TAG_BITS = 128
    }
}

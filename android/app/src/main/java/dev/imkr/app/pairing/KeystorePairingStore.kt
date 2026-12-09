package dev.imkr.app.pairing

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import uniffi.imkr_mobile.Paired
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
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
 */
class KeystorePairingStore(
    private val file: File,
) : PairingStore {
    override fun load(): Stored {
        if (!file.exists()) return Stored.Nothing
        val paired =
            try {
                decrypt(file.readBytes())?.let(PairingCodec::decode)
            } catch (_: GeneralSecurityException) {
                // A key gone unusable (a new lock screen), or a file that does
                // not match it (AEADBadTagException): pair again, never retry.
                null
            } catch (_: IOException) {
                null
            }
        return paired?.let(Stored::Found) ?: Stored.Lost
    }

    /** The plain bytes of `iv || ciphertext`, or `null` without a key or with too few bytes. */
    private fun decrypt(sealed: ByteArray): ByteArray? {
        val key = existingKey()
        if (key == null || sealed.size <= IV_BYTES) return null
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, sealed, 0, IV_BYTES))
        return cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
    }

    /** A new pairing gets a new key: whatever became of the old one does not matter. */
    override fun save(paired: Paired) {
        keyStore().deleteEntry(KEY_ALIAS)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        // The IV comes from the Keystore, fresh for this encryption.
        cipher.init(Cipher.ENCRYPT_MODE, newKey())
        val sealed = cipher.iv + cipher.doFinal(PairingCodec.encode(paired))
        val next = File(file.parentFile, file.name + ".new")
        next.writeBytes(sealed)
        if (!next.renameTo(file)) throw IOException("cannot replace $file")
    }

    override fun clear() {
        file.delete()
        keyStore().deleteEntry(KEY_ALIAS)
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    private fun existingKey(): SecretKey? = keyStore().getKey(KEY_ALIAS, null) as? SecretKey

    private fun newKey(): SecretKey =
        try {
            generateKey(strongBox = true)
        } catch (_: StrongBoxUnavailableException) {
            generateKey(strongBox = false)
        }

    private fun generateKey(strongBox: Boolean): SecretKey {
        val spec =
            KeyGenParameterSpec
                .Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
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
        const val KEY_ALIAS = "imkr-pairing"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val KEY_BITS = 256
        const val IV_BYTES = 12
        const val TAG_BITS = 128
    }
}

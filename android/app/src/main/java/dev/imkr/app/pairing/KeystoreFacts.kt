package dev.imkr.app.pairing

import android.os.Build
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import javax.crypto.SecretKey
import javax.crypto.SecretKeyFactory

/** How many of an exception's causes are described. */
private const val CAUSES = 4

/** An exception and its causes, class and message: Keystore errors carry no secret. */
internal fun described(e: Throwable): String =
    generateSequence(e) { it.cause }.take(CAUSES).joinToString(" <- ") { "${it.javaClass.name}: ${it.message}" }

/** Where [key] lives: StrongBox, the TEE or software. */
internal fun place(key: SecretKey): String {
    val factory = SecretKeyFactory.getInstance(key.algorithm, "AndroidKeyStore")
    val info = factory.getKeySpec(key, KeyInfo::class.java) as KeyInfo
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        when (info.securityLevel) {
            KeyProperties.SECURITY_LEVEL_STRONGBOX -> "StrongBox"
            KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT -> "TEE"
            KeyProperties.SECURITY_LEVEL_SOFTWARE -> "software"
            else -> "level ${info.securityLevel}"
        }
    } else {
        "present"
    }
}

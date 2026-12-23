package dev.imkr.app.update

import java.security.MessageDigest

/** Why a downloaded APK is not handed to Android. */
enum class Refusal {
    /** The release's `.sha256` is missing or not in sha256sum's form. */
    NoChecksum,

    /** The APK's bytes are not the ones the `.sha256` names. */
    ChecksumMismatch,

    /** Android cannot read the file as an app. */
    Unreadable,

    /** Another app's package name. */
    OtherApp,

    /** Signed with another certificate than this app. */
    OtherSigner,

    /** Not the release that was offered. */
    OtherVersion,

    /** Not newer than this app. */
    NotNewer,
}

private const val HEX = 16

private val SHA256_LINE = Regex("""([0-9a-f]{64}) [ *]imkr-android\.apk\n?""")

/**
 * The digest a release's `imkr-android.apk.sha256` names, as sha256sum
 * writes it (`<hex>  imkr-android.apk`); null for anything else.
 */
fun checksumOf(text: String): ByteArray? =
    SHA256_LINE.matchEntire(text)?.groupValues?.get(1)?.let { hex ->
        hex.chunked(2).map { it.toInt(HEX).toByte() }.toByteArray()
    }

/** Whether [actual] is the digest the [checksum] file names; [Refusal] if not. */
fun checksumRefusal(
    checksum: String,
    actual: ByteArray,
): Refusal? {
    val expected = checksumOf(checksum) ?: return Refusal.NoChecksum
    return if (MessageDigest.isEqual(expected, actual)) null else Refusal.ChecksumMismatch
}

/**
 * What an APK says about itself: package [name], [code] and [version]
 * (versionCode, versionName), and the SHA-256 of each signing certificate.
 */
data class Package(
    val name: String,
    val code: Long,
    val version: String,
    val signers: Set<String>,
)

/**
 * Why the [downloaded] APK must not go to Android as the update to
 * [release] of the [installed] app, or null. Android checks name and
 * certificate again; this gives a message that says why instead of an
 * installer that fails — or one that installs a second app under another name.
 */
fun packageRefusal(
    downloaded: Package?,
    installed: Package,
    release: Release,
): Refusal? =
    when {
        downloaded == null -> Refusal.Unreadable
        downloaded.name != installed.name -> Refusal.OtherApp
        downloaded.signers.isEmpty() || downloaded.signers != installed.signers -> Refusal.OtherSigner
        downloaded.version != release.toString() -> Refusal.OtherVersion
        downloaded.code <= installed.code -> Refusal.NotNewer
        else -> null
    }

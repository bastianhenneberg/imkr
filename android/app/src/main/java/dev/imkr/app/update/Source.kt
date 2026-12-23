package dev.imkr.app.update

import java.net.URL

/**
 * Where the APKs come from: [base] holds `v<release>/imkr-android.apk` and its
 * `.sha256`, and the download may only touch [hosts], over https — its
 * redirects included.
 */
data class Source(
    val base: String,
    val hosts: Set<String>,
) {
    /** The [release]'s APK. */
    fun apk(release: Release): String = "$base/v$release/$APK"

    /** The [release]'s checksum file, in sha256sum's form. */
    fun checksum(release: Release): String = "$base/v$release/$APK.sha256"

    /** Whether the download may go to [address]. */
    fun allows(address: URL): Boolean = address.protocol == "https" && address.host in hosts

    companion object {
        private const val APK = "imkr-android.apk"

        /**
         * imkr's GitHub releases. github.com answers with a redirect to
         * release-assets.githubusercontent.com (measured 22.12.2026), earlier
         * to objects.githubusercontent.com.
         */
        val GITHUB =
            Source(
                "https://github.com/bastianhenneberg/imkr/releases/download",
                setOf("github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"),
            )
    }
}

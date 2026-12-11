package dev.imkr.app.update

/** An imkr release: MAJOR.MINOR.PATCH, as the tag and the app's versionName say it. */
data class Release(
    val major: Int,
    val minor: Int,
    val patch: Int,
) : Comparable<Release> {
    override fun compareTo(other: Release): Int = ORDER.compare(this, other)

    override fun toString(): String = "$major.$minor.$patch"

    /** This release's APK, attached to its GitHub release next to imkr's binaries. */
    val apk: String get() = "$RELEASES/download/v$this/imkr-android.apk"

    companion object {
        private val ORDER = compareBy(Release::major, Release::minor, Release::patch)

        private val FORM = Regex("""(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})""")

        /** Null for anything else: a suffix, a "v", a missing part, a number too long. */
        fun parse(text: String): Release? =
            FORM.matchEntire(text)?.destructured?.let { (major, minor, patch) ->
                Release(major.toInt(), minor.toInt(), patch.toInt())
            }
    }
}

private const val RELEASES = "https://github.com/bastianhenneberg/imkr/releases"

/**
 * The release to update the app to: the [machine]'s imkr when it is newer
 * than the [app]. Null when it is the same or older, or either can't be read
 * — then there is nothing sure to offer.
 */
fun updateFor(
    app: String,
    machine: String,
): Release? {
    val mine = Release.parse(app)
    val theirs = Release.parse(machine)
    return if (mine != null && theirs != null && theirs > mine) theirs else null
}

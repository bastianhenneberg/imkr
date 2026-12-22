package dev.imkr.app.update

import android.content.Context
import dev.imkr.app.R
import java.net.URL

/**
 * Debug builds: GitHub, or the local server `-PimkrUpdateBase` names, to
 * try an update end to end with debug-signed APKs. The release build has its
 * own version of this function, without the switch (src/release/).
 */
fun Context.updateSource(): Source {
    val base = getString(R.string.update_base)
    return if (base.isEmpty()) Source.GITHUB else Source(base, setOf(URL(base).host))
}

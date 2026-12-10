package dev.imkr.app.pairing

import android.content.Context
import android.os.Build
import android.provider.Settings

/**
 * The name to offer for this phone when pairing: the one its owner gave it
 * (Settings › About phone › Device name), else its model — never the
 * machine's, which the list of devices there could not tell from it.
 */
fun phoneName(context: Context): String =
    Settings.Global
        .getString(context.contentResolver, Settings.Global.DEVICE_NAME)
        ?.trim()
        ?.takeIf { it.isNotEmpty() }
        ?: Build.MODEL

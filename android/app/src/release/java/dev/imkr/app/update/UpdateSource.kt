package dev.imkr.app.update

import android.content.Context

/**
 * Release builds download from imkr's GitHub releases, and only from there
 * (build.sh checks the APK). A [Context] extension like the debug build's,
 * which reads its switch from the resources.
 */
fun Context.updateSource(): Source = Source.GITHUB

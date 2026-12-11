package dev.imkr.app

import android.content.Context
import dev.imkr.app.core.Core
import dev.imkr.app.core.RustCore
import dev.imkr.app.pairing.KeystorePairingStore
import dev.imkr.app.pairing.PairingStore
import dev.imkr.app.sessions.FoldStore
import dev.imkr.app.sessions.PreferencesFoldStore
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import java.io.File

/**
 * What the screens are built from: the core, the stored pairing, where blocking
 * calls run, the session list's open and shut groups, the app's own version.
 */
class AppGraph(
    context: Context,
    val core: Core = RustCore,
    val io: CoroutineDispatcher = Dispatchers.IO,
    val store: PairingStore = KeystorePairingStore(File(context.noBackupFilesDir, "pairing")),
    val folds: FoldStore = PreferencesFoldStore(context),
    val appVersion: String = context.getString(R.string.app_version),
)

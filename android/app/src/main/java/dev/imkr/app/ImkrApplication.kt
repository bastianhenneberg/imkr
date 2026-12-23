package dev.imkr.app

import android.app.Application
import kotlinx.coroutines.launch

class ImkrApplication : Application() {
    val graph: AppGraph by lazy { AppGraph(this) }

    override fun onCreate() {
        super.onCreate()
        graph.notifier.createChannels()
        // The APK of an update that went through: the app ended before it could delete it.
        graph.scope.launch { graph.download.clear() }
    }
}
